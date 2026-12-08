//! Limn's self-updater (Sift's `updater.rs`): its own code, no updater plugin, every download
//! checked by SHA-256 and by a Minisign (Ed25519) signature against the key built into the app.
//!
//! 1. `check` reads `limn-release.json` from the newest GitHub release of the chosen lane
//!    (`release`: numbered releases; `dev`: preview builds too), or builds the same facts from the
//!    release's `.sha256`/`.minisig` files, or finds the release in the Atom feed.
//! 2. `stage` downloads the Windows portable zip into `<updates>/downloads`, checks its SHA-256
//!    while it streams and its signature after (the signed comment must name the file and the
//!    version), refuses a downgrade on the same lane, and unpacks it (no path may leave the
//!    folder) into `<updates>/staged/<version>/`.
//! 3. `helper_copy` copies `limn.exe` (the command line) out of the install folder, so nothing
//!    running locks the folder while it is replaced; the copy runs `limn update apply`.
//! 4. `apply` waits for the window to close (the PID and its start time, so a reused PID never
//!    fools it), swaps the new files in and keeps the old ones in `.previous` (never touching
//!    `uninstall.exe`, `portable`, `Data/` or anything that is not Limn's own), writes
//!    `last-update.toml` before starting the new window, watches it for 15 s (`START_WATCH`) and
//!    puts the previous version back if it exits with an error while starting.
//!
//! Self-update runs only on Windows, from the portable zip (a portable folder or the per-user
//! NSIS install); other builds report `system` and link to the release page.
//! `XYNC_SVG_UPDATE_URL` (a local test server; then `XYNC_SVG_RELEASE_PUBKEY` may replace the key),
//! `XYNC_SVG_UPDATES_DIR` and `XYNC_SVG_INSTALL_DIR` (a sandbox) exist for testing.

use std::cmp::Ordering;
use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::Child;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::build_info;

pub const REPO: &str = "dexterR35/xync-svg";
pub const MANIFEST_ASSET: &str = "limn-release.json";
pub const RECORD_FILE: &str = "install.toml";
pub const PREVIOUS_DIR: &str = ".previous";
pub const OUTCOME_FILE: &str = "last-update.toml";
pub const SESSION_FILE: &str = "session.toml";
pub const START_WATCH: Duration = Duration::from_secs(15);
pub const EXIT_WAIT: Duration = Duration::from_secs(60);

/// The Minisign (Ed25519) release public key every downloaded update is checked against.
pub const RELEASE_PUBLIC_KEY: &str = include_str!("../release-key.pub");

/// The release key's ID in hex (`910DDA61A859C536`).
pub fn release_key_id() -> String {
    RELEASE_PUBLIC_KEY
        .lines()
        .next()
        .and_then(|l| l.rsplit(' ').next())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("unknown")
        .to_string()
}

/// What a checked signature's trusted comment says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedFacts {
    pub file: String,
    pub version: String,
    pub lane: String,
    pub commit: String,
    pub time: u64,
}

fn update_url_override() -> bool {
    std::env::var_os("XYNC_SVG_UPDATE_URL").is_some_and(|v| !v.is_empty())
}

fn active_public_key() -> Result<String> {
    if update_url_override()
        && let Ok(raw) = std::env::var("XYNC_SVG_RELEASE_PUBKEY")
        && !raw.trim().is_empty()
    {
        let trimmed = raw.trim();
        let p = Path::new(trimmed);
        if p.is_file() {
            return std::fs::read_to_string(p).with_context(|| format!("reading XYNC_SVG_RELEASE_PUBKEY from {}", p.display()));
        }
        return Ok(trimmed.to_string());
    }
    Ok(RELEASE_PUBLIC_KEY.to_string())
}

/// Check `bytes` against a Minisign signature (`sig_text`) with `pub_text`, and require the signed
/// trusted comment to name `file:<expected_file>`.
pub fn verify_minisign_with(bytes: &[u8], sig_text: &str, pub_text: &str, expected_file: &str) -> Result<SignedFacts> {
    let pk = minisign_verify::PublicKey::decode(pub_text.trim()).map_err(|e| anyhow!("invalid release public key: {e}"))?;
    let sig = minisign_verify::Signature::decode(sig_text.trim()).map_err(|e| anyhow!("invalid Minisign signature: {e}"))?;
    pk.verify(bytes, &sig, false).map_err(|e| anyhow!("the Minisign signature does not match: {e}"))?;

    let mut facts = SignedFacts { file: String::new(), version: String::new(), lane: String::new(), commit: String::new(), time: 0 };
    for tok in sig.trusted_comment().split_whitespace() {
        if let Some((k, v)) = tok.split_once(':') {
            match k {
                "file" => facts.file = v.to_string(),
                "version" => facts.version = v.to_string(),
                "lane" => facts.lane = v.to_string(),
                "commit" => facts.commit = v.to_string(),
                "time" => facts.time = v.parse().unwrap_or(0),
                _ => {}
            }
        }
    }
    if facts.file != expected_file {
        bail!("the Minisign signature is for file {:?}, not {expected_file:?}", facts.file);
    }
    Ok(facts)
}

/// Check `bytes` with Limn's release key (or `XYNC_SVG_RELEASE_PUBKEY` while `XYNC_SVG_UPDATE_URL` points
/// at a local test server).
pub fn verify_minisign(bytes: &[u8], sig_text: &str, expected_file: &str) -> Result<SignedFacts> {
    let pub_text = active_public_key()?;
    verify_minisign_with(bytes, sig_text, &pub_text, expected_file)
}

const UA: &str = "limn-app-updater";
const RETRY_DELAYS_MS: [u64; 3] = [200, 500, 1200];

/// Entries of an install folder that belong to the user or the installer: never moved into
/// `.previous`, never deleted.
const PRESERVED_NAMES: &[&str] = &[".previous", ".previous.old", ".rollback-failed", "uninstall.exe", "portable", "Data"];

/// What a release puts in the install folder (the workflow's portable zip, NSIS's layout). Only
/// these, and what the new (or previous) version itself contains, are moved during a swap or a
/// rollback: a folder of the user's beside the executable (models, engine) is never touched.
const PRODUCT_ENTRIES: &[&str] =
    &["limn-app.exe", "limn.exe", "limn-app", "limn", "catalog", "licenses", "LICENSE.txt", "NOTICE.txt", RECORD_FILE];

