//! The engine: llama.cpp builds in the user's engine folder (Sift's `engine.rs` layout).
//!
//! `<engine_dir>/<build>/llama-server(.exe)` + its libraries, `current.txt` naming the active
//! build, `previous.txt` the one before (roll back). Until the faithful 2048 view is merged into
//! official llama.cpp (docs/APP_PLAN.md section 2), the build comes from our fork's releases
//! (`limn-engine-<commit>`, built by the fork's `limn-engine.yml`: one package per CUDA version and
//! NVIDIA GPU family, see [`FAMILIES`], and one for macOS) or a local build folder (`xync-svg-cli engine add <dir>`); then official builds, as Sift does.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Where engine builds are published, and the tag prefix of Limn's builds there.
pub const REPO: &str = "NairoDorian/llama.cpp";
pub const TAG_PREFIX: &str = "limn-engine-";

#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Build {
    pub name: String,
    pub path: String,
    pub active: bool,
    pub previous: bool,
    pub bytes: u64,
}

fn read_name(dir: &Path, file: &str) -> Option<String> {
    std::fs::read_to_string(dir.join(file)).ok().map(|s| s.trim().to_string()).filter(|s| valid_name(s))
}

fn valid_name(name: &str) -> bool {
    !name.starts_with('.') && Path::new(name).file_name().and_then(|n| n.to_str()) == Some(name)
}

fn write_name(dir: &Path, file: &str, name: &str) -> Result<()> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let temp = dir.join(format!(".{file}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    std::fs::write(&temp, name)?;
    if let Err(e) = std::fs::rename(&temp, dir.join(file)) {
        let _ = std::fs::remove_file(temp);
        return Err(e.into());
    }
    Ok(())
}

pub fn list(engine_dir: &Path) -> Result<Vec<Build>> {
    let current = read_name(engine_dir, "current.txt");
    let previous = read_name(engine_dir, "previous.txt");
    let mut builds = Vec::new();
    if !engine_dir.exists() {
        return Ok(builds);
    }
    for entry in std::fs::read_dir(engine_dir)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_name().to_string_lossy().starts_with('.') || !path.is_dir() || !crate::server::server_exe(&path).exists() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let bytes = std::fs::read_dir(&path)?.filter_map(|e| e.ok()?.metadata().ok()).map(|m| m.len()).sum();
        builds.push(Build {
            active: current.as_deref() == Some(&name),
            previous: previous.as_deref() == Some(&name),
            name,
            path: path.display().to_string(),
            bytes,
        });
    }
    builds.sort_by(|a, b| b.name.cmp(&a.name));
    Ok(builds)
}

/// The active build's folder.
pub fn current(engine_dir: &Path) -> Result<PathBuf> {
    let Some(name) = read_name(engine_dir, "current.txt") else {
        bail!("no engine build chosen in {}. Add one: xync-svg-cli engine add <llama.cpp bin folder>", engine_dir.display())
    };
    let dir = engine_dir.join(&name);
    if !crate::server::server_exe(&dir).exists() {
        bail!("the active engine build {name} has no llama-server; choose another: xync-svg-cli engine use <build>");
    }
    Ok(dir)
}

/// Make `name` the active build (the old one becomes `previous.txt`).
pub fn use_build(engine_dir: &Path, name: &str) -> Result<()> {
    if !valid_name(name) { bail!("Choose a build name inside the engine folder."); }
    let dir = engine_dir.join(name);
    if !crate::server::server_exe(&dir).exists() {
        bail!("{name} is not a build in {} (no llama-server)", engine_dir.display());
    }
    if let Some(cur) = read_name(engine_dir, "current.txt")
        && cur != name
    {
        write_name(engine_dir, "previous.txt", &cur)?;
    }
    write_name(engine_dir, "current.txt", name)?;
    Ok(())
}

