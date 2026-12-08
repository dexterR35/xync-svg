//! Limn's window (docs/APP_PLAN.md, Phase 2): Tauri 3 + SolidJS 2, Sift's way.
//!
//! - Commands never block the webview: a trace runs on its own thread and reports through typed
//!   events (`ipc.rs`; `TraceEvent` carries limn-core's events).
//! - The engine (llama-server) is started by the first trace and kept warm between images and
//!   traces with the same settings; it stops after `engine.idle_minutes` without work, on
//!   "Stop engine", and with the app (Job Object).
//! - Settings: the one `settings.toml` shared with the `limn` command line.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ipc;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use ipc::*;
use limn_core::config::Config;
use limn_core::events::Event;
use limn_core::{engine, models, paths, plan, server, trace, updater};
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::DialogExt;
use tauri_specta::Event as _;

const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "bmp", "gif", "tif", "tiff"];

static BUSY: AtomicBool = AtomicBool::new(false);
static CANCEL: LazyLock<Mutex<Option<Arc<AtomicBool>>>> = LazyLock::new(|| Mutex::new(None));

/// The warm engine: the server, the arguments it was started with, when it was last used.
struct Warm {
    device: limn_core::hardware::Device,
    server: Arc<server::Server>,
    /// the settings it was planned for; the same settings reuse it (and its plan)
    key: String,
    plan: plan::Plan,
    last_used: Instant,
}
static ENGINE: LazyLock<Mutex<Option<Warm>>> = LazyLock::new(|| Mutex::new(None));

fn err(e: anyhow::Error) -> String {
    format!("{e:#}")
}

struct BusyGuard;
impl Drop for BusyGuard {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::SeqCst);
        *CANCEL.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }
}

fn images_in(input: &Path) -> Vec<PathBuf> {
    if input.is_file() {
        return vec![input.to_path_buf()];
    }
    let mut v: Vec<PathBuf> = std::fs::read_dir(input)
        .map(|rd| {
            rd.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().and_then(|e| e.to_str()).is_some_and(|e| IMAGE_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str())))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

fn stop_engine(app: &AppHandle) {
    let warm = ENGINE.lock().unwrap_or_else(|p| p.into_inner()).take();
    if let Some(w) = warm {
        w.server.stop();
        let _ = EngineState { state: "stopped".into() }.emit(app);
    }
}

/// The settings a warm engine was planned for (decoder size, KV cache, token cap, flash attention).
fn plan_key(cfg: &Config) -> String {
    format!("{}|{}|{}|{}", cfg.trace.quant, cfg.engine.kv, cfg.trace.max_new_tokens, cfg.engine.flash_attn)
}

/// The warm engine's plan when it runs with these settings.
fn warm_plan(key: &str) -> Option<plan::Plan> {
    let g = ENGINE.lock().unwrap_or_else(|p| p.into_inner());
    g.as_ref().filter(|w| w.key == key && w.server.is_running()).map(|w| w.plan.clone())
}

/// The engine for these settings: the warm one when it matches, else a fresh one planned for the
/// GPU's free memory. The plan is never measured while our own engine holds the GPU: that memory
/// would look taken (it made later traces stop at a few hundred tokens), so the warm engine's
/// plan is reused, or the engine is stopped first and the memory measured once it is released.
fn engine_for(app: &AppHandle, cfg: &Config, cancel: &AtomicBool) -> anyhow::Result<(Arc<server::Server>, plan::Plan)> {
    let key = plan_key(cfg);
    {
        let mut g = ENGINE.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(w) = g.as_mut()
            && w.key == key
            && w.server.is_running()
        {
            w.last_used = Instant::now();
            return Ok((w.server.clone(), w.plan.clone()));
        }
    }
    let was_running = ENGINE.lock().unwrap_or_else(|p| p.into_inner()).is_some();
    stop_engine(app);
    if was_running {
        std::thread::sleep(Duration::from_millis(800)); // let the driver release the old engine's memory
    }
    let device = limn_core::hardware::Device::for_trace();
    let build = device.build()?;
    let models_dir = paths::models_dir()?;
    let p = device.trace_plan(&cfg.trace.quant, &cfg.engine.kv, &models::available_quants(&models_dir), cfg.trace.max_new_tokens)?;
    let (decoder, projector) = models::files_for(&models_dir, &p.quant)?;
    let args = limn_core::server_args(&decoder, &projector, &p, &cfg.engine.flash_attn, device.cpu());
    let srv = Arc::new(server::Server::new(&build, args, &paths::log_dir(), device.uuid.clone()));
    let _ = EngineState { state: "starting".into() }.emit(app);
    srv.ensure_ready(cancel)?;
    let _ = EngineState { state: "ready".into() }.emit(app);
    *ENGINE.lock().unwrap_or_else(|p| p.into_inner()) = Some(Warm { device, server: srv.clone(), key, plan: p.clone(), last_used: Instant::now() });
    Ok((srv, p))
}

/// Stop the engine after `engine.idle_minutes` without a trace (frees VRAM and RAM).
fn start_idle_watch(app: AppHandle) {
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(20));
        let idle = Config::load().map(|c| c.engine.idle_minutes).unwrap_or(10).max(1) as u64;
        let expired = ENGINE
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .is_some_and(|w| w.last_used.elapsed() > Duration::from_secs(idle * 60));
        if expired && !BUSY.load(Ordering::SeqCst) {
            stop_engine(&app);
        }
    });
}

