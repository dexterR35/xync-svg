//! Limn's release tool (build and CI only; never shipped inside `limn` or `limn-app`), after
//! Sift's `sift-sign`, plus the two steps Sift's release workflow ran as inline Python (Limn runs
//! Python only through uv, AGENTS.md): the Windows portable zip and the release manifest.
//!
//!   limn-sign keygen <secret-out> <public-out>
//!   limn-sign sign <file> <lane> <version> <commit> [--out <sig>] [--key-file <key>]
//!   limn-sign verify <file> <sig> <pub>
//!   limn-sign zip <folder> <out.zip>
//!   limn-sign manifest <dir> <version> <owner/repo> <commit> [--notes <file>]
//!
//! `sign` reads the unencrypted Minisign secret key box from `--key-file` or from the
//! `LIMN_RELEASE_KEY` environment variable (the GitHub secret of the same name). The trusted
//! comment binds `file:<name> version:<v> lane:<lane> commit:<sha> time:<unix>`; the updater
//! refuses a signature whose `file:` is not the file it downloaded.

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use sha2::{Digest, Sha256};

/// What the updater downloads and checks (crates/limn-core/src/updater.rs reads it).
const MANIFEST_FILE: &str = "limn-release.json";

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first().map(String::as_str) else {
        bail!("usage: limn-sign <keygen|sign|verify|zip|manifest> ...");
    };
    match cmd {
        "keygen" => {
            if args.len() != 3 {
                bail!("usage: limn-sign keygen <secret-out> <public-out>");
            }
            keygen(Path::new(&args[1]), Path::new(&args[2]))
        }
        "sign" => {
            if args.len() < 5 {
                bail!("usage: limn-sign sign <file> <lane> <version> <commit> [--out <sig>] [--key-file <key>]");
            }
            let file = Path::new(&args[1]);
            let (lane, version, commit) = (&args[2], &args[3], &args[4]);
            let mut out: Option<PathBuf> = None;
            let mut key_file: Option<PathBuf> = None;
            let mut i = 5;
            while i < args.len() {
                match args[i].as_str() {
                    "--out" => {
                        i += 1;
                        out = Some(PathBuf::from(args.get(i).ok_or_else(|| anyhow!("missing value for --out"))?));
                    }
                    "--key-file" => {
                        i += 1;
                        key_file = Some(PathBuf::from(args.get(i).ok_or_else(|| anyhow!("missing value for --key-file"))?));
                    }
                    other => bail!("unknown flag: {other}"),
                }
                i += 1;
            }
            let sig_path = out.unwrap_or_else(|| PathBuf::from(format!("{}.minisig", file.display())));
            sign_file(file, lane, version, commit, &sig_path, key_file.as_deref())
        }
        "verify" => {
            if args.len() != 4 {
                bail!("usage: limn-sign verify <file> <sig> <pub>");
            }
            verify_file(Path::new(&args[1]), Path::new(&args[2]), Path::new(&args[3]))
        }
        "zip" => {
            if args.len() != 3 {
                bail!("usage: limn-sign zip <folder> <out.zip>");
            }
            zip_folder(Path::new(&args[1]), Path::new(&args[2]))
        }
        "manifest" => {
            if args.len() != 5 && !(args.len() == 7 && args[5] == "--notes") {
                bail!("usage: limn-sign manifest <dir> <version> <owner/repo> <commit> [--notes <file>]");
            }
            let notes = args.get(6).map(PathBuf::from);
            write_manifest(Path::new(&args[1]), &args[2], &args[3], &args[4], notes.as_deref())
        }
        other => bail!("unknown subcommand {other:?}: expected keygen, sign, verify, zip or manifest"),
    }
}

fn key_id_from_pub(pub_text: &str) -> String {
    pub_text.lines().next().and_then(|l| l.rsplit(' ').next()).unwrap_or("unknown").trim().to_string()
}

fn keygen(secret_out: &Path, public_out: &Path) -> Result<()> {
    if secret_out.exists() {
        bail!("refusing to overwrite the secret key at {}", secret_out.display());
    }
    let pair = minisign::KeyPair::generate_unencrypted_keypair().map_err(|e| anyhow!("generating the key pair: {e}"))?;
    let sk_box = pair.sk.to_box(None).map_err(|e| anyhow!("encoding the secret key: {e}"))?.to_string();
    let pk_box = pair.pk.to_box().map_err(|e| anyhow!("encoding the public key: {e}"))?.to_string();
    for p in [secret_out, public_out] {
        if let Some(parent) = p.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
    }
    std::fs::write(secret_out, sk_box).with_context(|| format!("writing {}", secret_out.display()))?;
    std::fs::write(public_out, &pk_box).with_context(|| format!("writing {}", public_out.display()))?;
    println!("generated a Limn Minisign key pair (key id {})", key_id_from_pub(&pk_box));
    println!("  secret key: {} (keep it private, back it up, never commit it)", secret_out.display());
    println!("  public key: {}", public_out.display());
    Ok(())
}