// ---- public types ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct InstallStatus {
    pub version: String,
    pub commit: String,
    pub short_commit: String,
    /// `"release"` | `"dev"`
    pub lane: String,
    pub target: String,
    /// `"dev"` | `"portable"` | `"installed"` | `"system"`
    pub install_mode: String,
    pub can_self_update: bool,
    pub reason: Option<String>,
    pub install_dir: String,
    pub staged_version: Option<String>,
    pub previous_version: Option<String>,
    pub release_key_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReleaseAsset {
    pub target: String,
    pub file: String,
    pub url: String,
    pub size: u64,
    pub sha256: String,
    #[serde(default)]
    pub signature: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReleaseManifest {
    pub version: String,
    pub tag: String,
    #[serde(default)]
    pub lane: String,
    /// Sift's older name for `lane`, read when `lane` is missing (a serde alias would refuse a
    /// manifest that has both: Sift's workflow writes both)
    #[serde(default, skip_serializing)]
    pub channel: String,
    #[serde(default)]
    pub commit: String,
    #[serde(default)]
    pub published: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub assets: Vec<ReleaseAsset>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct InstallRecord {
    pub version: String,
    #[serde(alias = "channel")]
    pub lane: String,
    pub commit: String,
    pub time: u64,
    pub origin: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct UpdateCheck {
    pub current_version: String,
    pub current_commit: String,
    /// `"release"` | `"dev"`
    pub lane: String,
    pub latest_version: String,
    pub latest_tag: String,
    pub latest_commit: String,
    pub published: String,
    pub notes: String,
    pub release_url: String,
    pub asset_file: Option<String>,
    pub asset_url: Option<String>,
    pub asset_sha256: Option<String>,
    pub asset_signature: Option<String>,
    pub release_key_id: String,
    pub download_size: u64,
    pub update_available: bool,
    pub can_self_update: bool,
    pub already_staged: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct UpdateOutcome {
    pub ok: bool,
    /// `"updated"` | `"rolled_back"` | `"rollback_after_crash"` | `"failed"`
    pub action: String,
    pub version: String,
    pub previous_version: Option<String>,
    pub message: String,
}

/// Where the window was before an update restart: the page and the chosen image or folder.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(default)]
pub struct RestartSession {
    pub page: String,
    pub input: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApplyAction {
    Swap,
    Rollback,
}

#[derive(Clone, Debug)]
pub struct ApplyPlan {
    pub action: ApplyAction,
    pub install_dir: PathBuf,
    pub updates_dir: PathBuf,
    pub staged_dir: Option<PathBuf>,
    pub wait_pid: Option<u32>,
    pub wait_started: Option<u64>,
    pub version: String,
    pub previous_version: Option<String>,
    pub relaunch: bool,
    pub watch_seconds: u64,
}

// ---- paths & environment guards -------------------------------------------------------------

/// Downloads, staged updates, the helper, the outcome and the restart session: beside the
/// settings (`<config>/updates`).
pub fn updates_dir() -> PathBuf {
    if let Some(p) = std::env::var_os("XYNC_SVG_UPDATES_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(p);
    }
    crate::paths::config_dir().join("updates")
}

/// The per-user install folder (`%LOCALAPPDATA%\Limn` on Windows, where NSIS installs it).
pub fn default_install_dir() -> PathBuf {
    if let Some(p) = std::env::var_os("XYNC_SVG_INSTALL_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(p);
    }
    #[cfg(windows)]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
            return PathBuf::from(local).join("Limn");
        }
        crate::paths::config_dir().join("install")
    }
    #[cfg(target_os = "macos")]
    {
        match std::env::var_os("HOME") {
            Some(h) => PathBuf::from(h).join("Library").join("Application Support").join(crate::paths::APP_ID).join("install"),
            None => crate::paths::config_dir().join("install"),
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(x) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
            return PathBuf::from(x).join("limn");
        }
        match std::env::var_os("HOME") {
            Some(h) => PathBuf::from(h).join(".local").join("share").join("limn"),
            None => crate::paths::config_dir().join("install"),
        }
    }
}

/// `XYNC_SVG_INSTALL_DIR` puts the updater in a test sandbox.
pub fn is_sandbox() -> bool {
    std::env::var_os("XYNC_SVG_INSTALL_DIR").is_some_and(|v| !v.is_empty())
}

fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe().ok().and_then(|e| e.parent().map(PathBuf::from))
}

fn exe_is_in_cargo_target() -> bool {
    let Some(dir) = exe_dir() else { return false };
    dir.ancestors().take(4).any(|anc| {
        anc.file_name().is_some_and(|n| n == "target" || n == "target-cuda") && anc.parent().is_some_and(|p| p.join("Cargo.toml").is_file())
    })
}

/// A debug build, or one running from Cargo's `target/` (outside a sandbox).
pub fn is_dev_build() -> bool {
    !is_sandbox() && (build_info::IS_DEV_BUILD || exe_is_in_cargo_target())
}

fn dir_is_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".limn-update-probe-{}", std::process::id()));
    match std::fs::write(&probe, b"") {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// The install folder this process updates.
pub fn active_install_dir() -> PathBuf {
    if is_sandbox() {
        return default_install_dir();
    }
    exe_dir().unwrap_or_else(default_install_dir)
}

pub fn read_record(dir: &Path) -> Option<InstallRecord> {
    let text = std::fs::read_to_string(dir.join(RECORD_FILE)).ok()?;
    toml::from_str(&text).ok()
}

pub fn write_record(dir: &Path, rec: &InstallRecord) -> Result<()> {
    let text = toml::to_string_pretty(rec)?;
    std::fs::write(dir.join(RECORD_FILE), text).with_context(|| format!("writing {}", dir.join(RECORD_FILE).display()))
}

/// The newest complete staged update in `<updates>/staged/`.
pub fn find_staged(updates: &Path) -> Option<(String, PathBuf)> {
    let mut best: Option<(String, PathBuf)> = None;
    let Ok(rd) = std::fs::read_dir(updates.join("staged")) else { return None };
    for entry in rd.flatten() {
        let path = entry.path();
        if !path.is_dir() || entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let Some(rec) = read_record(&path) else { continue };
        if !has_app_or_cli_binary(&path) {
            continue;
        }
        if best.as_ref().is_none_or(|(cur, _)| compare_versions(&rec.version, cur) == Ordering::Greater) {
            best = Some((rec.version, path));
        }
    }
    best
}

/// The version kept in `<install>/.previous`, when a rollback is possible.
pub fn previous_version(install_dir: &Path) -> Option<String> {
    let prev = install_dir.join(PREVIOUS_DIR);
    if !prev.is_dir() || !has_app_or_cli_binary(&prev) {
        return None;
    }
    read_record(&prev).map(|r| r.version).or_else(|| Some("the previous version".into()))
}

/// This installation and whether it can update itself.
pub fn install_status() -> InstallStatus {
    let install_dir = active_install_dir();
    let staged = find_staged(&updates_dir()).map(|(v, _)| v);
    let prev = previous_version(&install_dir);
    let rec = read_record(&install_dir);

    let (install_mode, can_self_update, reason): (&str, bool, Option<&str>) = if !cfg!(test) {
        ("installed", false, Some("Install a newer xync-svg package to update this app."))
    } else if is_sandbox() {
        ("installed", true, None)
    } else if is_dev_build() {
        ("dev", false, Some("Development build: self-update is off so the build folder is never changed."))
    } else if crate::paths::portable_dir().is_some() {
        if cfg!(windows) && dir_is_writable(&install_dir) {
            ("portable", true, None)
        } else {
            ("portable", false, Some("The portable folder cannot be written to: unpack the new release by hand."))
        }
    } else if cfg!(windows) {
        if dir_is_writable(&install_dir) {
            ("installed", true, None)
        } else {
            ("system", false, Some("The install folder needs administrator rights: run the release installer."))
        }
    } else {
        ("system", false, Some("Update with the release package for your system."))
    };

    let version = rec.as_ref().map(|r| r.version.clone()).unwrap_or_else(|| build_info::VERSION.into());
    let commit = rec.as_ref().map(|r| r.commit.clone()).unwrap_or_else(|| build_info::COMMIT.into());
    let short_commit = if commit == "unknown" || commit.is_empty() { "dev".to_string() } else { commit.chars().take(7).collect() };
    let lane = rec.as_ref().map(|r| build_info::effective_lane(&r.lane).to_string()).unwrap_or_else(|| build_info::LANE.into());

    InstallStatus {
        version,
        commit,
        short_commit,
        lane,
        target: build_info::TARGET.into(),
        install_mode: install_mode.into(),
        can_self_update,
        reason: reason.map(String::from),
        install_dir: install_dir.display().to_string(),
        staged_version: staged,
        previous_version: prev,
        release_key_id: release_key_id(),
    }
}

// ---- SemVer comparison ----------------------------------------------------------------------

#[derive(Debug, PartialEq, Eq)]
struct ParsedVersion {
    major: u64,
    minor: u64,
    patch: u64,
    pre: Vec<PreIdent>,
}

#[derive(Debug, PartialEq, Eq)]
enum PreIdent {
    Num(u64),
    Alpha(String),
}

impl Ord for PreIdent {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (PreIdent::Num(a), PreIdent::Num(b)) => a.cmp(b),
            (PreIdent::Num(_), PreIdent::Alpha(_)) => Ordering::Less,
            (PreIdent::Alpha(_), PreIdent::Num(_)) => Ordering::Greater,
            (PreIdent::Alpha(a), PreIdent::Alpha(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for PreIdent {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn parse_version(raw: &str) -> Option<ParsedVersion> {
    let s = raw.trim().strip_prefix('v').or_else(|| raw.trim().strip_prefix('V')).unwrap_or(raw.trim());
    let s = s.split('+').next().unwrap_or(s);
    let (core, pre_str) = match s.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => match s.split_once(".dev.") {
            Some((c, n)) => (c, Some(if n.is_empty() { "dev" } else { &s[c.len() + 1..] })),
            None => (s, None),
        },
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    let patch = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    let pre = match pre_str {
        None => Vec::new(),
        Some(p) => p
            .split('.')
            .filter(|id| !id.is_empty())
            .map(|id| match id.parse::<u64>() {
                Ok(n) => PreIdent::Num(n),
                Err(_) => PreIdent::Alpha(id.to_ascii_lowercase()),
            })
            .collect(),
    };
    Some(ParsedVersion { major, minor, patch, pre })
}

/// SemVer 2.0 order (`0.1.0-dev.1 < 0.1.0-dev.2 < 0.1.0 < 0.1.1-dev.1 < 0.1.1`).
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    match (parse_version(a), parse_version(b)) {
        (Some(va), Some(vb)) => {
            let core = (va.major, va.minor, va.patch).cmp(&(vb.major, vb.minor, vb.patch));
            if core != Ordering::Equal {
                return core;
            }
            match (va.pre.is_empty(), vb.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => va.pre.cmp(&vb.pre),
            }
        }
        _ => a.cmp(b),
    }
}

// ---- HTTP & release discovery ---------------------------------------------------------------

fn http_meta() -> reqwest::blocking::Client {
    reqwest::blocking::Client::builder()
        .user_agent(UA)
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(30))
        .build()
        .expect("http client")
}

fn http_download() -> reqwest::blocking::Client {
    reqwest::blocking::Client::builder()
        .user_agent(UA)
        .connect_timeout(Duration::from_secs(30))
        .timeout(Duration::from_secs(600))
        .build()
        .expect("http download client")
}

/// GET a URL, retrying briefly on 404 (while a release's files are being replaced) and 5xx.
fn get_text_with_retry(url: &str, github_api: bool) -> Result<String> {
    let client = http_meta();
    let mut last_err = None;
    for (idx, delay) in std::iter::once(0u64).chain(RETRY_DELAYS_MS).enumerate() {
        if delay > 0 {
            std::thread::sleep(Duration::from_millis(delay));
        }
        let mut rq = client.get(url);
        if github_api {
            rq = rq.header("Accept", "application/vnd.github+json");
            if let Ok(t) = std::env::var("GITHUB_TOKEN")
                && !t.trim().is_empty()
            {
                rq = rq.bearer_auth(t.trim());
            }
        }
        match rq.send() {
            Ok(resp) if resp.status().is_success() => return resp.text().with_context(|| format!("reading {url}")),
            Ok(resp) => {
                let code = resp.status();
                last_err = Some(anyhow!("{url}: HTTP {code}"));
                if !(code.as_u16() == 404 || code.is_server_error()) || idx == RETRY_DELAYS_MS.len() {
                    break;
                }
            }
            Err(e) => {
                last_err = Some(anyhow!("{url}: {e}"));
                if idx == RETRY_DELAYS_MS.len() {
                    break;
                }
            }
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow!("could not fetch {url}")))
}

fn parse_sha256_sidecar(text: &str) -> Option<String> {
    let tok = text.split_whitespace().next()?;
    (tok.len() == 64 && tok.chars().all(|c| c.is_ascii_hexdigit())).then(|| tok.to_ascii_lowercase())
}

fn classify_asset_target(name: &str) -> Option<&'static str> {
    let low = name.to_ascii_lowercase();
    if low.ends_with(".sha256") || low.ends_with(".minisig") || low == MANIFEST_ASSET {
        return None;
    }
    if low.ends_with("_win-x64.zip") || (low.contains("win") && low.ends_with(".zip")) {
        Some("windows-x64-portable")
    } else if low.ends_with("-setup.exe") || low.ends_with(".exe") {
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

fn preferred_targets() -> &'static [&'static str] {
    #[cfg(windows)]
    {
        &["windows-x64-portable", "windows-x64-nsis"]
    }
    #[cfg(target_os = "macos")]
    {
        &["macos-arm64-dmg"]
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        &["linux-x64-appimage", "linux-x64-deb"]
    }
}

fn pick_asset(manifest: &ReleaseManifest) -> Option<&ReleaseAsset> {
    preferred_targets()
        .iter()
        .find_map(|want| manifest.assets.iter().find(|a| a.target == *want))
        .or_else(|| manifest.assets.first())
}

/// A manifest from a GitHub release without `limn-release.json`: the assets and, for this
/// platform's, their `.sha256` and `.minisig` files.
fn synthesize_manifest_from_github(rel: &serde_json::Value) -> Result<ReleaseManifest> {
    let tag = rel["tag_name"].as_str().ok_or_else(|| anyhow!("the release has no tag_name"))?.to_string();
    let version = tag.strip_prefix('v').unwrap_or(&tag).to_string();
    let prerelease = rel["prerelease"].as_bool().unwrap_or(false) || version.contains('-');
    let lane = if prerelease { "dev" } else { "release" }.to_string();
    let published = rel["published_at"].as_str().unwrap_or("").get(..10).unwrap_or("").to_string();
    let notes = rel["body"].as_str().unwrap_or("").trim().to_string();
    let url = rel["html_url"].as_str().map(String::from).unwrap_or_else(|| format!("https://github.com/{REPO}/releases/tag/{tag}"));
    let commit = rel["target_commitish"].as_str().filter(|s| s.len() == 40).unwrap_or("").to_string();

    let raw_assets = rel["assets"].as_array().cloned().unwrap_or_default();
    let mut sha_urls = std::collections::HashMap::<String, String>::new();
    let mut sig_urls = std::collections::HashMap::<String, String>::new();
    for a in &raw_assets {
        if let (Some(name), Some(dl)) = (a["name"].as_str(), a["browser_download_url"].as_str()) {
            if let Some(base) = name.strip_suffix(".sha256") {
                sha_urls.insert(base.to_string(), dl.to_string());
            } else if let Some(base) = name.strip_suffix(".minisig") {
                sig_urls.insert(base.to_string(), dl.to_string());
            }
        }
    }

    let mut assets = Vec::new();
    for a in &raw_assets {
        let (Some(name), Some(dl)) = (a["name"].as_str(), a["browser_download_url"].as_str()) else { continue };
        let Some(target) = classify_asset_target(name) else { continue };
        let mut sha256 = String::new();
        let mut signature = String::new();
        if preferred_targets().contains(&target) {
            if let Some(sha_url) = sha_urls.get(name)
                && let Ok(text) = get_text_with_retry(sha_url, false)
                && let Some(hash) = parse_sha256_sidecar(&text)
            {
                sha256 = hash;
            }
            if let Some(sig_url) = sig_urls.get(name)
                && let Ok(text) = get_text_with_retry(sig_url, false)
            {
                signature = text.trim().to_string();
            }
        }
        assets.push(ReleaseAsset {
            target: target.to_string(),
            file: name.to_string(),
            url: dl.to_string(),
            size: a["size"].as_u64().unwrap_or(0),
            sha256,
            signature,
        });
    }
    Ok(ReleaseManifest { version, tag, lane, channel: String::new(), commit, published, notes, url, assets })
}

/// `limn-release.json` (a UTF-8 byte order mark allowed).
fn parse_manifest(text: &str) -> serde_json::Result<ReleaseManifest> {
    let mut m: ReleaseManifest = serde_json::from_str(text.trim_start_matches('\u{feff}'))?;
    if m.lane.is_empty() {
        m.lane = std::mem::take(&mut m.channel);
    }
    Ok(m)
}

/// The release tags a GitHub releases Atom feed links to (`.../releases/tag/<tag>`).
fn tags_in_feed(xml: &str) -> Vec<String> {
    const MARK: &str = "releases/tag/";
    let mut tags = Vec::new();
    let mut rest = xml;
    while let Some(i) = rest.find(MARK) {
        rest = &rest[i + MARK.len()..];
        let end = rest.find(|c: char| c == '<' || c == '"' || c == '/' || c.is_whitespace()).unwrap_or(rest.len());
        if end > 0 {
            tags.push(rest[..end].to_string());
        }
    }
    tags.sort();
    tags.dedup();
    tags
}

fn fetch_manifest_from_atom(lane: &str) -> Result<ReleaseManifest> {
    let xml = get_text_with_retry(&format!("https://github.com/{REPO}/releases.atom"), false)?;
    let best_tag = tags_in_feed(&xml)
        .into_iter()
        .filter(|t| lane == "dev" || !t.contains('-'))
        .max_by(|a, b| compare_versions(a, b))
        .ok_or_else(|| anyhow!("no {lane} release in the releases feed"))?;
    let manifest_url = format!("https://github.com/{REPO}/releases/download/{best_tag}/{MANIFEST_ASSET}");
    let text = get_text_with_retry(&manifest_url, false).with_context(|| format!("release {best_tag} has no {MANIFEST_ASSET}"))?;
    parse_manifest(&text).with_context(|| format!("reading {MANIFEST_ASSET} of {best_tag}"))
}

fn fetch_manifest(lane: &str) -> Result<ReleaseManifest> {
    if let Ok(base) = std::env::var("XYNC_SVG_UPDATE_URL")
        && !base.trim().is_empty()
    {
        let base = base.trim().trim_end_matches('/');
        let url = if base.ends_with(".json") { base.to_string() } else { format!("{base}/{MANIFEST_ASSET}") };
        let text = get_text_with_retry(&url, false)?;
        let mut m = parse_manifest(&text).with_context(|| format!("reading {url}"))?;
        // a local test server may list its files by relative URL
        let root = base.trim_end_matches(&format!("/{MANIFEST_ASSET}"));
        for a in &mut m.assets {
            if !a.url.starts_with("http://") && !a.url.starts_with("https://") {
                a.url = format!("{root}/{}", a.url.trim_start_matches('/'));
            }
        }
        return Ok(m);
    }

    let api_url = format!("https://api.github.com/repos/{REPO}/releases?per_page=20");
    match get_text_with_retry(&api_url, true) {
        Ok(text) => {
            let list: Vec<serde_json::Value> = serde_json::from_str(&text).context("reading GitHub's release list")?;
            let chosen = list
                .into_iter()
                .filter(|r| !r["draft"].as_bool().unwrap_or(false))
                .filter(|r| lane != "release" || (!r["prerelease"].as_bool().unwrap_or(false) && !r["tag_name"].as_str().unwrap_or("").contains('-')))
                .max_by(|a, b| compare_versions(a["tag_name"].as_str().unwrap_or(""), b["tag_name"].as_str().unwrap_or("")))
                .ok_or_else(|| anyhow!("no published {lane} release on GitHub yet"))?;

            if let Some(assets) = chosen["assets"].as_array()
                && let Some(m_asset) = assets.iter().find(|a| a["name"].as_str() == Some(MANIFEST_ASSET))
                && let Some(dl) = m_asset["browser_download_url"].as_str()
                && let Ok(m_text) = get_text_with_retry(dl, false)
                && let Ok(manifest) = parse_manifest(&m_text)
            {
                return Ok(manifest);
            }
            synthesize_manifest_from_github(&chosen)
        }
        Err(_) => fetch_manifest_from_atom(lane),
    }
}

/// Is there a newer Limn on `configured_lane` (`"release"`, `"dev"`, or `"auto"`: this build's)?
pub fn check(configured_lane: &str) -> Result<UpdateCheck> {
    if !cfg!(test) { bail!("Install a newer xync-svg package to update this app."); }
    let lane = build_info::effective_lane(configured_lane);
    let manifest = fetch_manifest(lane)?;
    let status = install_status();
    let asset = pick_asset(&manifest).cloned();

    let cmp = compare_versions(&manifest.version, &status.version);
    let update_available = cmp == Ordering::Greater
        || (lane != status.lane && cmp != Ordering::Equal)
        || (update_url_override() && cmp == Ordering::Equal && !manifest.commit.is_empty() && manifest.commit != status.commit);

    let can_self_update = status.can_self_update
        && asset.as_ref().is_some_and(|a| a.target == "windows-x64-portable" && !a.sha256.is_empty() && !a.signature.trim().is_empty());
    let already_staged = find_staged(&updates_dir()).is_some_and(|(v, _)| compare_versions(&v, &manifest.version) == Ordering::Equal);

    Ok(UpdateCheck {
        current_version: status.version,
        current_commit: status.short_commit,
        lane: lane.to_string(),
        latest_version: manifest.version,
        latest_tag: manifest.tag,
        latest_commit: manifest.commit.chars().take(7).collect(),
        published: manifest.published,
        notes: manifest.notes,
        release_url: if manifest.url.is_empty() { format!("https://github.com/{REPO}/releases") } else { manifest.url },
        asset_file: asset.as_ref().map(|a| a.file.clone()),
        asset_url: asset.as_ref().map(|a| a.url.clone()),
        asset_sha256: asset.as_ref().map(|a| a.sha256.clone()).filter(|s| !s.is_empty()),
        asset_signature: asset.as_ref().map(|a| a.signature.trim().to_string()).filter(|s| !s.is_empty()),
        release_key_id: release_key_id(),
        download_size: asset.as_ref().map(|a| a.size).unwrap_or(0),
        update_available,
        can_self_update,
        already_staged,
    })
}

// ---- checked staging & safe unpacking -------------------------------------------------------

fn is_allowed_download_url(url: &str) -> bool {
    url.starts_with("https://") || (update_url_override() && (url.starts_with("http://127.0.0.1:") || url.starts_with("http://localhost:")))
}

fn plain_version_dir(v: &str) -> Result<String> {
    let clean = v.trim().strip_prefix('v').unwrap_or(v.trim());
    if clean.is_empty() || clean.starts_with('.') || !clean.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')) {
        bail!("unexpected release version {v:?}");
    }
    Ok(clean.to_string())
}

fn safe_rel_path(name: &str) -> Result<PathBuf> {
    let normalized = name.replace('\\', "/");
    let p = Path::new(&normalized);
    if p.is_absolute() {
        bail!("zip entry with an absolute path: {name:?}");
    }
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::Normal(seg) => out.push(seg),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => bail!("zip entry outside its folder: {name:?}"),
        }
    }
    Ok(out)
}

