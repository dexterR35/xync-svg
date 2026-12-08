//! One image -> `<name>.svg` (+ a report, + the raw text when the SVG is incomplete).
//!
//! 1 prepare: Baidu's pixels (`prepare.rs`), a lossless PNG for the engine
//! 2 trace:   llama-server streams the SVG (`server.rs`): events for the live drawing
//! 3 finish:  Baidu's extraction, the viewBox cropped to the image (exact), the safety scan,
//!            the files written, the report in plain words

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use anyhow::{Context, Result};
use serde::Serialize;

use crate::events::Event;
use crate::server::Server;

#[derive(Clone, Debug)]
pub struct Options {
    pub preset: String,
    pub seed: u32,
    pub max_new_tokens: u32,
    pub loop_guard: bool,
    pub keep_canvas: bool,
    pub keep_raw: bool,
    /// write `<stem>.svg` here; None: beside the image
    pub out_dir: Option<PathBuf>,
}

#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Outcome {
    pub image: String,
    pub svg_path: Option<String>,
    pub raw_path: Option<String>,
    pub report_path: String,
    /// "end" | "cap" | "loop" | "cancel"
    pub stop: String,
    pub tokens: u64,
    pub seconds: f64,
    pub read_seconds: f64,
    /// decode speed, for measurements (bench/); never shown to users: it depends on the machine
    pub decode_tok_per_s: f64,
    pub elements: usize,
    pub texts: usize,
    pub warnings: Vec<String>,
    pub error: Option<String>,
}

fn stop_word(engine_stop: &str) -> &'static str {
    match engine_stop {
        "eos" => "end",
        "limit" => "cap",
        "loop" => "loop",
        "cancel" => "cancel",
        _ => "error",
    }
}

pub fn output_paths(image: &Path, out_dir: Option<&Path>) -> (PathBuf, PathBuf, PathBuf) {
    let stem = image.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "image".into());
    let dir = out_dir.map(PathBuf::from).unwrap_or_else(|| image.parent().map(PathBuf::from).unwrap_or_default());
    (dir.join(format!("{stem}.svg")), dir.join(format!("{stem}.raw.txt")), dir.join(format!("{stem}.xync-svg.txt")))
}

pub fn trace_image(
    server: &Server,
    image: &Path,
    opts: &Options,
    cancel: &AtomicBool,
    emit: &mut dyn FnMut(Event),
) -> Result<Outcome> {
    let t0 = Instant::now();
    let file = image.display().to_string();
    emit(Event::Stage { file: file.clone(), name: "prepare".into() });
    let prepared = crate::prepare::prepare(image)?;
    let png = crate::prepare::to_png(&prepared.image)?;
    emit(Event::Prepared {
        file: file.clone(),
        width: prepared.source_size.0,
        height: prepared.source_size.1,
        placed: [prepared.placed.0, prepared.placed.1, prepared.placed.2, prepared.placed.3],
    });
    emit(Event::Stage { file: file.clone(), name: "read".into() });
    let sampling = crate::config::sampling(&opts.preset, opts.seed);
    let mut first_token: Option<f64> = None;
    let completion = server.trace(&png, &sampling, opts.max_new_tokens, opts.loop_guard, cancel, &mut |text, n| {
        if first_token.is_none() {
            first_token = Some(t0.elapsed().as_secs_f64());
        }
        emit(Event::Tokens { file: file.clone(), text: text.to_string(), n });
    })?;
    emit(Event::Stage { file: file.clone(), name: "write".into() });
    let stop = stop_word(&completion.stop).to_string();
    let (svg_path, raw_path, report_path) = output_paths(image, opts.out_dir.as_deref());
    if let Some(dir) = svg_path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut warnings = Vec::new();
    let mut out = Outcome {
        image: file.clone(),
        svg_path: None,
        raw_path: None,
        report_path: report_path.display().to_string(),
        stop: stop.clone(),
        tokens: completion.tokens,
        seconds: t0.elapsed().as_secs_f64(),
        read_seconds: completion.prompt_ms / 1000.0,
        decode_tok_per_s: completion.decode_tok_per_s,
        elements: 0,
        texts: 0,
        warnings: Vec::new(),
        error: None,
    };
    match crate::svg::extract(&completion.text) {
        Ok(svg) => {
            let svg = if opts.keep_canvas {
                svg
            } else {
                crate::svg::crop_to_image(&svg, prepared.placed, prepared.source_size, crate::prepare::SIZE)
            };
            warnings.extend(crate::svg::safety(&svg).into_iter().map(|w| format!("unsafe content: {w}")));
            let (elements, _groups, texts) = crate::svg::stats(&svg);
            out.elements = elements;
            out.texts = texts;
            std::fs::write(&svg_path, &svg).with_context(|| format!("writing {}", svg_path.display()))?;
            out.svg_path = Some(svg_path.display().to_string());
        }
        Err(e) => out.error = Some(e.to_string()),
    }
    match stop.as_str() {
        "cap" => warnings.push(format!("stopped at the {}-token cap before the SVG was finished", opts.max_new_tokens)),
        "loop" => warnings.push("stopped: the model was repeating itself (loop); the SVG is cut".into()),
        "cancel" => warnings.push("cancelled".into()),
        _ => {}
    }
    if out.svg_path.is_none() || opts.keep_raw {
        std::fs::write(&raw_path, &completion.text)?;
        out.raw_path = Some(raw_path.display().to_string());
    }
    out.warnings = warnings;
    std::fs::write(&report_path, report(&out, &prepared, &opts.preset))?;
    Ok(out)
}

fn report(o: &Outcome, p: &crate::prepare::Prepared, preset: &str) -> String {
    let mut s = String::new();
    s.push_str(&format!("xync-svg report, {}\n\n", crate::util::now_minutes()));
    s.push_str(&format!("Image:   {} ({} x {}{})\n", o.image, p.source_size.0, p.source_size.1, if p.had_alpha { ", transparency flattened onto white" } else { "" }));
    match &o.svg_path {
        Some(svg) => s.push_str(&format!("SVG:     {svg} ({} elements, {} text labels)\n", o.elements, o.texts)),
        None => s.push_str(&format!("SVG:     none ({})\n", o.error.as_deref().unwrap_or("unknown error"))),
    }
    s.push_str(&format!(
        "Trace:   {} tokens in {:.1} s (image read in {:.1} s), preset {preset}, ended: {}\n",
        o.tokens, o.seconds, o.read_seconds, o.stop
    ));
    if !o.warnings.is_empty() {
        s.push_str("\nWarnings:\n");
        for w in &o.warnings {
            s.push_str(&format!("- {w}\n"));
        }
    }
    s
}