fn sign_file(file: &Path, lane: &str, version: &str, commit: &str, sig_out: &Path, key_file: Option<&Path>) -> Result<()> {
    let sk_text = match key_file {
        Some(p) => std::fs::read_to_string(p).with_context(|| format!("reading key {}", p.display()))?,
        None => std::env::var("LIMN_RELEASE_KEY").map_err(|_| anyhow!("the LIMN_RELEASE_KEY environment variable is not set"))?,
    };
    let sk_box = minisign::SecretKeyBox::from_string(sk_text.trim()).map_err(|e| anyhow!("reading the secret key box: {e}"))?;
    let sk = sk_box.into_unencrypted_secret_key().map_err(|e| anyhow!("decoding the unencrypted secret key: {e}"))?;

    let basename = file_name(file)?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let trusted = format!("file:{basename} version:{version} lane:{lane} commit:{commit} time:{now}");
    let untrusted = format!("Limn {version} ({lane})");

    let bytes = std::fs::read(file).with_context(|| format!("reading {}", file.display()))?;
    let sig_box = minisign::sign(None, &sk, Cursor::new(&bytes), Some(&trusted), Some(&untrusted))
        .map_err(|e| anyhow!("signing {}: {e}", file.display()))?;
    let sig_text = sig_box.into_string();

    // check the signature with minisign-verify (what the updater runs) before writing it
    let pk = minisign::PublicKey::from_secret_key(&sk).map_err(|e| anyhow!("deriving the public key: {e}"))?;
    let pk_str = pk.to_box().map_err(|e| anyhow!("encoding the derived public key: {e}"))?.to_string();
    let vpk = minisign_verify::PublicKey::decode(pk_str.trim()).map_err(|e| anyhow!("decoding the public key: {e}"))?;
    let vsig = minisign_verify::Signature::decode(sig_text.trim()).map_err(|e| anyhow!("decoding the signature: {e}"))?;
    vpk.verify(&bytes, &vsig, false).map_err(|e| anyhow!("the new signature does not verify: {e}"))?;

    std::fs::write(sig_out, &sig_text).with_context(|| format!("writing {}", sig_out.display()))?;
    println!("signed {basename} -> {} (key {})", sig_out.display(), key_id_from_pub(&pk_str));
    Ok(())
}

fn verify_file(file: &Path, sig_path: &Path, pub_path: &Path) -> Result<()> {
    let pub_text = std::fs::read_to_string(pub_path).with_context(|| format!("reading {}", pub_path.display()))?;
    let sig_text = std::fs::read_to_string(sig_path).with_context(|| format!("reading {}", sig_path.display()))?;
    let bytes = std::fs::read(file).with_context(|| format!("reading {}", file.display()))?;
    let basename = file_name(file)?;

    let pk = minisign_verify::PublicKey::decode(pub_text.trim()).map_err(|e| anyhow!("invalid public key: {e}"))?;
    let sig = minisign_verify::Signature::decode(sig_text.trim()).map_err(|e| anyhow!("invalid signature: {e}"))?;
    pk.verify(&bytes, &sig, false).map_err(|e| anyhow!("the signature does not verify: {e}"))?;

    let comment = sig.trusted_comment();
    let signed_file = comment.split_whitespace().find_map(|tok| tok.strip_prefix("file:"));
    if signed_file != Some(basename) {
        bail!("the signature's trusted comment `{comment}` does not name file:{basename}");
    }
    println!("verified {basename} (key {}, trusted comment: {comment})", key_id_from_pub(&pub_text));
    Ok(())
}

fn file_name(file: &Path) -> Result<&str> {
    file.file_name().and_then(|n| n.to_str()).ok_or_else(|| anyhow!("the file name must be valid UTF-8: {}", file.display()))
}

/// Every file under `dir`, sorted, as (path relative to `dir` with `/` separators, full path).
fn files_under(dir: &Path) -> Result<Vec<(String, PathBuf)>> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) -> Result<()> {
        let mut entries: Vec<PathBuf> =
            std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))?.map(|e| e.map(|e| e.path())).collect::<Result<_, _>>()?;
        entries.sort();
        for p in entries {
            if p.is_dir() {
                walk(root, &p, out)?;
            } else {
                let rel = p.strip_prefix(root)?.to_string_lossy().replace('\\', "/");
                out.push((rel, p));
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out)?;
    Ok(out)
}

