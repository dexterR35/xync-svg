//! The model files in the user's models folder, pinned by `catalog/unlimited-svg-gguf.toml`
//! (name, size, sha256 per file): the decoder in Q8_0 and Q4_K_M, the vision projector in BF16.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const CATALOG_FILE: &str = "unlimited-svg-gguf.toml";

#[derive(Clone, Debug, Deserialize)]
pub struct Catalog {
    pub model: ModelInfo,
    pub files: Vec<CatalogFile>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ModelInfo {
    pub id: String,
    pub folder: String,
    pub source: String,
    pub license: String,
    /// the Hugging Face repository the files download from, and its pinned commit
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub revision: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct CatalogFile {
    pub name: String,
    /// "decoder" | "projector"
    pub role: String,
    pub quant: String,
    pub size: u64,
    pub sha256: String,
    #[serde(default)]
    pub url: String,
}

#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct FileStatus {
    pub file: CatalogFile,
    pub path: String,
    /// "missing" | "partial" | "present" (size matches; `verify` checks the hash)
    pub state: String,
    pub bytes: u64,
}

pub fn catalog() -> Result<Catalog> {
    let path = crate::paths::catalog_dir().join(CATALOG_FILE);
    let text = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    toml::from_str(&text).with_context(|| format!("{} is not a valid catalog", path.display()))
}

pub fn model_dir(models_dir: &Path, cat: &Catalog) -> PathBuf {
    models_dir.join(&cat.model.folder)
}

pub fn status(models_dir: &Path) -> Result<Vec<FileStatus>> {
    let cat = catalog()?;
    let dir = model_dir(models_dir, &cat);
    Ok(cat
        .files
        .iter()
        .map(|f| {
            let path = dir.join(&f.name);
            let bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            let state = if bytes == 0 {
                "missing"
            } else if bytes == f.size {
                "present"
            } else {
                "partial"
            };
            FileStatus { file: f.clone(), path: path.display().to_string(), state: state.into(), bytes }
        })
        .collect())
}

pub fn sha256_file(path: &Path, on_progress: &mut dyn FnMut(u64)) -> Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 8 << 20];
    let mut done = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        done += n as u64;
        on_progress(done);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Hash every present file against the catalog. Returns the names that do not match.
pub fn verify(models_dir: &Path, on_file: &mut dyn FnMut(&str, u64, u64)) -> Result<Vec<String>> {
    let mut bad = Vec::new();
    let files = status(models_dir)?;
    let has_decoder = files.iter().any(|f| f.file.role == "decoder" && f.state == "present");
    for s in files {
        if has_decoder && s.file.role == "decoder" && s.state == "missing" { continue; }
        if s.state != "present" {
            bad.push(format!("{} ({})", s.file.name, s.state));
            continue;
        }
        let name = s.file.name.clone();
        let size = s.file.size;
        let hash = sha256_file(Path::new(&s.path), &mut |done| on_file(&name, done, size))?;
        if hash != s.file.sha256 {
            bad.push(format!("{} (sha256 differs)", s.file.name));
        }
    }
    Ok(bad)
}

/// Copy the catalog's files from a folder (a local conversion) into the models folder, checking
/// each one's size and sha256 on the way.
pub fn import(models_dir: &Path, src: &Path, on_file: &mut dyn FnMut(&str)) -> Result<()> {
    let cat = catalog()?;
    let dir = model_dir(models_dir, &cat);
    std::fs::create_dir_all(&dir)?;
    for f in &cat.files {
        let from = src.join(&f.name);
        if !from.exists() {
            continue;
        }
        on_file(&f.name);
        let hash = sha256_file(&from, &mut |_| {})?;
        if hash != f.sha256 {
            bail!("{}: sha256 {hash} is not the catalog's {}", from.display(), f.sha256);
        }
        std::fs::copy(&from, dir.join(&f.name))?;
    }
    Ok(())
}

/// The decoder and projector files for a quantization.
pub fn files_for(models_dir: &Path, quant: &str) -> Result<(PathBuf, PathBuf)> {
    let cat = catalog()?;
    let dir = model_dir(models_dir, &cat);
    let decoder = cat.files.iter().find(|f| f.role == "decoder" && f.quant == quant).with_context(|| format!("no {quant} decoder in the catalog"))?;
    let projector = cat.files.iter().find(|f| f.role == "projector").context("no projector in the catalog")?;
    let (d, p) = (dir.join(&decoder.name), dir.join(&projector.name));
    for path in [&d, &p] {
        if !path.exists() {
            bail!("{} is missing. Get the model first: limn models status", path.display());
        }
    }
    Ok((d, p))
}

/// Quantizations whose decoder file is present.
pub fn available_quants(models_dir: &Path) -> Vec<String> {
    status(models_dir)
        .map(|s| s.into_iter().filter(|f| f.file.role == "decoder" && f.state == "present").map(|f| f.file.quant).collect())
        .unwrap_or_default()
}

// ---- downloads (Sift's): resumable `.part` files, size and sha256 checked before use ----------