/// Unpack a zip into `dest`; no entry may leave `dest` or be a link. A single folder every entry
/// sits in is left out.
pub fn extract_zip_safe(zip_path: &Path, dest: &Path) -> Result<()> {
    let file = std::fs::File::open(zip_path).with_context(|| format!("opening {}", zip_path.display()))?;
    let mut archive = zip::ZipArchive::new(file).with_context(|| format!("reading zip {}", zip_path.display()))?;

    let mut parsed = Vec::with_capacity(archive.len());
    for i in 0..archive.len() {
        let entry = archive.by_index(i)?;
        let entry_name = entry.name().with_context(|| format!("reading the name of entry {i}"))?.into_owned();
        if entry.is_symlink() {
            bail!("the release zip holds a link: {entry_name}");
        }
        let rel = safe_rel_path(&entry_name)?;
        parsed.push((i, rel, entry.is_dir()));
    }

    let first_top = parsed.iter().find_map(|(_, rel, _)| rel.components().next().map(|c| c.as_os_str().to_os_string()));
    let strip_root = first_top.as_ref().is_some_and(|top| {
        parsed.iter().any(|(_, rel, _)| rel.components().count() > 1)
            && parsed.iter().all(|(_, rel, _)| rel.components().next().is_none_or(|c| c.as_os_str() == top.as_os_str()))
    });

    std::fs::create_dir_all(dest)?;
    for (idx, rel, is_dir) in parsed {
        let rel = if strip_root { rel.components().skip(1).collect::<PathBuf>() } else { rel };
        if rel.as_os_str().is_empty() {
            continue;
        }
        let out_path = dest.join(&rel);
        if is_dir {
            std::fs::create_dir_all(&out_path)?;
        } else {
            if let Some(parent) = out_path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut entry = archive.by_index(idx)?;
            let mut out = std::fs::File::create(&out_path)?;
            std::io::copy(&mut entry, &mut out)?;
        }
    }
    Ok(())
}

