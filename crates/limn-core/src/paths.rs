//! Where Limn keeps things (Sift's `paths.rs`; MASTER_PLAN section 4).
//!
//! - **Engine folder** (llama.cpp builds) and **models folder** (the GGUF files): chosen by the
//!   user (Setup, the Engine and Models pages, `limn engine folder` / `limn models
//!   folder`). No default: nothing is downloaded before a folder is chosen, never into `%APPDATA%`.
//! - **Settings file**: `%APPDATA%\app.xync.svg\settings.toml`, or
//!   `Data\settings.toml` beside the executable when a file named `portable` is there.
//!   `XYNC_SVG_SETTINGS` overrides it.
//! - Development overrides for one process: `XYNC_SVG_ENGINE_DIR`, `XYNC_SVG_MODELS_DIR`.

use std::path::PathBuf;
use std::sync::OnceLock;

use anyhow::{Result, anyhow};

pub const APP_ID: &str = "app.xync.svg";

static RESOURCE_DIR: OnceLock<PathBuf> = OnceLock::new();

/// The window registers its bundled resource folder (catalog) at startup.
pub fn set_resource_dir(dir: PathBuf) {
    let _ = RESOURCE_DIR.set(dir);
}

fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe().ok().and_then(|e| e.parent().map(PathBuf::from))
}

pub fn portable_dir() -> Option<PathBuf> {
    exe_dir().filter(|d| d.join("portable").exists()).map(|d| d.join("Data"))
}

pub fn config_dir() -> PathBuf {
    if let Some(d) = portable_dir() {
        return d;
    }
    #[cfg(windows)]
    {
        match std::env::var_os("APPDATA") {
            Some(a) => PathBuf::from(a).join(APP_ID),
            None => exe_dir().unwrap_or_default().join("Data"),
        }
    }
    #[cfg(target_os = "macos")]
    {
        match std::env::var_os("HOME") {
            Some(h) => PathBuf::from(h).join("Library").join("Application Support").join(APP_ID),
            None => exe_dir().unwrap_or_default().join("Data"),
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(x) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
            return PathBuf::from(x).join(APP_ID);
        }
        match std::env::var_os("HOME") {
            Some(h) => PathBuf::from(h).join(".config").join(APP_ID),
            None => exe_dir().unwrap_or_default().join("Data"),
        }
    }
}

pub fn settings_file() -> PathBuf {
    match std::env::var_os("XYNC_SVG_SETTINGS") {
        Some(p) => PathBuf::from(p),
        None => config_dir().join("settings.toml"),
    }
}

/// The window's and the engine's logs: beside the settings file.
pub fn log_dir() -> PathBuf {
    settings_file().parent().map(|d| d.join("logs")).unwrap_or_else(|| config_dir().join("logs"))
}

fn folder(env: &str, pick: impl Fn(&crate::config::Folders) -> String, what: &str, cmd: &str) -> Result<PathBuf> {
    if let Some(p) = std::env::var_os(env).filter(|p| !p.is_empty()) {
        return Ok(PathBuf::from(p));
    }
    let saved = crate::config::Config::load().map(|c| pick(&c.folders)).unwrap_or_default();
    if saved.trim().is_empty() {
        return Err(anyhow!("No {what} folder set. Choose one in the app (Setup), or run: xync-svg-cli {cmd} folder <path>"));
    }
    Ok(PathBuf::from(saved.trim()))
}

pub fn engine_dir() -> Result<PathBuf> {
    folder("XYNC_SVG_ENGINE_DIR", |f| f.engine_dir.clone(), "engine", "engine")
}

pub fn models_dir() -> Result<PathBuf> {
    folder("XYNC_SVG_MODELS_DIR", |f| f.models_dir.clone(), "models", "models")
}

/// `catalog/` (the pinned model files): `XYNC_SVG_CATALOG_DIR`, the bundle, beside the
/// executable, or an ancestor folder (development: the repository's `catalog/`).
pub fn catalog_dir() -> PathBuf {
    if let Ok(p) = std::env::var("XYNC_SVG_CATALOG_DIR") {
        return PathBuf::from(p);
    }
    let mut bases: Vec<PathBuf> = RESOURCE_DIR.get().cloned().into_iter().collect();
    if let Some(d) = exe_dir() {
        bases.extend(d.ancestors().take(6).map(PathBuf::from));
    }
    for base in bases {
        let p = base.join("catalog");
        if p.join(crate::models::CATALOG_FILE).is_file() {
            return p;
        }
    }
    #[cfg(debug_assertions)]
    {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../catalog")
    }
    #[cfg(not(debug_assertions))]
    {
        exe_dir().unwrap_or_default().join("catalog")
    }
}