fn http_download() -> reqwest::blocking::Client {
    reqwest::blocking::Client::builder()
        .user_agent(concat!("limn/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(30))
        .timeout(None)
        .build()
        .expect("http client")
}

/// `<dest>.part`
fn part_path(dest: &Path) -> PathBuf {
    let mut s = dest.as_os_str().to_os_string();
    s.push(".part");
    PathBuf::from(s)
}

/// Where a catalog file downloads from: its own `url`, else the pinned Hugging Face commit.
pub fn file_url(cat: &Catalog, f: &CatalogFile) -> Result<String> {
    if !f.url.is_empty() {
        return Ok(f.url.clone());
    }
    if cat.model.repo.is_empty() || cat.model.revision.is_empty() {
        bail!("the catalog names no download source for {} yet", f.name);
    }
    Ok(format!("https://huggingface.co/{}/resolve/{}/{}", cat.model.repo, cat.model.revision, f.name))
}

/// Decoder precisions available from the pinned catalog.
pub fn decoder_quants() -> Vec<String> {
    catalog().map(|c| c.files.into_iter().filter(|f| f.role == "decoder").map(|f| f.quant).collect()).unwrap_or_default()
}

/// Resolve the download choice using all catalog decoders, including those not yet on disk.
pub fn quants_to_download(choice: &str, kv: &str, max_new_tokens: u32) -> Vec<String> {
    let all = decoder_quants();
    match choice {
        "all" => all,
        "auto" | "" => vec![crate::hardware::Device::for_trace().plan("auto", kv, &all, max_new_tokens).quant],
        q => vec![q.to_string()],
    }
}

/// The files a download fetches: the projector and the decoder for each quantization asked for.
pub fn wanted(cat: &Catalog, quants: &[String]) -> Vec<CatalogFile> {
    cat.files.iter().filter(|f| f.role == "projector" || quants.iter().any(|q| q == &f.quant)).cloned().collect()
}

/// Download `quants`' decoders and the projector into the models folder. A stopped download
/// (Cancel, a dropped connection) keeps its `.part` file and resumes from it next time. Progress:
/// (file, "download" | "verify", done, total).
pub fn download(models_dir: &Path, quants: &[String], cancel: &AtomicBool, progress: &mut dyn FnMut(&str, &str, u64, u64)) -> Result<()> {
    let cat = catalog()?;
    let dir = model_dir(models_dir, &cat);
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).open(dir.join(".download.lock"))?;
    lock.try_lock().context("Another model download is using this folder")?;
    for f in wanted(&cat, quants) {
        let dest = dir.join(&f.name);
        if cancel.load(Ordering::Relaxed) { bail!("download stopped"); }
        if std::fs::metadata(&dest).is_ok_and(|m| m.len() == f.size)
            && sha256_file(&dest, &mut |done| progress(&f.name, "verify", done, f.size))? == f.sha256 {
            continue;
        }
        download_file(&file_url(&cat, &f)?, &f, &dest, cancel, progress)?;
    }
    if !cat.model.revision.is_empty() {
        std::fs::write(dir.join("REVISION.txt"), &cat.model.revision)?;
    }
    Ok(())
}

fn download_file(url: &str, f: &CatalogFile, dest: &Path, cancel: &AtomicBool, progress: &mut dyn FnMut(&str, &str, u64, u64)) -> Result<()> {
    let part = part_path(dest);
    let mut have = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    if have > f.size {
        let _ = std::fs::remove_file(&part);
        have = 0;
    }
    if have < f.size {
        let mut req = http_download().get(url);
        if have > 0 {
            req = req.header("Range", format!("bytes={have}-"));
        }
        let mut r = req.send().with_context(|| format!("downloading {}", f.name))?;
        let status = r.status();
        let mut out = if status.as_u16() == 206 {
            let prefix = format!("bytes {have}-");
            let range = r.headers().get("content-range").and_then(|v| v.to_str().ok()).unwrap_or_default();
            if !range.starts_with(&prefix) { bail!("{}: server returned an unexpected download offset; retry the download.", f.name); }
            std::fs::OpenOptions::new().append(true).create(true).open(&part)?
        } else if status.is_success() {
            have = 0;
            std::fs::File::create(&part)?
        } else {
            bail!("{}: HTTP {status}", f.name);
        };
        let mut done = have;
        let mut buf = vec![0u8; 1 << 20];
        loop {
            if cancel.load(Ordering::Relaxed) {
                out.flush()?;
                bail!("download stopped; it resumes from {} MB next time", done >> 20);
            }
            let n = r.read(&mut buf).with_context(|| format!("downloading {} (it resumes next time)", f.name))?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])?;
            done += n as u64;
            progress(&f.name, "download", done, f.size);
        }
        out.flush()?;
    }
    let got = std::fs::metadata(&part)?.len();
    if got != f.size {
        bail!("{}: got {got} bytes of {} (download again to resume)", f.name, f.size);
    }
    let name = f.name.clone();
    let hash = sha256_file(&part, &mut |done| progress(&name, "verify", done, f.size))?;
    if hash != f.sha256 {
        let _ = std::fs::remove_file(&part);
        bail!("{}: the download's sha256 does not match the catalog; it was removed", f.name);
    }
    std::fs::rename(&part, dest)?;
    Ok(())
}