/// Copy a llama.cpp `bin` folder (llama-server and its libraries) into the engine folder as `name`
/// and make it active. Used for our fork's builds until releases exist.
pub fn add_local(engine_dir: &Path, src: &Path, name: &str) -> Result<PathBuf> {
    if !valid_name(name) { bail!("Choose a build name inside the engine folder."); }
    if !crate::server::server_exe(src).exists() {
        bail!("{} has no llama-server", src.display());
    }
    let dst = engine_dir.join(name);
    std::fs::create_dir_all(engine_dir)?;
    std::fs::create_dir(&dst).context("Choose a new name for this engine build")?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_file() {
            std::fs::copy(&path, dst.join(entry.file_name())).with_context(|| format!("copying {}", path.display()))?;
        }
    }
    start_check(&dst)?;
    use_build(engine_dir, name)?;
    Ok(dst)
}

/// Folders llama-server needs on its library path: the build itself, then a CUDA toolkit's
/// `bin` when one is installed (the build links the CUDA runtime it was compiled with).
pub fn runtime_path_dirs(build_dir: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![build_dir.to_path_buf()];
    if let Some(cuda) = std::env::var_os("CUDA_PATH") {
        let bin = PathBuf::from(cuda).join("bin");
        for sub in [bin.join("x64"), bin] {
            if sub.is_dir() {
                dirs.push(sub);
            }
        }
    }
    dirs
}

pub fn configure_library_path(cmd: &mut Command, build_dir: &Path) -> Result<()> {
    let key = if cfg!(windows) { "PATH" } else if cfg!(target_os = "linux") {
        "LD_LIBRARY_PATH"
    } else {
        return Ok(());
    };
    let mut dirs = runtime_path_dirs(build_dir);
    if let Some(path) = std::env::var_os(key) {
        dirs.extend(std::env::split_paths(&path).filter(|p| !p.as_os_str().is_empty()));
    }
    cmd.env(key, std::env::join_paths(dirs)?);
    Ok(())
}

/// `llama-server --version` of a build (for the status page and the report).
pub fn version(build_dir: &Path) -> Option<String> {
    start_check(build_dir).ok()
}

/// Start the build's `llama-server --version` as the engine is started (its folder first on the
/// library path) and return its version, or why it does not start.
pub fn start_check(build_dir: &Path) -> Result<String> {
    let mut cmd = Command::new(crate::server::server_exe(build_dir));
    cmd.arg("--version");
    configure_library_path(&mut cmd, build_dir)?;
    let out = quiet(&mut cmd).output().context("starting llama-server --version")?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if out.status.success() && let Some(l) = text.lines().find(|l| l.starts_with("version:")) {
        return Ok(l.trim_start_matches("version:").trim().to_string());
    }
    // Windows' loader: STATUS_DLL_NOT_FOUND, STATUS_ENTRYPOINT_NOT_FOUND
    match out.status.code().map(|c| c as u32) {
        Some(0xC000_0135) => bail!("llama-server does not start: a DLL it needs is missing (0xC0000135)"),
        Some(0xC000_0139) => bail!("llama-server does not start: a DLL it loads is the wrong version (0xC0000139)"),
        _ => {}
    }
    let tail: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).rev().take(3).collect();
    let tail: Vec<&str> = tail.into_iter().rev().collect();
    bail!("llama-server --version failed ({}){}", out.status, if tail.is_empty() { String::new() } else { format!(": {}", tail.join(" / ")) })
}

// ---- downloads: the fork's releases ---------------------------------------------------------

/// An NVIDIA GPU family: one engine package per CUDA version and family, with finished machine
/// code (SASS) for exactly these compute capabilities (major * 10 + minor), so no GPU compiles
/// kernels when the engine starts. The fork's `.github/workflows/limn-engine.yml` builds the same
/// table: change both together.
pub struct Family {
    pub name: &'static str,
    pub gpus: &'static str,
    pub archs: &'static [u32],
}

pub const FAMILIES: &[Family] = &[
    Family { name: "maxwell", gpus: "GTX 750 / 900, Titan X, Quadro M, Tesla M", archs: &[50, 52] },
    Family { name: "pascal", gpus: "GTX 10, Titan Xp, Quadro P, Tesla P100 / P40", archs: &[60, 61] },
    Family { name: "volta", gpus: "Titan V, Tesla V100", archs: &[70] },
    Family { name: "turing", gpus: "GTX 16, RTX 20, Quadro RTX, T4", archs: &[75] },
    Family { name: "ampere", gpus: "RTX 30, RTX A-series, A100, A10 / A40", archs: &[80, 86] },
    Family { name: "ada-hopper", gpus: "RTX 40, RTX Ada, L4 / L40, H100 / H200", archs: &[89, 90] },
    Family { name: "blackwell-dc", gpus: "B200, B300", archs: &[100, 103] },
    // built as 120a (its FP4 tensor cores), which runs on compute capability 12.0 only
    Family { name: "blackwell", gpus: "RTX 50, RTX PRO Blackwell", archs: &[120] },
];