fn has_app_or_cli_binary(dir: &Path) -> bool {
    let exe = std::env::consts::EXE_SUFFIX;
    dir.join(format!("limn-app{exe}")).is_file() || dir.join(format!("limn{exe}")).is_file()
}

fn validate_staged_payload(dir: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        if !dir.join("limn-app.exe").is_file() || !dir.join("limn.exe").is_file() {
            bail!("the release zip is missing limn-app.exe or limn.exe");
        }
    }
    #[cfg(not(windows))]
    {
        if !has_app_or_cli_binary(dir) {
            bail!("the release zip is missing the limn executable");
        }
    }
    if !dir.join("catalog").join(crate::models::CATALOG_FILE).is_file() {
        bail!("the release zip is missing catalog/{}", crate::models::CATALOG_FILE);
    }
    Ok(())
}

/// Download the update, check its SHA-256 and signature, and unpack it into
/// `<updates>/staged/<version>/` (`progress`: phase, bytes done, bytes in all).
pub fn stage(check: &UpdateCheck, progress: &dyn Fn(&str, u64, u64)) -> Result<PathBuf> {
    let status = install_status();
    if !status.can_self_update {
        bail!("{}", status.reason.unwrap_or_else(|| "This build cannot update itself.".into()));
    }
    if compare_versions(&check.latest_version, &status.version) == Ordering::Less && !is_sandbox() && check.lane == status.lane {
        bail!("refusing to go back from {} to {} on the {} lane", status.version, check.latest_version, check.lane);
    }
    let url = check.asset_url.as_deref().ok_or_else(|| anyhow!("the release has no portable zip for this system"))?;
    if !is_allowed_download_url(url) {
        bail!("refusing an update URL that is not HTTPS: {url}");
    }
    let expected_sha = check
        .asset_sha256
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit()))
        .ok_or_else(|| anyhow!("the release file has no valid SHA-256: refusing an unchecked update"))?;
    let expected_sig = check
        .asset_signature
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("the release file has no Minisign signature: refusing an unsigned update"))?;

    let ver_dir = plain_version_dir(&check.latest_version)?;
    let updates = updates_dir();
    let staged_root = updates.join("staged");
    let final_dir = staged_root.join(&ver_dir);
    if final_dir.join(RECORD_FILE).is_file() && validate_staged_payload(&final_dir).is_ok() {
        return Ok(final_dir);
    }

    let dl_dir = updates.join("downloads");
    std::fs::create_dir_all(&dl_dir)?;
    let file_name = check.asset_file.as_deref().unwrap_or("limn-update.zip");
    let part = dl_dir.join(format!("{file_name}.part"));
    let _ = std::fs::remove_file(&part);

    progress("downloading", 0, check.download_size);
    let mut resp = http_download().get(url).send().with_context(|| format!("downloading {url}"))?;
    if !resp.status().is_success() {
        bail!("{url}: HTTP {}", resp.status());
    }
    let total = resp.content_length().unwrap_or(check.download_size);
    let mut out = std::fs::File::create(&part)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let (mut done, mut last_emit) = (0u64, 0u64);
    loop {
        let n = resp.read(&mut buf)?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
        hasher.update(&buf[..n]);
        done += n as u64;
        if done.saturating_sub(last_emit) >= 512 * 1024 || (total > 0 && done >= total) {
            last_emit = done;
            progress("downloading", done, total);
        }
    }
    out.flush()?;
    drop(out);

    progress("verifying", done, total);
    let actual_sha: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if actual_sha != expected_sha {
        let _ = std::fs::remove_file(&part);
        bail!("SHA-256 mismatch for {file_name}: expected {expected_sha}, got {actual_sha}");
    }
    let archive_bytes = std::fs::read(&part).with_context(|| format!("reading the downloaded {}", part.display()))?;
    let signed = match verify_minisign(&archive_bytes, expected_sig, file_name) {
        Ok(facts) => facts,
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            return Err(e).with_context(|| format!("the signature check failed for {file_name}"));
        }
    };
    let expected_ver = check.latest_version.trim().trim_start_matches('v');
    let signed_ver = signed.version.trim().trim_start_matches('v');
    if !signed_ver.is_empty() && signed_ver != expected_ver {
        let _ = std::fs::remove_file(&part);
        bail!("{file_name} is signed for version {signed_ver}, not {expected_ver}");
    }

    progress("extracting", 0, 0);
    std::fs::create_dir_all(&staged_root)?;
    let unpack = staged_root.join(format!(".unpack-{ver_dir}"));
    let _ = std::fs::remove_dir_all(&unpack);
    extract_zip_safe(&part, &unpack)?;
    let _ = std::fs::remove_file(&part);
    if let Err(e) = validate_staged_payload(&unpack) {
        let _ = std::fs::remove_dir_all(&unpack);
        return Err(e);
    }

    let rec = InstallRecord {
        version: check.latest_version.clone(),
        lane: check.lane.clone(),
        commit: check.latest_commit.clone(),
        time: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0),
        origin: "updater".into(),
    };
    write_record(&unpack, &rec)?;
    let _ = std::fs::remove_dir_all(&final_dir);
    std::fs::rename(&unpack, &final_dir)?;

    // older staged versions go
    if let Ok(rd) = std::fs::read_dir(&staged_root) {
        for entry in rd.flatten() {
            if entry.path() != final_dir {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
    Ok(final_dir)
}

// ---- swap, rollback & the helper copy -------------------------------------------------------

fn is_preserved(name: &OsStr) -> bool {
    let s = name.to_string_lossy();
    PRESERVED_NAMES.iter().any(|p| p.eq_ignore_ascii_case(&s))
}

/// An entry of the install folder a swap or rollback may move: Limn's own (`PRODUCT_ENTRIES`) or
/// one the incoming version (`incoming`) also has, never a preserved one.
fn is_movable(name: &OsStr, incoming: &Path) -> bool {
    if is_preserved(name) {
        return false;
    }
    let s = name.to_string_lossy();
    PRODUCT_ENTRIES.iter().any(|p| p.eq_ignore_ascii_case(&s)) || incoming.join(name).exists()
}

fn copy_entry(src: &Path, dst: &Path) -> Result<()> {
    if src.is_dir() {
        std::fs::create_dir_all(dst)?;
        for entry in std::fs::read_dir(src)? {
            let entry = entry?;
            copy_entry(&entry.path(), &dst.join(entry.file_name()))?;
        }
    } else {
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(src, dst).with_context(|| format!("copying {} -> {}", src.display(), dst.display()))?;
    }
    Ok(())
}

fn remove_entry(path: &Path) -> Result<()> {
    if !path.exists() {
        return Ok(());
    }
    if path.is_dir() { std::fs::remove_dir_all(path)? } else { std::fs::remove_file(path)? }
    Ok(())
}

fn move_entry(src: &Path, dst: &Path) -> Result<()> {
    match std::fs::rename(src, dst) {
        Ok(()) => Ok(()),
        Err(_) => {
            copy_entry(src, dst)?;
            remove_entry(src)
        }
    }
}

/// Swap `staged` into `install`, keeping the replaced files in `install/.previous`. When anything
/// fails on the way, the previous version is put back.
pub fn swap_in(staged: &Path, install: &Path) -> Result<()> {
    if !has_app_or_cli_binary(staged) {
        bail!("the staged update in {} is incomplete (no executable)", staged.display());
    }
    std::fs::create_dir_all(install)?;
    let prev = install.join(PREVIOUS_DIR);
    let prev_old = install.join(".previous.old");

    if prev.exists() {
        let _ = std::fs::remove_dir_all(&prev_old);
        move_entry(&prev, &prev_old).context("setting the older .previous aside")?;
    }
    std::fs::create_dir_all(&prev)?;

    // the current version's files go into `.previous`
    let mut moved_to_prev = Vec::new();
    for entry in std::fs::read_dir(install)? {
        let entry = entry?;
        let name = entry.file_name();
        if !is_movable(&name, staged) {
            continue;
        }
        if let Err(e) = move_entry(&entry.path(), &prev.join(&name)) {
            for n in moved_to_prev {
                let _ = move_entry(&prev.join(&n), &install.join(&n));
            }
            let _ = std::fs::remove_dir_all(&prev);
            if prev_old.exists() {
                let _ = move_entry(&prev_old, &prev);
            }
            return Err(e).with_context(|| format!("moving {} to .previous", entry.path().display()));
        }
        moved_to_prev.push(name);
    }

    // the new version's files come in
    let mut copied = Vec::new();
    let copy_result: Result<()> = (|| {
        for entry in std::fs::read_dir(staged)? {
            let entry = entry?;
            let name = entry.file_name();
            if is_preserved(&name) {
                continue;
            }
            copy_entry(&entry.path(), &install.join(&name))?;
            copied.push(name);
        }
        Ok(())
    })();

    if let Err(e) = copy_result {
        for n in copied {
            let _ = remove_entry(&install.join(&n));
        }
        for n in moved_to_prev {
            let _ = move_entry(&prev.join(&n), &install.join(&n));
        }
        let _ = std::fs::remove_dir_all(&prev);
        if prev_old.exists() {
            let _ = move_entry(&prev_old, &prev);
        }
        return Err(e).context("copying the update into the install folder (the previous version was put back)");
    }

    if prev_old.exists() {
        let _ = std::fs::remove_dir_all(&prev_old);
    }
    Ok(())
}

/// Put `install/.previous` back in place of the current version.
pub fn roll_back(install: &Path) -> Result<Option<InstallRecord>> {
    let prev = install.join(PREVIOUS_DIR);
    if !prev.is_dir() || !has_app_or_cli_binary(&prev) {
        bail!("no previous version to go back to in {}", prev.display());
    }
    let failed = install.join(".rollback-failed");
    let _ = std::fs::remove_dir_all(&failed);
    std::fs::create_dir_all(&failed)?;

    let mut moved_cur = Vec::new();
    for entry in std::fs::read_dir(install)? {
        let entry = entry?;
        let name = entry.file_name();
        if !is_movable(&name, &prev) {
            continue;
        }
        if let Err(e) = move_entry(&entry.path(), &failed.join(&name)) {
            for n in moved_cur {
                let _ = move_entry(&failed.join(&n), &install.join(&n));
            }
            let _ = std::fs::remove_dir_all(&failed);
            return Err(e).context("setting the current version aside");
        }
        moved_cur.push(name);
    }

    let mut restored = Vec::new();
    let restore_res: Result<()> = (|| {
        for entry in std::fs::read_dir(&prev)? {
            let entry = entry?;
            let name = entry.file_name();
            if is_preserved(&name) {
                continue;
            }
            move_entry(&entry.path(), &install.join(&name))?;
            restored.push(name);
        }
        Ok(())
    })();

    if let Err(e) = restore_res {
        for n in restored {
            let _ = move_entry(&install.join(&n), &prev.join(&n));
        }
        for n in moved_cur {
            let _ = move_entry(&failed.join(&n), &install.join(&n));
        }
        let _ = std::fs::remove_dir_all(&failed);
        return Err(e).context("putting the previous version back");
    }

    let _ = std::fs::remove_dir_all(&failed);
    let _ = std::fs::remove_dir_all(&prev);
    Ok(read_record(install))
}

/// Copy `limn.exe` out of `install_dir` (to `<updates>/helper/limn-update-helper.exe`): the copy
/// runs `limn update apply` and holds no file inside the folder it replaces. Only the command line
/// can: the window ignores its arguments.
pub fn helper_copy(install_dir: &Path, updates: &Path) -> Result<PathBuf> {
    let exe = std::env::consts::EXE_SUFFIX;
    let helper_dir = updates.join("helper");
    std::fs::create_dir_all(&helper_dir)?;
    let cli = install_dir.join(format!("limn{exe}"));
    let src = if cli.is_file() {
        cli
    } else {
        std::env::current_exe()
            .ok()
            .filter(|p| p.file_stem().is_some_and(|s| s == "limn"))
            .ok_or_else(|| anyhow!("{} is missing: the command line runs the update", cli.display()))?
    };
    let dst = helper_dir.join(format!("limn-update-helper{exe}"));
    // an older helper still running keeps its file: use a copy of our own
    let target = if dst.exists() && std::fs::remove_file(&dst).is_err() {
        helper_dir.join(format!("limn-update-helper-{}{exe}", std::process::id()))
    } else {
        dst
    };
    std::fs::copy(&src, &target).with_context(|| format!("copying the helper {} -> {}", src.display(), target.display()))?;
    Ok(target)
}

// ---- the outcome and the restart session (each read once) -----------------------------------

pub fn write_outcome(updates: &Path, outcome: &UpdateOutcome) -> Result<()> {
    std::fs::create_dir_all(updates)?;
    let p = updates.join(OUTCOME_FILE);
    std::fs::write(&p, toml::to_string_pretty(outcome)?).with_context(|| format!("writing {}", p.display()))
}

pub fn take_outcome(updates: &Path) -> Option<UpdateOutcome> {
    let p = updates.join(OUTCOME_FILE);
    let text = std::fs::read_to_string(&p).ok()?;
    let _ = std::fs::remove_file(&p);
    toml::from_str(&text).ok()
}

pub fn save_restart_session(updates: &Path, session: &RestartSession) -> Result<()> {
    std::fs::create_dir_all(updates)?;
    let p = updates.join(SESSION_FILE);
    std::fs::write(&p, toml::to_string_pretty(session)?).with_context(|| format!("writing {}", p.display()))
}

pub fn take_restart_session(updates: &Path) -> Option<RestartSession> {
    let p = updates.join(SESSION_FILE);
    let text = std::fs::read_to_string(&p).ok()?;
    let _ = std::fs::remove_file(&p);
    toml::from_str(&text).ok()
}

// ---- processes and the Installed apps entry -------------------------------------------------

#[cfg(windows)]
mod os {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::process::CommandExt;
    use std::path::Path;
    use std::process::{Child, Command, Stdio};
    use std::time::Duration;

    use anyhow::{Context, Result, bail};
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_DWORD, REG_SZ, RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
        RegSetValueExW,
    };
    use windows_sys::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, WaitForSingleObject};

    const SYNCHRONIZE: u32 = 0x0010_0000;
    /// The key NSIS (`installMode: currentUser`) writes for Limn.
    const UNINSTALL_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Limn";
    /// CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS
    const DETACHED_FLAGS: u32 = 0x0800_0000 | 0x0000_0200 | 0x0000_0008;

    fn wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }

    fn ft_to_u64(ft: FILETIME) -> u64 {
        ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
    }

    pub fn process_started(pid: u32) -> Option<u64> {
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return None;
            }
            let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
            let (mut create, mut exit, mut kernel, mut user) = (zero, zero, zero, zero);
            let ok = GetProcessTimes(h, &mut create, &mut exit, &mut kernel, &mut user) != 0;
            CloseHandle(h);
            ok.then(|| ft_to_u64(create))
        }
    }

    pub fn wait_for_exit(pid: u32, expected_started: Option<u64>, timeout: Duration) -> Result<()> {
        unsafe {
            let h = OpenProcess(SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return Ok(());
            }
            if let Some(expected) = expected_started {
                let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
                let (mut create, mut exit, mut kernel, mut user) = (zero, zero, zero, zero);
                if GetProcessTimes(h, &mut create, &mut exit, &mut kernel, &mut user) != 0 && ft_to_u64(create) != expected {
                    // the PID belongs to another process now: ours has exited
                    CloseHandle(h);
                    return Ok(());
                }
            }
            let ms = timeout.as_millis().min(u32::MAX as u128) as u32;
            let wait = WaitForSingleObject(h, ms);
            CloseHandle(h);
            if wait == WAIT_TIMEOUT {
                bail!("timed out waiting for Limn (pid {pid}) to close");
            }
            Ok(())
        }
    }

    pub fn spawn_detached(exe: &Path, args: &[std::ffi::OsString]) -> Result<Child> {
        Command::new(exe)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(DETACHED_FLAGS)
            .spawn()
            .with_context(|| format!("starting {}", exe.display()))
    }

    unsafe fn set_reg_sz(hkey: HKEY, name: &str, value: &str) {
        let wname = wide(name);
        let wval = wide(value);
        unsafe {
            RegSetValueExW(hkey, wname.as_ptr(), 0, REG_SZ, wval.as_ptr() as *const u8, (wval.len() * 2) as u32);
        }
    }

    unsafe fn set_reg_dword(hkey: HKEY, name: &str, value: u32) {
        let wname = wide(name);
        let bytes = value.to_le_bytes();
        unsafe {
            RegSetValueExW(hkey, wname.as_ptr(), 0, REG_DWORD, bytes.as_ptr(), 4);
        }
    }

    unsafe fn read_reg_sz(hkey: HKEY, name: &str) -> Option<String> {
        let wname = wide(name);
        let mut ty: u32 = 0;
        let mut len: u32 = 0;
        if unsafe { RegQueryValueExW(hkey, wname.as_ptr(), std::ptr::null(), &mut ty, std::ptr::null_mut(), &mut len) } != 0
            || ty != REG_SZ
            || len < 2
        {
            return None;
        }
        let mut buf = vec![0u16; (len as usize).div_ceil(2)];
        if unsafe { RegQueryValueExW(hkey, wname.as_ptr(), std::ptr::null(), &mut ty, buf.as_mut_ptr() as *mut u8, &mut len) } != 0 {
            return None;
        }
        let nul = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..nul]))
    }

    /// The install folder's size in KiB, without `.previous`.
    fn dir_size_kb(dir: &Path) -> u32 {
        fn walk(p: &Path, skip_root_prev: bool) -> u64 {
            let Ok(rd) = std::fs::read_dir(p) else { return 0 };
            let mut sum = 0u64;
            for entry in rd.flatten() {
                if skip_root_prev && entry.file_name().to_string_lossy().eq_ignore_ascii_case(super::PREVIOUS_DIR) {
                    continue;
                }
                let path = entry.path();
                if path.is_dir() {
                    sum = sum.saturating_add(walk(&path, false));
                } else if let Ok(m) = entry.metadata() {
                    sum = sum.saturating_add(m.len());
                }
            }
            sum
        }
        (walk(dir, true) / 1024).min(u32::MAX as u64) as u32
    }

    fn normalize_win_path(p: &str) -> String {
        p.trim().trim_matches('"').trim_end_matches(['\\', '/']).to_ascii_lowercase()
    }

    /// Set `DisplayVersion` and `EstimatedSize` of Limn's Installed apps entry, only when its
    /// `InstallLocation` is `install_dir` (a portable folder or a sandbox never changes it).
    pub fn update_uninstall_version(install_dir: &Path, version: &str) {
        if cfg!(test) {
            return;
        }
        let subkey = wide(UNINSTALL_SUBKEY);
        let mut hkey: HKEY = std::ptr::null_mut();
        unsafe {
            if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_QUERY_VALUE | KEY_SET_VALUE, &mut hkey) == 0 {
                let matches_location = read_reg_sz(hkey, "InstallLocation")
                    .is_some_and(|loc| normalize_win_path(&loc) == normalize_win_path(&install_dir.display().to_string()));
                if matches_location {
                    set_reg_sz(hkey, "DisplayVersion", version);
                    let kb = dir_size_kb(install_dir);
                    if kb > 0 {
                        set_reg_dword(hkey, "EstimatedSize", kb);
                    }
                }
                RegCloseKey(hkey);
            }
        }
    }
}

