//! Limn core: an image in, an editable SVG out, with Baidu's Unlimited-SVG on llama.cpp.
//! The window and the `limn` command line both call into it.
//!
//! - `prepare`  Baidu's input picture, pixel for pixel (Pillow's resampling ported)
//! - `server`   llama-server, supervised; one streamed request per image; the loop guard
//! - `trace`    one image -> SVG + report; `svg`: extraction, viewBox crop, safety scan
//! - `plan`     fitting the GPU: quantization, context, KV cache type from the free memory
//! - `engine`   llama.cpp builds in the user's engine folder; `models`: the pinned GGUF files
//! - `updater`  Limn's own updates: signed GitHub releases, staged, swapped in by a helper copy
//! - `config`, `paths`, `events`, `util`, `build_info`

pub mod build_info;
pub mod config;
pub mod engine;
pub mod hardware;
pub mod meters;
pub mod events;
pub mod models;
pub mod paths;
pub mod plan;
pub mod prepare;
pub mod server;
pub mod svg;
pub mod trace;
pub mod updater;
pub mod util;

/// llama-server's arguments for a plan (the model files, the context, the KV cache type).
pub fn server_args(decoder: &std::path::Path, projector: &std::path::Path, plan: &plan::Plan, flash_attn: &str, cpu: bool) -> Vec<String> {
    let mut args = vec![
        "-m".into(),
        decoder.display().to_string(),
        "--mmproj".into(),
        projector.display().to_string(),
        "-c".into(),
        plan.ctx.to_string(),
        "-ngl".into(),
        if cpu { "0" } else { "99" }.into(),
        "-np".into(),
        "1".into(),
        "--offline".into(),
        "--no-webui".into(),
        "-fa".into(),
        if cpu { "off" } else { flash_attn }.into(),
    ];
    if cpu { args.push("--no-mmproj-offload".into()); }
    if plan.kv != "f16" {
        args.extend(["-ctk".into(), plan.kv.clone(), "-ctv".into(), plan.kv.clone()]);
    }
    args
}