/// The CUDA versions engines are built with: 12.9 for every family, 13.5 from Turing (7.5) on.
pub const CUDA_12: (u32, u32) = (12, 9);
pub const CUDA_13: (u32, u32) = (13, 5);

/// The family whose machine code runs on compute capability `cc` (e.g. 86): the exact
/// architecture, else the newest one of the same major version below it (code for X.y runs on
/// X.z when z >= y), except the architecture-specific 12.0a.
pub fn family_for(cc: u32) -> Option<&'static Family> {
    FAMILIES
        .iter()
        .flat_map(|f| f.archs.iter().map(move |&a| (a, f)))
        .filter(|&(a, _)| a == cc || (a / 10 == cc / 10 && a < cc && a != 120))
        .max_by_key(|&(a, _)| a)
        .map(|(_, f)| f)
}

/// One published engine build that fits this machine.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Release {
    pub tag: String,
    pub published: String,
    /// `cuda-<version>-<family>` (e.g. `cuda-13.5-ada-hopper`) or `metal`
    pub backend: String,
    /// what it is for, in words: "NVIDIA RTX 40, ... (CUDA 13.5)" or "Apple Silicon (Metal)"
    pub label: String,
    /// the folder name it installs as: `<tag>-<backend>`
    pub build_name: String,
    pub asset: String,
    pub url: String,
    /// NVIDIA's CUDA runtime that goes with it (none on macOS)
    pub runtime_url: Option<String>,
    /// bytes to download (build and runtime)
    pub size: f64,
}