#[cfg(not(windows))]
mod os {
    use std::path::Path;
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    use anyhow::{Context, Result, bail};

    pub fn process_started(_pid: u32) -> Option<u64> {
        None
    }

    pub fn wait_for_exit(pid: u32, _expected_started: Option<u64>, timeout: Duration) -> Result<()> {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if !Path::new("/proc").join(pid.to_string()).exists() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        bail!("timed out waiting for Limn (pid {pid}) to close")
    }

    pub fn spawn_detached(exe: &Path, args: &[std::ffi::OsString]) -> Result<Child> {
        Command::new(exe)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("starting {}", exe.display()))
    }

    pub fn update_uninstall_version(_install_dir: &Path, _version: &str) {}
}

pub fn process_started(pid: u32) -> Option<u64> {
    os::process_started(pid)
}

pub fn wait_for_exit(pid: u32, expected_started: Option<u64>, timeout: Duration) -> Result<()> {
    os::wait_for_exit(pid, expected_started, timeout)
}

pub fn spawn_detached(exe: &Path, args: &[OsString]) -> Result<Child> {
    os::spawn_detached(exe, args)
}

/// Keep the Installed apps entry's version and size current for the running per-user install
/// (nothing in tests, sandboxes, development builds, portable folders, or off Windows).
pub fn sync_installed_version() {
    if cfg!(test) || is_sandbox() || is_dev_build() || crate::paths::portable_dir().is_some() {
        return;
    }
    os::update_uninstall_version(&active_install_dir(), build_info::VERSION);
}