// ---- trace ---------------------------------------------------------------------------------

#[tauri::command]
#[specta::specta]
fn trace_start(app: AppHandle, req: TraceRequest) -> Result<(), String> {
    if BUSY.swap(true, Ordering::SeqCst) {
        return Err("A trace is already running.".into());
    }
    let cancel = Arc::new(AtomicBool::new(false));
    *CANCEL.lock().unwrap_or_else(|p| p.into_inner()) = Some(cancel.clone());
    std::thread::spawn(move || {
        let _busy = BusyGuard;
        let emit = |e: Event| {
            let _ = TraceEvent(e).emit(&app);
        };
        let t0 = Instant::now();
        let result = (|| -> anyhow::Result<(usize, usize)> {
            let cfg = Config::load()?;
            let images = images_in(Path::new(&req.input));
            if images.is_empty() {
                anyhow::bail!("no images in {}", req.input);
            }
            let (srv, p) = engine_for(&app, &cfg, &cancel)?;
            emit(Event::JobStart {
                files: images.len(),
                quant: p.quant.clone(),
                kv: p.kv.clone(),
                ctx: p.ctx,
                engine: srv.build_dir.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
                note: p.note.clone(),
            });
            let opts = trace::Options {
                preset: req.preset.clone(),
                seed: req.seed,
                max_new_tokens: p.max_new_tokens,
                loop_guard: cfg.trace.loop_guard,
                keep_canvas: cfg.trace.keep_canvas,
                keep_raw: cfg.trace.keep_raw,
                out_dir: req.out_dir.as_deref().filter(|s| !s.trim().is_empty()).map(PathBuf::from),
            };
            let (mut ok, mut failed) = (0, 0);
            for (i, img) in images.iter().enumerate() {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                emit(Event::FileStart { file: img.display().to_string(), index: i, total: images.len() });
                let mut sink = |e: Event| emit(e);
                match trace::trace_image(&srv, img, &opts, &cancel, &mut sink) {
                    Ok(o) => {
                        if o.svg_path.is_some() { ok += 1 } else { failed += 1 }
                        emit(Event::FileDone { outcome: o });
                    }
                    Err(e) => {
                        failed += 1;
                        emit(Event::FileError { file: img.display().to_string(), error: format!("{e:#}") });
                    }
                }
                if let Some(w) = ENGINE.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
                    w.last_used = Instant::now();
                }
            }
            emit(Event::JobDone { files: images.len(), ok, failed, seconds: t0.elapsed().as_secs_f64() });
            Ok((ok, failed))
        })();
        let cancelled = cancel.load(Ordering::Relaxed);
        let done = match result {
            Ok((_, failed)) => TraceDone { ok: failed == 0 && !cancelled, cancelled, error: None },
            Err(e) => TraceDone { ok: false, cancelled, error: Some(format!("{e:#}")) },
        };
        let _ = done.emit(&app);
    });
    Ok(())
}

