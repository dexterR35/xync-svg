//! What the window and the Rust side exchange (written into `src/lib/bindings.ts` by tauri-specta).

use serde::{Deserialize, Serialize};
use specta::Type;
use limn_core::{engine, meters, models, plan, updater};
use tauri_specta::Event;

/// One run from the Trace page: an image or a folder, this run's choices.
#[derive(Deserialize, Type)]
pub struct TraceRequest {
    pub input: String,
    /// write the SVGs here (None: beside each image)
    pub out_dir: Option<String>,
    /// exact | drawing | photo
    pub preset: String,
    pub seed: u32,
}

#[derive(Serialize, Type)]
pub struct ImageInfo {
    pub path: String,
    pub width: u32,
    pub height: u32,
    /// the image's box inside the model's 2048 square
    pub placed: [u32; 4],
    /// a PNG data URL of the image, at most 1024 px on its long side
    pub preview: String,
    pub is_folder: bool,
    pub images: u32,
}

#[derive(Serialize, Type)]
pub struct EngineStatus {
    pub folder: String,
    pub builds: Vec<engine::Build>,
    pub active_version: Option<String>,
    pub running: bool,
    pub error: Option<String>,
}

#[derive(Serialize, Type)]
pub struct ModelsStatus {
    pub folder: String,
    pub files: Vec<models::FileStatus>,
    pub error: Option<String>,
}

#[derive(Serialize, Type)]
pub struct GpuPlan {
    pub plan: plan::Plan,
    pub available: Vec<String>,
    pub has_gpu: bool,
    pub device: String,
}

/// A trace job's progress: limn-core's events (docs: crates/limn-core/src/events.rs).
#[derive(Serialize, Clone, Type, Event)]
pub struct TraceEvent(pub limn_core::events::Event);

#[derive(Serialize, Clone, Type, Event)]
pub struct TraceDone {
    pub ok: bool,
    pub cancelled: bool,
    pub error: Option<String>,
}

/// The engine (llama-server) started, became ready or stopped (also when idle).
#[derive(Serialize, Clone, Type, Event)]
pub struct EngineState {
    pub state: String,
}

/// The footer's meters, once a second while the window shows (`meters`).
#[derive(Clone, Serialize, Type, Event)]
#[tauri_specta(event_name = "meters")]
pub struct MetersUpdate(pub meters::Sample);

/// A download's progress (`what`: "engine" | "models"; `phase`: download, runtime, verify, unpack, test).
#[derive(Clone, Serialize, Type, Event)]
pub struct DownloadProgress {
    pub what: String,
    pub file: String,
    pub phase: String,
    pub done: f64,
    pub total: f64,
}

/// A download finished, failed (`error`) or was stopped (`cancelled`; model files resume).
#[derive(Clone, Serialize, Type, Event)]
pub struct DownloadDone {
    pub what: String,
    pub error: Option<String>,
    pub cancelled: bool,
}

/// The check for a newer Limn finished (`app-update-check`).
#[derive(Clone, Serialize, Type, Event)]
#[tauri_specta(event_name = "app-update-check")]
pub struct AppUpdateChecked(pub updater::UpdateCheck);

/// A Limn update's download, check and unpacking (`phase`: downloading, verifying, extracting).
#[derive(Clone, Serialize, Type, Event)]
#[tauri_specta(event_name = "app-update-progress")]
pub struct AppUpdateProgress {
    pub phase: String,
    pub done: u64,
    pub total: u64,
}

/// A Limn update is downloaded, checked and ready (`version`), or failed (`error`).
#[derive(Clone, Serialize, Type, Event)]
#[tauri_specta(event_name = "app-update-done")]
pub struct AppUpdateDone {
    pub ok: bool,
    pub version: Option<String>,
    pub error: Option<String>,
}