// ---- apply (run by the helper copy) ---------------------------------------------------------

fn app_binary_in(install_dir: &Path) -> PathBuf {
    let exe = std::env::consts::EXE_SUFFIX;
    let candidates = [format!("limn-app{exe}"), format!("limn{exe}")];
    candidates.iter().map(|n| install_dir.join(n)).find(|p| p.is_file()).unwrap_or_else(|| install_dir.join(&candidates[0]))
}

/// The helper's work: a swap or a rollback, then the window again; a new version that exits with
/// an error within `watch_seconds` is rolled back.
pub fn apply(plan: &ApplyPlan) -> Result<()> {
    if let Some(pid) = plan.wait_pid {
        wait_for_exit(pid, plan.wait_started, EXIT_WAIT)?;
        std::thread::sleep(Duration::from_millis(250));
    }

    let mut last_err = None;
    let mut restored_version: Option<String> = None;
    for attempt in 0..5 {
        let res = match plan.action {
            ApplyAction::Swap => {
                let staged = plan.staged_dir.as_deref().ok_or_else(|| anyhow!("missing --staged folder"))?;
                swap_in(staged, &plan.install_dir).map(|()| None)
            }
            ApplyAction::Rollback => roll_back(&plan.install_dir).map(|rec| rec.map(|r| r.version)),
        };
        match res {
            Ok(v) => {
                restored_version = v;
                last_err = None;
                break;
            }
            Err(e) => {
                last_err = Some(e);
                if attempt < 4 {
                    std::thread::sleep(Duration::from_millis(400));
                }
            }
        }
    }

    if let Some(e) = last_err {
        let _ = write_outcome(
            &plan.updates_dir,
            &UpdateOutcome {
                ok: false,
                action: "failed".into(),
                version: plan.version.clone(),
                previous_version: plan.previous_version.clone(),
                message: format!("The update failed: {e:#}"),
            },
        );
        return Err(e);
    }

    let final_version = match plan.action {
        ApplyAction::Swap => plan.version.clone(),
        ApplyAction::Rollback => restored_version.or_else(|| plan.previous_version.clone()).unwrap_or_else(|| plan.version.clone()),
    };
    if !cfg!(test) && !is_sandbox() {
        os::update_uninstall_version(&plan.install_dir, &final_version);
    }

    // the outcome first: the window that opens next reads it
    let (action, message) = match plan.action {
        ApplyAction::Swap => ("updated", format!("Updated to Limn {final_version}.")),
        ApplyAction::Rollback => ("rolled_back", format!("Went back to Limn {final_version}.")),
    };
    let _ = write_outcome(
        &plan.updates_dir,
        &UpdateOutcome {
            ok: true,
            action: action.into(),
            version: final_version.clone(),
            previous_version: plan.previous_version.clone(),
            message,
        },
    );

    if plan.action == ApplyAction::Swap
        && let Some(staged) = &plan.staged_dir
    {
        let _ = std::fs::remove_dir_all(staged);
    }
    if !plan.relaunch {
        return Ok(());
    }

    let mut child = spawn_detached(&app_binary_in(&plan.install_dir), &[])?;
    if plan.action == ApplyAction::Swap && plan.watch_seconds > 0 {
        let deadline = Instant::now() + Duration::from_secs(plan.watch_seconds);
        while Instant::now() < deadline {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => return Ok(()),
                Ok(Some(status)) => {
                    // the new version failed while starting: back to `.previous`
                    let prev_ver = match roll_back(&plan.install_dir) {
                        Ok(Some(r)) => r.version,
                        Ok(None) => plan.previous_version.clone().unwrap_or_else(|| "the previous version".into()),
                        Err(rb_err) => {
                            let _ = write_outcome(
                                &plan.updates_dir,
                                &UpdateOutcome {
                                    ok: false,
                                    action: "failed".into(),
                                    version: plan.version.clone(),
                                    previous_version: plan.previous_version.clone(),
                                    message: format!(
                                        "Limn {} closed with an error ({status}) while starting, and going back failed: {rb_err:#}",
                                        plan.version
                                    ),
                                },
                            );
                            return Err(rb_err);
                        }
                    };
                    if !cfg!(test) && !is_sandbox() {
                        os::update_uninstall_version(&plan.install_dir, &prev_ver);
                    }
                    let _ = write_outcome(
                        &plan.updates_dir,
                        &UpdateOutcome {
                            ok: false,
                            action: "rollback_after_crash".into(),
                            version: prev_ver.clone(),
                            previous_version: Some(plan.version.clone()),
                            message: format!("Limn {} closed with an error ({status}) while starting, so Limn {prev_ver} is back.", plan.version),
                        },
                    );
                    let _ = spawn_detached(&app_binary_in(&plan.install_dir), &[]);
                    return Ok(());
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(250)),
                Err(_) => break,
            }
        }
    }
    Ok(())
}