/// Cancel: the current image stops at its next token (its partial text is kept), no other starts.
#[tauri::command]
#[specta::specta]
fn trace_cancel() -> bool {
    match CANCEL.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
        Some(c) => {
            c.store(true, Ordering::Relaxed);
            true
        }
        None => false,
    }
}

#[tauri::command]
#[specta::specta]
fn engine_stop(app: AppHandle) -> bool {
    if BUSY.load(Ordering::SeqCst) {
        return false;
    }
    stop_engine(&app);
    true
}

// ---- inputs and files ------------------------------------------------------------------------

#[tauri::command]
#[specta::specta]
async fn pick_image(app: AppHandle) -> Option<String> {
    app.dialog()
        .file()
        .set_title("Choose an image")
        .add_filter("Images", IMAGE_EXTENSIONS)
        .blocking_pick_file()
        .and_then(|p| p.into_path().ok())
        .map(|p| p.display().to_string())
}

#[tauri::command]
#[specta::specta]
async fn pick_folder(app: AppHandle, title: String) -> Option<String> {
    app.dialog().file().set_title(title).blocking_pick_folder().and_then(|p| p.into_path().ok()).map(|p| p.display().to_string())
}

/// The image (or the first image of a folder) as the Trace page shows it.
#[tauri::command]
#[specta::specta]
async fn image_info(path: String) -> Result<ImageInfo, String> {
    let p = PathBuf::from(&path);
    let images = images_in(&p);
    let first = images.first().ok_or_else(|| format!("no images in {path}"))?;
    let prepared = limn_core::prepare::prepare(first).map_err(err)?;
    let img = image::open(first).map_err(|e| e.to_string())?;
    let small = img.thumbnail(1024, 1024).to_rgba8();
    let mut png = Vec::new();
    small.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).map_err(|e| e.to_string())?;
    use base64::Engine;
    Ok(ImageInfo {
        path: first.display().to_string(),
        width: prepared.source_size.0,
        height: prepared.source_size.1,
        placed: [prepared.placed.0, prepared.placed.1, prepared.placed.2, prepared.placed.3],
        preview: format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(&png)),
        is_folder: p.is_dir(),
        images: images.len() as u32,
    })
}