fn http(timeout: Option<Duration>) -> reqwest::blocking::Client {
    reqwest::blocking::Client::builder()
        .user_agent(concat!("limn/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(20))
        .timeout(timeout)
        .build()
        .expect("http client")
}

fn quiet(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

/// The CUDA version the NVIDIA driver supports (`nvidia-smi`), e.g. (13, 5). Drivers from 2026 on
/// print "CUDA UMD Version: 13.5", older ones "CUDA Version: 12.4".
pub fn driver_cuda() -> Option<(u32, u32)> {
    let text = smi(&[])?;
    let key = ["CUDA UMD Version:", "CUDA Version:"].into_iter().find(|k| text.contains(k))?;
    let at = text.find(key)? + key.len();
    let ver = text[at..].split_whitespace().next()?;
    let (a, b) = ver.split_once('.')?;
    Some((a.parse().ok()?, b.trim_end_matches(|c: char| !c.is_ascii_digit()).parse().ok()?))
}

pub fn smi(args: &[&str]) -> Option<String> {
    let path = if cfg!(windows) {
        let root = std::env::var_os("SystemRoot").map(PathBuf::from);
        let programs = std::env::var_os("ProgramFiles").map(PathBuf::from);
        [root.map(|p| p.join("System32/nvidia-smi.exe")),
         programs.map(|p| p.join("NVIDIA Corporation/NVSMI/nvidia-smi.exe"))]
            .into_iter().flatten().find(|p| p.is_file()).unwrap_or_else(|| PathBuf::from("nvidia-smi"))
    } else { PathBuf::from("nvidia-smi") };
    let out = quiet(Command::new(path).args(args)).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// One package this machine can run: `backend` names it (`cuda-<version>-<family>` or `metal`).
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub backend: String,
    pub label: String,
}

/// The packages that fit a GPU of compute capability `cc` (e.g. 89) under a driver for CUDA
/// `driver`, best first: CUDA 13.5 when the driver supports it (Turing and newer), then CUDA 12.9,
/// which runs on any driver for CUDA 12 because its code is finished (minor version compatibility).
pub fn cuda_targets(driver: (u32, u32), cc: u32) -> Result<Vec<Target>> {
    let Some(family) = family_for(cc) else {
        bail!("no engine is built for this NVIDIA GPU (compute capability {}.{}); xync-svg needs a GTX 750 / 900 or newer", cc / 10, cc % 10)
    };
    let target = |(a, b): (u32, u32)| Target {
        backend: format!("cuda-{a}.{b}-{}", family.name),
        label: format!("NVIDIA {} (CUDA {a}.{b})", family.gpus),
    };
    let mut out = Vec::new();
    if driver >= CUDA_13 && cc >= 75 {
        out.push(target(CUDA_13));
    }
    if driver >= (12, 0) {
        out.push(target(CUDA_12));
    }
    if out.is_empty() {
        bail!(
            "the NVIDIA driver supports CUDA {}.{}; xync-svg needs a driver for CUDA 12 or newer (version 528 or newer): update the driver",
            driver.0,
            driver.1
        );
    }
    Ok(out)
}

/// The asset names of a package and of the CUDA runtime that goes with it, as the fork's
/// `limn-engine.yml` publishes them.
fn asset_names(tag: &str, backend: &str) -> (String, Option<String>) {
    if backend == "metal" {
        return (format!("llama-{tag}-bin-macos-arm64.tar.gz"), None);
    }
    let rest = backend.trim_start_matches("cuda-");
    let ver = rest.split_once('-').map_or(rest, |(v, _)| v);
    if cfg!(windows) {
        (format!("llama-{tag}-bin-win-cuda-{rest}-x64.zip"), Some(format!("cudart-llama-bin-win-cuda-{ver}-x64.zip")))
    } else {
        (
            format!("llama-{tag}-bin-ubuntu-cuda-{rest}-x64.tar.gz"),
            Some(format!("cudart-llama-{tag}-bin-ubuntu-cuda-{ver}-x64.tar.gz")),
        )
    }
}

/// The newest published build for this machine (GitHub's API; one request): in the newest
/// release that has one, the best package that fits.
pub fn latest() -> Result<Release> {
    let device = crate::hardware::Device::detect();
    if device.cpu() { bail!("{}; the CPU engine is included with the app.", device.label); }
    let targets = device.targets;
    let url = format!("https://api.github.com/repos/{REPO}/releases?per_page=30");
    let mut req = http(Some(Duration::from_secs(30))).get(&url).header("Accept", "application/vnd.github+json");
    if let Ok(t) = std::env::var("GITHUB_TOKEN") {
        req = req.bearer_auth(t);
    }
    let r = req.send().context("asking GitHub for engine builds")?;
    if !r.status().is_success() {
        bail!("GitHub answered HTTP {} for the engine builds; try again later", r.status());
    }
    let releases: Value = r.json()?;
    for rel in releases.as_array().into_iter().flatten() {
        let tag = rel["tag_name"].as_str().unwrap_or_default();
        if !tag.starts_with(TAG_PREFIX) || rel["draft"].as_bool() == Some(true) {
            continue;
        }
        let assets = rel["assets"].as_array().cloned().unwrap_or_default();
        let find = |name: &str| {
            assets
                .iter()
                .find(|a| a["name"].as_str() == Some(name))
                .map(|a| (a["browser_download_url"].as_str().unwrap_or_default().to_string(), a["size"].as_f64().unwrap_or(0.0)))
        };
        for t in &targets {
            let (main, runtime) = asset_names(tag, &t.backend);
            let Some((url, size)) = find(&main) else { continue };
            let rt = match &runtime {
                Some(n) => match find(n) {
                    Some(x) => Some(x),
                    None => continue,
                },
                None => None,
            };
            return Ok(Release {
                tag: tag.into(),
                published: rel["published_at"].as_str().unwrap_or_default().into(),
                build_name: format!("{tag}-{}", t.backend),
                backend: t.backend.clone(),
                label: t.label.clone(),
                asset: main,
                url,
                size: size + rt.as_ref().map(|r| r.1).unwrap_or(0.0),
                runtime_url: rt.map(|r| r.0),
            });
        }
    }
    let names: Vec<&str> = targets.iter().map(|t| t.backend.as_str()).collect();
    bail!("no engine build for this machine ({}) is published at github.com/{REPO}/releases yet", names.join(" or "))
}

/// Download `url` into `dest` and check it against the `.sha256` published beside it.
fn fetch_checked(url: &str, dest: &Path, cancel: &AtomicBool, progress: &mut dyn FnMut(u64, u64)) -> Result<()> {
    let want = http(Some(Duration::from_secs(30)))
        .get(format!("{url}.sha256"))
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.text())
        .context("reading the build's sha256")?;
    let want = want.split_whitespace().next().unwrap_or_default().to_ascii_lowercase();
    let mut r = http(None).get(url).send().and_then(|r| r.error_for_status()).with_context(|| format!("downloading {url}"))?;
    let total = r.content_length().unwrap_or(0);
    let mut out = std::fs::File::create(dest)?;
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut done = 0u64;
    loop {
        if cancel.load(Ordering::Relaxed) {
            bail!("download stopped");
        }
        let n = r.read(&mut buf)?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
        hash.update(&buf[..n]);
        done += n as u64;
        progress(done, total);
    }
    out.flush()?;
    let got: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if want.len() != 64 || got != want {
        bail!("{} does not match its published sha256; nothing was installed", dest.file_name().unwrap_or_default().to_string_lossy());
    }
    Ok(())
}

/// The system's `tar` (bsdtar on Windows 10 and later reads .zip too; it refuses `..` and
/// absolute paths), by its full path on Windows.
fn extract(archive: &Path, into: &Path) -> Result<()> {
    let tar = if cfg!(windows) {
        PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into())).join("System32").join("tar.exe")
    } else {
        PathBuf::from("tar")
    };
    std::fs::create_dir_all(into)?;
    let st = quiet(Command::new(&tar).arg("-xf").arg(archive).arg("-C").arg(into))
        .status()
        .with_context(|| format!("running {}", tar.display()))?;
    if !st.success() {
        bail!("could not unpack {}", archive.display());
    }
    Ok(())
}