/// The helper's arguments (`limn update apply ...`), the same from the window and the command line.
pub fn helper_args(plan: &ApplyPlan) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec![
        "update".into(),
        "apply".into(),
        "--action".into(),
        match plan.action {
            ApplyAction::Swap => "swap".into(),
            ApplyAction::Rollback => "rollback".into(),
        },
        "--install".into(),
        plan.install_dir.as_os_str().to_os_string(),
        "--updates".into(),
        plan.updates_dir.as_os_str().to_os_string(),
        "--version".into(),
        plan.version.clone().into(),
        "--watch-seconds".into(),
        plan.watch_seconds.to_string().into(),
    ];
    if let Some(s) = &plan.staged_dir {
        args.push("--staged".into());
        args.push(s.as_os_str().to_os_string());
    }
    if let Some(pid) = plan.wait_pid {
        args.push("--wait-pid".into());
        args.push(pid.to_string().into());
    }
    if let Some(started) = plan.wait_started {
        args.push("--wait-started".into());
        args.push(started.to_string().into());
    }
    if let Some(prev) = &plan.previous_version {
        args.push("--previous-version".into());
        args.push(prev.clone().into());
    }
    if plan.relaunch {
        args.push("--relaunch".into());
    }
    args
}

// ---- tests ----------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "limn-updater-test-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    fn write_minimal_install(dir: &Path, version: &str) {
        std::fs::create_dir_all(dir.join("catalog")).unwrap();
        let exe = std::env::consts::EXE_SUFFIX;
        std::fs::write(dir.join(format!("limn-app{exe}")), format!("app-{version}")).unwrap();
        std::fs::write(dir.join(format!("limn{exe}")), format!("cli-{version}")).unwrap();
        std::fs::write(dir.join("catalog").join(crate::models::CATALOG_FILE), "id = \"unlimited-svg-gguf\"\n").unwrap();
        write_record(
            dir,
            &InstallRecord { version: version.into(), lane: "dev".into(), commit: "1234567".into(), time: 1_700_000_000, origin: "test".into() },
        )
        .unwrap();
    }

    #[test]
    fn semver_ordering_and_prereleases() {
        assert_eq!(compare_versions("1.0.0-alpha.3", "1.0.0-beta.2"), Ordering::Less);
        assert_eq!(compare_versions("1.0.0-beta.2", "1.0.0-beta.3"), Ordering::Less);
        assert_eq!(compare_versions("1.0.0-beta.2", "1.0.0-beta.10"), Ordering::Less);
        assert_eq!(compare_versions("1.0.0-beta.3", "1.0.0"), Ordering::Less);
        assert_eq!(compare_versions("v1.0.0", "1.0.0"), Ordering::Equal);
        assert_eq!(compare_versions("1.0.0", "1.0.1-dev.1"), Ordering::Less);
        assert_eq!(compare_versions("1.0.1-dev.1", "1.0.1-dev.2"), Ordering::Less);
        assert_eq!(compare_versions("1.0.1-dev.2", "1.0.1"), Ordering::Less);
        assert_eq!(compare_versions("1.0.1.dev.1", "1.0.1.dev.2"), Ordering::Less);
        assert_eq!(compare_versions("1.0.1.dev.2", "1.0.1"), Ordering::Less);
        assert_eq!(compare_versions("1.0.1", "1.0.0"), Ordering::Greater);
        assert_eq!(compare_versions("1.0.1", "1.1.0-dev.1"), Ordering::Less);
        assert_eq!(compare_versions("1.1.0-dev.1", "1.1.0"), Ordering::Less);
        assert_eq!(compare_versions("2.0.0-alpha.1", "1.9.9"), Ordering::Greater);
        assert_eq!(compare_versions("0.1.0-dev.1", "0.1.0-dev.2"), Ordering::Less);
        assert_eq!(compare_versions("0.1.0-dev.9", "0.1.0"), Ordering::Less);
    }

    #[test]
    fn manifest_parse_and_asset_lookup() {
        let json = r#"{
            "version": "0.1.0-dev.2",
            "tag": "v0.1.0-dev.2",
            "lane": "dev",
            "commit": "abcdef1234567890",
            "published": "2026-12-01",
            "notes": "Preview",
            "url": "https://github.com/NairoDorian/Limn_Image_to_SVG/releases/tag/v0.1.0-dev.2",
            "assets": [
                {"target": "windows-x64-portable", "file": "Limn_0.1.0-dev.2_win-x64.zip", "url": "https://example.com/win.zip", "size": 25000000, "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},
                {"target": "linux-x64-appimage", "file": "Limn_0.1.0-dev.2_amd64.AppImage", "url": "https://example.com/linux.AppImage", "size": 30000000, "sha256": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"},
                {"target": "macos-arm64-dmg", "file": "Limn_0.1.0-dev.2_aarch64.dmg", "url": "https://example.com/mac.dmg", "size": 28000000, "sha256": "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"}
            ]
        }"#;
        let m = parse_manifest(json).unwrap();
        assert_eq!(m.version, "0.1.0-dev.2");
        assert_eq!(m.lane, "dev");
        let picked = pick_asset(&m).expect("an asset for this platform");
        #[cfg(windows)]
        assert_eq!(picked.target, "windows-x64-portable");
        #[cfg(target_os = "macos")]
        assert_eq!(picked.target, "macos-arm64-dmg");
        #[cfg(all(unix, not(target_os = "macos")))]
        assert_eq!(picked.target, "linux-x64-appimage");
    }

    #[test]
    fn manifest_with_lane_and_channel_parses() {
        // Sift's workflow writes both keys; a serde alias refused that as a duplicate field
        let both = r#"{"version": "0.1.0", "tag": "v0.1.0", "lane": "release", "channel": "release", "assets": []}"#;
        assert_eq!(parse_manifest(both).unwrap().lane, "release");
        let old = "\u{feff}{\"version\": \"0.1.0-dev.3\", \"tag\": \"v0.1.0-dev.3\", \"channel\": \"dev\"}";
        assert_eq!(parse_manifest(old).unwrap().lane, "dev");
    }

    #[test]
    fn release_feed_tags_are_found() {
        let xml = r#"<link href="https://github.com/NairoDorian/Limn_Image_to_SVG/releases/tag/v0.1.0-dev.1"/>
            <id>tag:github.com,2008:Repository/1/v0.1.0</id>
            <link rel="alternate" href="https://github.com/NairoDorian/Limn_Image_to_SVG/releases/tag/v0.1.0"/>
            <link href="https://github.com/NairoDorian/Limn_Image_to_SVG/releases/tag/v0.1.0-dev.1"/>"#;
        assert_eq!(tags_in_feed(xml), vec!["v0.1.0".to_string(), "v0.1.0-dev.1".to_string()]);
    }

    #[test]
    fn zip_slip_entries_are_rejected() {
        assert!(safe_rel_path("../evil.exe").is_err());
        assert!(safe_rel_path("sub/../../evil.exe").is_err());
        assert!(safe_rel_path("/etc/passwd").is_err());
        assert!(safe_rel_path(r"C:\Windows\evil.dll").is_err());
        assert_eq!(safe_rel_path("catalog/unlimited-svg-gguf.toml").unwrap(), PathBuf::from("catalog/unlimited-svg-gguf.toml"));
    }

    #[test]
    fn swap_in_preserves_uninstall_portable_data_and_user_folders_and_rolls_back() {
        let root = temp_dir("swap");
        let install = root.join("install");
        let staged = root.join("staged");
        write_minimal_install(&install, "0.1.0-dev.1");
        write_minimal_install(&staged, "0.1.0-dev.2");
        std::fs::write(install.join("uninstall.exe"), b"nsis-uninstaller").unwrap();
        std::fs::write(install.join("portable"), b"").unwrap();
        std::fs::create_dir_all(install.join("Data")).unwrap();
        std::fs::write(install.join("Data/settings.toml"), "keep = true\n").unwrap();
        // a models folder the user chose beside the executable
        std::fs::create_dir_all(install.join("models")).unwrap();
        std::fs::write(install.join("models/decoder.gguf"), b"weights").unwrap();

        swap_in(&staged, &install).expect("the swap succeeds");
        assert_eq!(read_record(&install).unwrap().version, "0.1.0-dev.2");
        assert_eq!(read_record(&install.join(PREVIOUS_DIR)).unwrap().version, "0.1.0-dev.1");
        assert_eq!(std::fs::read(install.join("uninstall.exe")).unwrap(), b"nsis-uninstaller");
        assert!(install.join("portable").is_file());
        assert_eq!(std::fs::read_to_string(install.join("Data/settings.toml")).unwrap(), "keep = true\n");
        assert_eq!(std::fs::read(install.join("models/decoder.gguf")).unwrap(), b"weights");
        assert!(!install.join(PREVIOUS_DIR).join("models").exists());

        let restored = roll_back(&install).expect("the rollback succeeds");
        assert_eq!(restored.unwrap().version, "0.1.0-dev.1");
        assert_eq!(read_record(&install).unwrap().version, "0.1.0-dev.1");
        assert!(!install.join(PREVIOUS_DIR).exists());
        assert_eq!(std::fs::read(install.join("uninstall.exe")).unwrap(), b"nsis-uninstaller");
        assert_eq!(std::fs::read_to_string(install.join("Data/settings.toml")).unwrap(), "keep = true\n");
        assert_eq!(std::fs::read(install.join("models/decoder.gguf")).unwrap(), b"weights");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn outcome_and_restart_session_are_read_once() {
        let dir = temp_dir("io");
        let out = UpdateOutcome {
            ok: true,
            action: "updated".into(),
            version: "0.1.0-dev.2".into(),
            previous_version: Some("0.1.0-dev.1".into()),
            message: "Updated cleanly".into(),
        };
        write_outcome(&dir, &out).unwrap();
        assert_eq!(take_outcome(&dir).as_ref(), Some(&out));
        assert!(take_outcome(&dir).is_none(), "the outcome is read once");

        let sess = RestartSession { page: "trace".into(), input: r"C:\Pictures\logo.png".into() };
        save_restart_session(&dir, &sess).unwrap();
        assert_eq!(take_restart_session(&dir).as_ref(), Some(&sess));
        assert!(take_restart_session(&dir).is_none(), "the session is read once");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn process_started_and_wait_handles_missing_and_mismatched_pid() {
        let me = std::process::id();
        let started = process_started(me);
        #[cfg(windows)]
        {
            let ts = started.expect("the start time of this process");
            // another start time = a reused PID: returns at once
            wait_for_exit(me, Some(ts.wrapping_add(1)), Duration::from_secs(1)).expect("a reused PID returns at once");
        }
        #[cfg(not(windows))]
        let _ = started;
        wait_for_exit(999_999_991, None, Duration::from_millis(200)).expect("a missing PID returns at once");
    }

    #[cfg(windows)]
    #[test]
    fn apply_rolls_back_automatically_when_new_binary_crashes_during_watch() {
        // `where.exe` with no arguments exits with an error (the new version that fails to start);
        // `hostname.exe` exits cleanly at once (the previous version).
        let sys32 = PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())).join("System32");
        let good_exe = sys32.join("hostname.exe");
        let bad_exe = sys32.join("where.exe");
        if !good_exe.is_file() || !bad_exe.is_file() {
            return;
        }
        let root = temp_dir("crash-rollback");
        let install = root.join("install");
        let staged = root.join("staged");
        let updates = root.join("updates");
        write_minimal_install(&install, "0.1.0-dev.1");
        write_minimal_install(&staged, "0.1.0-dev.2");
        std::fs::copy(&good_exe, install.join("limn-app.exe")).unwrap();
        std::fs::copy(&bad_exe, staged.join("limn-app.exe")).unwrap();

        let plan = ApplyPlan {
            action: ApplyAction::Swap,
            install_dir: install.clone(),
            updates_dir: updates.clone(),
            staged_dir: Some(staged),
            wait_pid: None,
            wait_started: None,
            version: "0.1.0-dev.2".into(),
            previous_version: Some("0.1.0-dev.1".into()),
            relaunch: true,
            watch_seconds: 5,
        };
        apply(&plan).expect("apply rolls back");
        assert_eq!(read_record(&install).unwrap().version, "0.1.0-dev.1", "back on dev.1");
        let outcome = take_outcome(&updates).expect("an outcome is written");
        assert!(!outcome.ok);
        assert_eq!(outcome.action, "rollback_after_crash");
        assert_eq!(outcome.version, "0.1.0-dev.1");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn helper_args_round_trip_the_plan() {
        let plan = ApplyPlan {
            action: ApplyAction::Rollback,
            install_dir: PathBuf::from("inst"),
            updates_dir: PathBuf::from("upd"),
            staged_dir: None,
            wait_pid: Some(42),
            wait_started: Some(7),
            version: "0.1.0-dev.1".into(),
            previous_version: Some("0.1.0-dev.2".into()),
            relaunch: true,
            watch_seconds: 0,
        };
        let args: Vec<String> = helper_args(&plan).iter().map(|a| a.to_string_lossy().to_string()).collect();
        assert_eq!(&args[..4], ["update", "apply", "--action", "rollback"]);
        for pair in [["--wait-pid", "42"], ["--wait-started", "7"], ["--previous-version", "0.1.0-dev.2"]] {
            assert!(args.windows(2).any(|w| w == pair), "{pair:?} in {args:?}");
        }
        assert!(args.iter().any(|a| a == "--relaunch"));
        assert!(!args.iter().any(|a| a == "--staged"));
    }

    fn sign_ephemeral(pair: &minisign::KeyPair, bytes: &[u8], trusted: &str) -> (String, String) {
        let sig_box = minisign::sign(None, &pair.sk, std::io::Cursor::new(bytes), Some(trusted), Some("Limn test")).unwrap();
        (sig_box.into_string(), pair.pk.to_box().unwrap().to_string())
    }

    #[test]
    fn embedded_release_public_key_parses_and_has_key_id() {
        minisign_verify::PublicKey::decode(RELEASE_PUBLIC_KEY.trim()).expect("the embedded key parses");
        assert_eq!(release_key_id(), "910DDA61A859C536");
    }

    #[test]
    fn minisign_valid_signature_and_trusted_facts_pass() {
        let pair = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
        let payload = b"limn-release-archive-bytes-v0.1.0";
        let trusted = "file:Limn_0.1.0_win-x64.zip version:0.1.0 lane:release commit:abc1234 time:1700000000";
        let (sig, pk) = sign_ephemeral(&pair, payload, trusted);

        let facts = verify_minisign_with(payload, &sig, &pk, "Limn_0.1.0_win-x64.zip").expect("the signature verifies");
        assert_eq!(facts.file, "Limn_0.1.0_win-x64.zip");
        assert_eq!(facts.version, "0.1.0");
        assert_eq!(facts.lane, "release");
        assert_eq!(facts.commit, "abc1234");
        assert_eq!(facts.time, 1_700_000_000);
    }

    #[test]
    fn minisign_tampered_bytes_are_rejected() {
        let pair = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
        let mut payload = b"limn-release-archive-bytes-v0.1.0".to_vec();
        let trusted = "file:Limn_0.1.0_win-x64.zip version:0.1.0 lane:release commit:abc1234 time:1700000000";
        let (sig, pk) = sign_ephemeral(&pair, &payload, trusted);
        payload[0] ^= 0xFF;
        assert!(verify_minisign_with(&payload, &sig, &pk, "Limn_0.1.0_win-x64.zip").is_err());
    }

    #[test]
    fn minisign_wrong_filename_replay_is_rejected() {
        let pair = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
        let payload = b"limn-release-archive-bytes-v0.1.0";
        let trusted = "file:other.zip version:0.1.0 lane:release commit:abc1234 time:1700000000";
        let (sig, pk) = sign_ephemeral(&pair, payload, trusted);
        let err = verify_minisign_with(payload, &sig, &pk, "Limn_0.1.0_win-x64.zip").unwrap_err();
        assert!(err.to_string().contains("is for file"), "unexpected error: {err}");
    }

    #[test]
    fn minisign_wrong_public_key_is_rejected() {
        let pair_a = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
        let pair_b = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
        let payload = b"limn-release-archive-bytes-v0.1.0";
        let trusted = "file:Limn_0.1.0_win-x64.zip version:0.1.0 lane:release commit:abc1234 time:1700000000";
        let (sig, _) = sign_ephemeral(&pair_a, payload, trusted);
        let pk_b = pair_b.pk.to_box().unwrap().to_string();
        assert!(verify_minisign_with(payload, &sig, &pk_b, "Limn_0.1.0_win-x64.zip").is_err());
    }
}