/// A written SVG as a data URL for an `<img>` (scripts never run in an image: D10).
#[tauri::command]
#[specta::specta]
async fn svg_data_url(path: String) -> Result<String, String> {
    use base64::Engine;
    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
    Ok(format!("data:image/svg+xml;base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)))
}

#[tauri::command]
#[specta::specta]
async fn read_text(path: String) -> Result<String, String> {
    std::fs::read_to_string(&path).map_err(|e| e.to_string())
}

fn shell_open(target: &str, reveal: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        let mut cmd = std::process::Command::new("explorer.exe");
        if reveal {
            cmd.arg(format!("/select,{target}"));
        } else {
            cmd.arg(target);
        }
        cmd.spawn().map(|_| ()).map_err(|e| e.to_string())
    }
    #[cfg(target_os = "macos")]
    {
        let mut cmd = std::process::Command::new("open");
        if reveal {
            cmd.arg("-R");
        }
        cmd.arg(target).spawn().map(|_| ()).map_err(|e| e.to_string())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let t = if reveal { Path::new(target).parent().map(|p| p.display().to_string()).unwrap_or_default() } else { target.to_string() };
        std::process::Command::new("xdg-open").arg(t).spawn().map(|_| ()).map_err(|e| e.to_string())
    }
}

#[tauri::command]
#[specta::specta]
async fn open_path(path: String) -> Result<(), String> {
    shell_open(&path, false)
}

#[tauri::command]
#[specta::specta]
async fn reveal_path(path: String) -> Result<(), String> {
    shell_open(&path, true)
}

// ---- settings, engine, models ----------------------------------------------------------------

#[tauri::command]
#[specta::specta]
async fn settings_get() -> Result<Config, String> {
    Config::load().map_err(err)
}

#[tauri::command]
#[specta::specta]
async fn settings_save(settings: Config) -> Result<(), String> {
    settings.save().map_err(err)
}

#[tauri::command]
#[specta::specta]
fn engine_status() -> EngineStatus {
    let device = active_device();
    let running = ENGINE.lock().unwrap_or_else(|p| p.into_inner()).as_ref().is_some_and(|w| w.server.is_running());
    let dir = paths::engine_dir().ok();
    let folder = dir.as_ref().map(|d| d.display().to_string()).unwrap_or_default();
    let mut builds = dir.as_ref().and_then(|d| engine::list(d).ok()).unwrap_or_default();
    let active = device.build().and_then(|path| Ok((engine::start_check(&path)?, path)));
    if device.cpu() || active.is_err() { builds.iter_mut().for_each(|b| b.active = false); }
    match active {
        Ok((version, path)) => {
            if device.cpu() {
                builds.push(engine::Build {
                    name: "CPU (bundled)".into(), path: path.display().to_string(), active: true, previous: false,
                    bytes: std::fs::metadata(server::server_exe(&path)).map(|m| m.len()).unwrap_or_default(),
                });
            }
            EngineStatus { folder, builds, active_version: Some(version), running, error: None }
        }
        Err(e) => EngineStatus { folder, builds, active_version: None, running, error: Some(err(e)) }
    }
}

/// Add a llama.cpp build folder (our fork's, until official builds have the 2048 view).
#[tauri::command]
#[specta::specta]
async fn engine_add(app: AppHandle, dir: String) -> Result<String, String> {
    if BUSY.load(Ordering::SeqCst) { return Err("Finish the current trace before changing the engine.".into()); }
    let engine_dir = paths::engine_dir().map_err(err)?;
    let name = format!("local-{}", limn_core::util::stamp());
    engine::add_local(&engine_dir, Path::new(&dir), &name).map_err(err)?;
    stop_engine(&app);
    Ok(name)
}

#[tauri::command]
#[specta::specta]
async fn engine_use(app: AppHandle, build: String) -> Result<(), String> {
    if BUSY.load(Ordering::SeqCst) { return Err("Finish the current trace before changing the engine.".into()); }
    engine::use_build(&paths::engine_dir().map_err(err)?, &build).map_err(err)?;
    stop_engine(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
fn models_status() -> ModelsStatus {
    match paths::models_dir() {
        Ok(dir) => match models::status(&dir) {
            Ok(files) => ModelsStatus { folder: dir.display().to_string(), files, error: None },
            Err(e) => ModelsStatus { folder: dir.display().to_string(), files: vec![], error: Some(err(e)) },
        },
        Err(e) => ModelsStatus { folder: String::new(), files: vec![], error: Some(err(e)) },
    }
}

/// Copy the catalog's GGUF files in from a folder (checked by sha256).
#[tauri::command]
#[specta::specta]
async fn models_import(dir: String) -> Result<(), String> {
    models::import(&paths::models_dir().map_err(err)?, Path::new(&dir), &mut |_| {}).map_err(err)
}

/// Set the engine or models folder (`kind`: "engine" | "models").
#[tauri::command]
#[specta::specta]
async fn set_folder(app: AppHandle, kind: String, path: String) -> Result<(), String> {
    if BUSY.load(Ordering::SeqCst) || DOWNLOADING.load(Ordering::SeqCst) {
        return Err("Finish the current operation before changing folders.".into());
    }
    let mut cfg = Config::load().map_err(err)?;
    let folder = match kind.as_str() {
        "engine" => &mut cfg.folders.engine_dir,
        "models" => &mut cfg.folders.models_dir,
        _ => return Err(format!("unknown folder kind {kind}")),
    };
    std::fs::create_dir_all(&path).map_err(|e| e.to_string())?;
    *folder = path;
    cfg.save().map_err(err)?;
    stop_engine(&app);
    Ok(())
}

fn active_device() -> limn_core::hardware::Device {
    let warm = ENGINE.lock().unwrap_or_else(|p| p.into_inner()).as_ref()
        .filter(|w| w.server.is_running()).map(|w| w.device.clone());
    warm.unwrap_or_else(limn_core::hardware::Device::for_trace)
}

/// What the next trace would run with on this computer.
#[tauri::command]
#[specta::specta]
fn gpu_plan() -> GpuPlan {
    let cfg = Config::load().unwrap_or_default();
    let available = paths::models_dir().map(|d| models::available_quants(&d)).unwrap_or_default();
    // while our engine runs, its memory is ours: show the plan it was started with
    let device = active_device();
    let has_gpu = !device.cpu() || device.awaiting_gpu_build;
    if let Some(p) = warm_plan(&plan_key(&cfg)) {
        return GpuPlan { plan: p, available, has_gpu, device: device.label };
    }
    let choices = if available.is_empty() { models::decoder_quants() } else { available.clone() };
    GpuPlan {
        plan: device.plan(&cfg.trace.quant, &cfg.engine.kv, &choices, cfg.trace.max_new_tokens),
        available,
        has_gpu,
        device: device.label,
    }
}

/// The footer's meters (Sift's): one thread for the app's lifetime, a sample a second while the
/// window shows, one event each; while it is hidden or minimized only a 3 s wake to look again
/// (and keep the CPU baseline fresh): no query, no event.
fn start_meters(app: AppHandle) {
    let run = move || {
        let mut sampler = limn_core::meters::Sampler::new();
        loop {
            let shown = app
                .get_webview_window("main")
                .is_some_and(|w| w.is_visible().unwrap_or(false) && !w.is_minimized().unwrap_or(false));
            if shown {
                if let Some(warm) = ENGINE.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
                    sampler.select_device(warm.device.uuid.as_deref());
                }
                let _ = MetersUpdate(sampler.sample()).emit(&app);
                std::thread::sleep(Duration::from_secs(1));
            } else {
                sampler.refresh_cpu();
                std::thread::sleep(Duration::from_secs(3));
            }
        }
    };
    if let Err(e) = std::thread::Builder::new().name("meters".into()).spawn(run) {
        eprintln!("meters: {e}");
    }
}

// ---- the typed bindings ----------------------------------------------------------------------

#[cfg(debug_assertions)]
const BINDINGS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../src/lib/bindings.ts");

// ---- downloads: the engine build and the model files (one at a time) ------------------------

static DOWNLOADING: AtomicBool = AtomicBool::new(false);
static DOWNLOAD_CANCEL: AtomicBool = AtomicBool::new(false);

/// Run `work` on its own thread as the one download, with throttled progress events (a step of
/// 1 % or a new phase) and a done event.
fn spawn_download(
    app: AppHandle,
    what: &'static str,
    work: impl FnOnce(&mut dyn FnMut(&str, &str, u64, u64)) -> anyhow::Result<()> + Send + 'static,
) -> Result<(), String> {
    if DOWNLOADING.swap(true, Ordering::SeqCst) {
        return Err("a download is already running".into());
    }
    DOWNLOAD_CANCEL.store(false, Ordering::SeqCst);
    std::thread::spawn(move || {
        let mut last = (String::new(), String::new(), u64::MAX);
        let mut emit = |file: &str, phase: &str, done: u64, total: u64| {
            let step = if total > 0 { done * 100 / total } else { 0 };
            if last.0 != file || last.1 != phase || last.2 != step {
                last = (file.to_string(), phase.to_string(), step);
                let _ = DownloadProgress { what: what.into(), file: file.into(), phase: phase.into(), done: done as f64, total: total as f64 }.emit(&app);
            }
        };
        let result = work(&mut emit);
        let cancelled = DOWNLOAD_CANCEL.load(Ordering::SeqCst);
        DOWNLOADING.store(false, Ordering::SeqCst);
        let _ = DownloadDone { what: what.into(), error: result.err().filter(|_| !cancelled).map(err), cancelled }.emit(&app);
    });
    Ok(())
}

/// The newest published engine build for this machine (one GitHub request).
#[tauri::command]
#[specta::specta]
async fn engine_latest() -> Result<engine::Release, String> {
    tauri::async_runtime::spawn_blocking(engine::latest).await.map_err(|e| e.to_string())?.map_err(err)
}

/// Download, check and install the newest engine build, then use it (the running engine stops so
/// the next trace starts the new build).
#[tauri::command]
#[specta::specta]
fn engine_install(app: AppHandle) -> Result<(), String> {
    let dir = paths::engine_dir().map_err(err)?;
    if CANCEL.lock().unwrap().is_some() {
        return Err("a trace is running; install the engine after it".into());
    }
    let handle = app.clone();
    spawn_download(app, "engine", move |emit| {
        let rel = engine::latest()?;
        engine::install(&dir, &rel, &DOWNLOAD_CANCEL, &mut |phase, d, t| emit(&rel.build_name, phase, d, t))?;
        stop_engine(&handle);
        Ok(())
    })
}

/// Download the model files: the projector and `quant`'s decoder ("auto": the one this GPU's
/// plan picks; "all"). A stopped download resumes where it stopped.
#[tauri::command]
#[specta::specta]
fn models_download(app: AppHandle, quant: String) -> Result<(), String> {
    let dir = paths::models_dir().map_err(err)?;
    let cfg = Config::load().map_err(err)?;
    let quants = models::quants_to_download(&quant, &cfg.engine.kv, cfg.trace.max_new_tokens);
    spawn_download(app, "models", move |emit| models::download(&dir, &quants, &DOWNLOAD_CANCEL, emit))
}

/// Stop the running download.
#[tauri::command]
#[specta::specta]
fn download_cancel() -> bool {
    DOWNLOAD_CANCEL.store(true, Ordering::SeqCst);
    DOWNLOADING.load(Ordering::SeqCst)
}

// ---- Limn's own updates (Sift's: limn_core::updater, signed GitHub releases) -----------------

static APP_UPDATE_BUSY: AtomicBool = AtomicBool::new(false);

struct AppUpdateBusyGuard;
impl Drop for AppUpdateBusyGuard {
    fn drop(&mut self) {
        APP_UPDATE_BUSY.store(false, Ordering::SeqCst);
    }
}

/// Open an https link in the browser (a release page).
#[tauri::command]
#[specta::specta]
async fn open_url(url: String) -> Result<(), String> {
    if !url.starts_with("https://") || url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("only https links can be opened".into());
    }
    shell_open(&url, false)
}

/// This installation: version, lane, whether it can update itself, a staged update, a rollback.
#[tauri::command]
#[specta::specta]
async fn app_update_status() -> updater::InstallStatus {
    tauri::async_runtime::spawn_blocking(updater::install_status).await.unwrap_or_else(|_| updater::install_status())
}

/// Is there a newer Limn on the saved lane? (one GitHub request, more without a manifest)
#[tauri::command]
#[specta::specta]
async fn app_update_check(app: AppHandle) -> Result<updater::UpdateCheck, String> {
    let lane = Config::load().map_err(err)?.updates.lane;
    let c = tauri::async_runtime::spawn_blocking(move || updater::check(&lane)).await.map_err(|e| e.to_string())?.map_err(err)?;
    let _ = AppUpdateChecked(c.clone()).emit(&app);
    Ok(c)
}

/// Download the newest Limn, check its SHA-256 and signature and unpack it, on its own thread
/// (`app-update-progress`, then `app-update-done`).
#[tauri::command]
#[specta::specta]
fn app_update_download(app: AppHandle) -> Result<(), String> {
    let status = updater::install_status();
    if !status.can_self_update {
        return Err(status.reason.unwrap_or_else(|| "This build cannot update itself.".into()));
    }
    if APP_UPDATE_BUSY.swap(true, Ordering::SeqCst) {
        return Err("The update is already downloading.".into());
    }
    let lane = Config::load().map(|c| c.updates.lane).unwrap_or_else(|_| "auto".into());
    std::thread::spawn(move || {
        let _guard = AppUpdateBusyGuard;
        let res = (|| -> anyhow::Result<String> {
            let check = updater::check(&lane)?;
            let _ = AppUpdateChecked(check.clone()).emit(&app);
            if !check.update_available && !updater::is_sandbox() {
                return Ok(check.current_version);
            }
            updater::stage(&check, &|phase, done, total| {
                let _ = AppUpdateProgress { phase: phase.to_string(), done, total }.emit(&app);
            })?;
            Ok(check.latest_version)
        })();
        let done = match res {
            Ok(v) => AppUpdateDone { ok: true, version: Some(v), error: None },
            Err(e) => AppUpdateDone { ok: false, version: None, error: Some(err(e)) },
        };
        let _ = done.emit(&app);
    });
    Ok(())
}

/// A restart for an update or a rollback waits for the trace and the downloads.
fn idle_for_restart() -> Result<(), String> {
    if BUSY.load(Ordering::SeqCst) || DOWNLOADING.load(Ordering::SeqCst) {
        return Err("Wait for the trace or the download to finish before restarting Limn.".into());
    }
    if APP_UPDATE_BUSY.load(Ordering::SeqCst) {
        return Err("Wait for the update download to finish first.".into());
    }
    Ok(())
}

/// Copy the helper out of the install folder and start it (`limn update apply`): it waits for
/// this process to close, swaps (or rolls back), and opens the window again. Then the session.
fn start_update_helper(
    action: updater::ApplyAction,
    staged_dir: Option<PathBuf>,
    version: String,
    current: String,
    session: Option<updater::RestartSession>,
) -> anyhow::Result<()> {
    let install_dir = updater::active_install_dir();
    let updates_dir = updater::updates_dir();
    let helper = updater::helper_copy(&install_dir, &updates_dir)?;
    let pid = std::process::id();
    let watch_seconds = if action == updater::ApplyAction::Swap { updater::START_WATCH.as_secs() } else { 0 };
    let plan = updater::ApplyPlan {
        action,
        install_dir,
        updates_dir: updates_dir.clone(),
        staged_dir,
        wait_pid: Some(pid),
        wait_started: updater::process_started(pid),
        version,
        previous_version: Some(current),
        relaunch: true,
        watch_seconds,
    };
    updater::spawn_detached(&helper, &updater::helper_args(&plan))?;
    if let Some(sess) = session {
        let _ = updater::save_restart_session(&updates_dir, &sess);
    }
    Ok(())
}

/// Close once the answer has reached the page (the engine stops with the window).
fn close_for_update(app: AppHandle) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(120));
        stop_engine(&app);
        app.exit(0);
    });
}