/// The folder in `dir` that holds llama-server: `dir` itself or one of its subfolders.
fn server_root(dir: &Path) -> Option<PathBuf> {
    if crate::server::server_exe(dir).exists() {
        return Some(dir.to_path_buf());
    }
    std::fs::read_dir(dir).ok()?.filter_map(|e| e.ok()).map(|e| e.path()).find(|p| p.is_dir() && crate::server::server_exe(p).exists())
}

/// Move every file of `from` (or of its single subfolder, as tarballs have) into `to`.
fn move_files(from: &Path, to: &Path) -> Result<()> {
    let root: Vec<PathBuf> = std::fs::read_dir(from)?.filter_map(|e| e.ok()).map(|e| e.path()).collect();
    let src = if root.len() == 1 && root[0].is_dir() { root[0].clone() } else { from.to_path_buf() };
    for e in std::fs::read_dir(&src)? {
        let p = e?.path();
        if p.is_file() || p.is_symlink() {
            std::fs::rename(&p, to.join(p.file_name().unwrap_or_default()))?;
        }
    }
    Ok(())
}

/// Install `rel` into the engine folder (download, check, unpack, test `--version`) and make it
/// the active build. Progress: ("download" | "runtime" | "unpack" | "test", done, total).
pub fn install(engine_dir: &Path, rel: &Release, cancel: &AtomicBool, progress: &mut dyn FnMut(&str, u64, u64)) -> Result<String> {
    if !valid_name(&rel.build_name) || !valid_name(&rel.asset) { bail!("Invalid engine package name."); }
    std::fs::create_dir_all(engine_dir)?;
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).open(engine_dir.join(".install.lock"))?;
    lock.try_lock().context("Another engine installation is in progress")?;
    let dst = engine_dir.join(&rel.build_name);
    if dst.is_dir() && start_check(&dst).is_ok() {
        use_build(engine_dir, &rel.build_name)?;
        return Ok(rel.build_name.clone());
    }
    let tmp = engine_dir.join(format!(".tmp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp)?;
    let result = (|| -> Result<String> {
        let archive = tmp.join(&rel.asset);
        fetch_checked(&rel.url, &archive, cancel, &mut |d, t| progress("download", d, t))?;
        let unpacked = tmp.join("build");
        progress("unpack", 0, 1);
        extract(&archive, &unpacked)?;
        let root = server_root(&unpacked).context("the downloaded build has no llama-server")?;
        if let Some(rt) = &rel.runtime_url {
            let name = rt.rsplit('/').next().unwrap_or("cudart.zip");
            let rt_archive = tmp.join(name);
            fetch_checked(rt, &rt_archive, cancel, &mut |d, t| progress("runtime", d, t))?;
            let rt_dir = tmp.join("runtime");
            extract(&rt_archive, &rt_dir)?;
            move_files(&rt_dir, &root)?;
        }
        progress("test", 0, 1);
        let ver = start_check(&root).context("the downloaded engine build does not start; nothing was installed")?;
        std::fs::write(root.join("SOURCE.txt"), format!("{}\n{}\nllama-server {ver}\n", rel.tag, rel.url))?;
        let previous = engine_dir.join(format!(".replaced-{}-{}", rel.build_name, crate::util::stamp()));
        let replacing = dst.exists();
        if replacing { std::fs::rename(&dst, &previous).context("Close the active engine before replacing it")?; }
        if let Err(e) = std::fs::rename(&root, &dst) {
            if replacing { std::fs::rename(&previous, &dst).with_context(|| format!("Old engine preserved at {}", previous.display()))?; }
            return Err(e).context("Installing the verified engine");
        }
        use_build(engine_dir, &rel.build_name)?;
        if replacing { let _ = std::fs::remove_dir_all(previous); }
        Ok(rel.build_name.clone())
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn backends(driver: (u32, u32), cc: u32) -> Vec<String> {
        cuda_targets(driver, cc).unwrap().into_iter().map(|t| t.backend).collect()
    }

    #[test]
    fn every_family_finds_its_own_architectures() {
        for f in FAMILIES {
            for &a in f.archs {
                assert_eq!(family_for(a).map(|x| x.name), Some(f.name), "compute capability {a}");
            }
        }
    }

    #[test]
    fn newer_minor_versions_run_the_code_below_them() {
        assert_eq!(family_for(53).unwrap().name, "maxwell"); // Jetson TX1 runs 5.2 code
        assert_eq!(family_for(62).unwrap().name, "pascal");
        assert_eq!(family_for(72).unwrap().name, "volta");
        assert_eq!(family_for(87).unwrap().name, "ampere"); // Jetson Orin: 8.6 code (8.9 is newer)
        assert_eq!(family_for(101).unwrap().name, "blackwell-dc");
        assert!(family_for(121).is_none(), "12.0a code runs on 12.0 only");
        assert!(family_for(35).is_none());
    }

    #[test]
    fn cuda_13_only_with_its_driver_and_from_turing() {
        assert_eq!(backends((13, 5), 89), ["cuda-13.5-ada-hopper", "cuda-12.9-ada-hopper"]);
        assert_eq!(backends((13, 0), 89), ["cuda-12.9-ada-hopper"]);
        assert_eq!(backends((13, 5), 61), ["cuda-12.9-pascal"]);
        assert_eq!(backends((12, 0), 120), ["cuda-12.9-blackwell"]);
        assert!(cuda_targets((11, 8), 86).is_err());
    }

    #[test]
    fn asset_names_match_the_workflow() {
        let (main, rt) = asset_names("limn-engine-abc1234", "cuda-13.5-ada-hopper");
        let (mac, mac_rt) = asset_names("limn-engine-abc1234", "metal");
        assert_eq!(mac, "llama-limn-engine-abc1234-bin-macos-arm64.tar.gz");
        assert!(mac_rt.is_none());
        if cfg!(windows) {
            assert_eq!(main, "llama-limn-engine-abc1234-bin-win-cuda-13.5-ada-hopper-x64.zip");
            assert_eq!(rt.unwrap(), "cudart-llama-bin-win-cuda-13.5-x64.zip");
        } else {
            assert_eq!(main, "llama-limn-engine-abc1234-bin-ubuntu-cuda-13.5-ada-hopper-x64.tar.gz");
            assert_eq!(rt.unwrap(), "cudart-llama-limn-engine-abc1234-bin-ubuntu-cuda-13.5-x64.tar.gz");
        }
    }
}