/// The Windows portable zip: every file of `dir` at its path inside it, deflated (level 9),
/// `/` separators, no folder entries (Sift's workflow wrote it with Python's zipfile the same way).
fn zip_folder(dir: &Path, out: &Path) -> Result<()> {
    if !dir.is_dir() {
        bail!("{} is not a folder", dir.display());
    }
    let files = files_under(dir)?;
    if files.is_empty() {
        bail!("{} is empty", dir.display());
    }
    let file = std::fs::File::create(out).with_context(|| format!("creating {}", out.display()))?;
    let mut zw = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .compression_level(Some(9));
    for (rel, full) in &files {
        zw.start_file(rel.as_str(), options).with_context(|| format!("adding {rel}"))?;
        let mut src = std::fs::File::open(full).with_context(|| format!("reading {}", full.display()))?;
        std::io::copy(&mut src, &mut zw).with_context(|| format!("compressing {rel}"))?;
    }
    zw.finish().with_context(|| format!("finishing {}", out.display()))?;
    println!("wrote {} ({} files)", out.display(), files.len());
    Ok(())
}

/// The release asset kind the updater picks by (`updater::preferred_targets`).
fn classify(name: &str) -> Option<&'static str> {
    let low = name.to_ascii_lowercase();
    if low.ends_with(".sha256") || low.ends_with(".minisig") || low == MANIFEST_FILE {
        None
    } else if low.ends_with("_win-x64.zip") {
        Some("windows-x64-portable")
    } else if low.ends_with("-setup.exe") {
        Some("windows-x64-nsis")
    } else if low.ends_with(".deb") {
        Some("linux-x64-deb")
    } else if low.ends_with(".appimage") {
        Some("linux-x64-appimage")
    } else if low.ends_with(".dmg") {
        Some("macos-arm64-dmg")
    } else {
        None
    }
}

fn sha256_file(path: &Path) -> Result<String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).with_context(|| format!("reading {}", path.display()))?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Today in UTC as YYYY-MM-DD (Howard Hinnant's civil-from-days; no date crate).
fn utc_date() -> String {
    let days = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0).div_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// `<dir>/limn-release.json`: the version, its lane, the notes, and each signed asset with its
/// download URL, size, sha256 and Minisign signature (every asset must already have its
/// `.minisig`). The updater reads this file first; it is signed afterwards like the assets.
fn write_manifest(dir: &Path, version: &str, repo: &str, commit: &str, notes: Option<&Path>) -> Result<()> {
    let tag = format!("v{version}");
    let lane = if version.contains('-') { "dev" } else { "release" };
    let notes = match notes {
        Some(p) if p.is_file() => std::fs::read_to_string(p).with_context(|| format!("reading {}", p.display()))?.trim().to_string(),
        _ => String::new(),
    };
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .with_context(|| format!("reading {}", dir.display()))?
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_file())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    let mut assets = Vec::new();
    for name in &names {
        let Some(target) = classify(name) else { continue };
        let full = dir.join(name);
        let sig_path = dir.join(format!("{name}.minisig"));
        if !sig_path.is_file() {
            bail!("missing Minisign signature: {}", sig_path.display());
        }
        let signature = std::fs::read_to_string(&sig_path)?.trim().to_string();
        assets.push(serde_json::json!({
            "target": target,
            "file": name,
            "url": format!("https://github.com/{repo}/releases/download/{tag}/{name}"),
            "size": std::fs::metadata(&full)?.len(),
            "sha256": sha256_file(&full)?,
            "signature": signature,
        }));
    }
    if assets.is_empty() {
        bail!("no release files in {}", dir.display());
    }
    let count = assets.len();
    let manifest = serde_json::json!({
        "version": version,
        "tag": tag,
        "lane": lane,
        "commit": commit,
        "published": utc_date(),
        "notes": notes,
        "url": format!("https://github.com/{repo}/releases/tag/{tag}"),
        "assets": assets,
    });
    let out = dir.join(MANIFEST_FILE);
    let mut text = serde_json::to_string_pretty(&manifest)?;
    text.push('\n');
    std::fs::write(&out, text).with_context(|| format!("writing {}", out.display()))?;
    println!("wrote {} with {count} signed assets", out.display());
    Ok(())
}
