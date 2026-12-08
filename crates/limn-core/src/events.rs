//! Progress events: `limn trace --json` prints one per line on stdout; the window receives
//! the same objects (docs/events.md once the window exists).

use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    JobStart { files: usize, quant: String, kv: String, ctx: u32, engine: String, note: Option<String> },
    Server { state: String, seconds: Option<f64> },
    FileStart { file: String, index: usize, total: usize },
    Stage { file: String, name: String },
    /// the image as the model sees it: its size, and its box inside the 2048 square
    Prepared { file: String, width: u32, height: u32, placed: [u32; 4] },
    /// a piece of the SVG text as it is written; `n` = tokens so far
    Tokens { file: String, text: String, n: u64 },
    FileDone { outcome: crate::trace::Outcome },
    FileError { file: String, error: String },
    Warning { message: String },
    JobDone { files: usize, ok: usize, failed: usize, seconds: f64 },
}