/// Restart into the downloaded update (`session`: the page and image to open again).
#[tauri::command]
#[specta::specta]
async fn app_update_install(app: AppHandle, session: Option<updater::RestartSession>) -> Result<(), String> {
    idle_for_restart()?;
    let reopen = Config::load().map_err(err)?.updates.reopen_after_restart;
    tauri::async_runtime::spawn_blocking(move || -> anyhow::Result<()> {
        let status = updater::install_status();
        if !status.can_self_update {
            anyhow::bail!("{}", status.reason.unwrap_or_else(|| "This build cannot update itself.".into()));
        }
        let (version, staged_dir) =
            updater::find_staged(&updater::updates_dir()).ok_or_else(|| anyhow::anyhow!("No update is downloaded yet: download it first."))?;
        start_update_helper(updater::ApplyAction::Swap, Some(staged_dir), version, status.version, session.filter(|_| reopen))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(err)?;
    close_for_update(app);
    Ok(())
}

/// Restart into the previous version (kept in `.previous`).
#[tauri::command]
#[specta::specta]
async fn app_update_rollback(app: AppHandle, session: Option<updater::RestartSession>) -> Result<(), String> {
    idle_for_restart()?;
    let reopen = Config::load().map_err(err)?.updates.reopen_after_restart;
    tauri::async_runtime::spawn_blocking(move || -> anyhow::Result<()> {
        let status = updater::install_status();
        if !status.can_self_update {
            anyhow::bail!("{}", status.reason.unwrap_or_else(|| "This build cannot roll back.".into()));
        }
        let prev = status.previous_version.ok_or_else(|| anyhow::anyhow!("There is no previous version to go back to."))?;
        start_update_helper(updater::ApplyAction::Rollback, None, prev, status.version, session.filter(|_| reopen))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(err)?;
    close_for_update(app);
    Ok(())
}

/// How the last update or rollback went (read once, after the restart).
#[tauri::command]
#[specta::specta]
async fn take_update_outcome() -> Option<updater::UpdateOutcome> {
    tauri::async_runtime::spawn_blocking(|| updater::take_outcome(&updater::updates_dir())).await.ok().flatten()
}

/// The page and image open before an update restart (read once).
#[tauri::command]
#[specta::specta]
async fn take_restart_session() -> Option<updater::RestartSession> {
    tauri::async_runtime::spawn_blocking(|| updater::take_restart_session(&updater::updates_dir())).await.ok().flatten()
}

fn ipc_builder() -> tauri_specta::Builder<tauri::DynRuntime> {
    tauri_specta::Builder::<tauri::DynRuntime>::new()
        .dangerously_cast_bigints_to_number()
        .commands(tauri_specta::collect_commands![
            trace_start,
            trace_cancel,
            engine_stop,
            pick_image,
            pick_folder,
            image_info,
            svg_data_url,
            read_text,
            open_path,
            reveal_path,
            settings_get,
            settings_save,
            engine_status,
            engine_add,
            engine_use,
            models_status,
            models_import,
            models_download,
            engine_latest,
            engine_install,
            download_cancel,
            set_folder,
            gpu_plan,
            open_url,
            app_update_status,
            app_update_check,
            app_update_download,
            app_update_install,
            app_update_rollback,
            take_update_outcome,
            take_restart_session,
        ])
        .events(tauri_specta::collect_events![
            TraceEvent,
            TraceDone,
            EngineState,
            MetersUpdate,
            DownloadProgress,
            DownloadDone,
            AppUpdateChecked,
            AppUpdateProgress,
            AppUpdateDone
        ])
}

#[cfg(debug_assertions)]
fn render_bindings(builder: &tauri_specta::Builder<tauri::DynRuntime>) -> Result<String, String> {
    let tmp = std::env::temp_dir().join(format!("limn-bindings-{}.ts", std::process::id()));
    builder.export(specta_typescript::Typescript::default(), &tmp).map_err(|e| e.to_string())?;
    let text = std::fs::read_to_string(&tmp).map_err(|e| e.to_string());
    let _ = std::fs::remove_file(&tmp);
    text
}

fn main() {
    let ipc = ipc_builder();
    #[cfg(debug_assertions)]
    match render_bindings(&ipc) {
        Ok(fresh) if std::fs::read_to_string(BINDINGS).ok().as_deref() != Some(fresh.as_str()) => {
            if let Err(e) = std::fs::write(BINDINGS, fresh) {
                eprintln!("bindings: {e}");
            }
        }
        Ok(_) => {}
        Err(e) => panic!("the typed bindings cannot be written: {e}"),
    }
    // `limn-app --write-bindings`: only refresh src/lib/bindings.ts (above), no window
    if std::env::args().nth(1).as_deref() == Some("--write-bindings") {
        return;
    }
    let handler = ipc.invoke_handler();
    tauri::Builder::default()
        .runtime(tauri_runtime_wry::Wry::default())
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(handler)
        .setup(move |app| {
            if let Ok(dir) = app.path().resource_dir() {
                paths::set_resource_dir(dir);
            }
            ipc.mount_events(app);
            start_idle_watch(app.handle().clone());
            start_meters(app.handle().clone());
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running xync-svg");
}
