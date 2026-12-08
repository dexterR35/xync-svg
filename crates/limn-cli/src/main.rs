//! `limn`: image in, editable SVG out, locally (Baidu's Unlimited-SVG on llama.cpp).
//!
//!   limn trace <image|folder> [-o <dir>] [--preset exact|drawing|photo] [--json]
//!   xync-svg-cli engine status | add <llama.cpp bin dir> [--name N] | use <build> | folder <dir>
//!   xync-svg-cli models status | verify | import <dir> | folder <dir>
//!   limn config show | path | set <section.key> <value>
//!   limn update status | check | download | install | rollback   (Limn itself, signed releases)

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use anyhow::{Result, bail};
use clap::{Parser, Subcommand};
use limn_core::config::Config;
use limn_core::events::Event;
use limn_core::{engine, models, paths, server, trace};

#[derive(Parser)]
#[command(name = "xync-svg-cli", version, about = "Convert images into editable SVG files on this computer.")]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Check hardware, the selected engine, and available inference memory offline
    Doctor,
    /// Trace images into SVG (one image, or every image in a folder)
    Trace {
        input: PathBuf,
        /// output folder (default: beside each image)
        #[arg(short, long)]
        out: Option<PathBuf>,
        /// exact (greedy) | drawing (0.3) | photo (0.6)
        #[arg(long)]
        preset: Option<String>,
        #[arg(long)]
        seed: Option<u32>,
        /// auto | q8_0 | q4_k_m
        #[arg(long)]
        quant: Option<String>,
        /// auto | f16 | q8_0
        #[arg(long)]
        kv: Option<String>,
        #[arg(long)]
        max_tokens: Option<u32>,
        #[arg(long)]
        no_loop_guard: bool,
        #[arg(long)]
        keep_canvas: bool,
        #[arg(long)]
        keep_raw: bool,
        /// one JSON event per line on stdout
        #[arg(long)]
        json: bool,
    },
    Engine {
        #[command(subcommand)]
        action: EngineCmd,
    },
    Models {
        #[command(subcommand)]
        action: ModelsCmd,
    },
    Config {
        #[command(subcommand)]
        action: ConfigCmd,
    },
    /// Development tools
    Dev {
        #[command(subcommand)]
        action: DevCmd,
    },
}

#[derive(Subcommand)]
enum DevCmd {
    /// Save the 2048x2048 image supplied to the model as a PNG
    Prepare { image: PathBuf, out: PathBuf },
}

#[derive(Subcommand)]
enum EngineCmd {
    Status,
    /// Download the newest engine build for this machine (checked by sha256) and use it
    Install,
    /// Show the newest published engine build for this machine
    Check,
    /// Copy a compatible engine build into the engine folder and activate it
    Add {
        dir: PathBuf,
        #[arg(long)]
        name: Option<String>,
    },
    Use { build: String },
    Folder { dir: PathBuf },
}

#[derive(Subcommand)]
enum ModelsCmd {
    Status,
    Verify,
    /// Download the model (resumable, checked by sha256): the projector and the decoder that fits
    /// this GPU, or the ones named (q8_0, q4_k_m, all)
    Download {
        #[arg(long)]
        quant: Option<String>,
    },
    /// Copy the catalog's GGUF files from a folder (checked by sha256)
    Import { dir: PathBuf },
    Folder { dir: PathBuf },
}

#[derive(Subcommand)]
enum ConfigCmd {
    Show,
    Path,
    Set { key: String, value: String },
}

const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "bmp", "gif", "tif", "tiff"];

fn images_in(input: &Path) -> Result<Vec<PathBuf>> {
    if input.is_file() {
        return Ok(vec![input.to_path_buf()]);
    }
    if !input.is_dir() {
        bail!("{} is neither an image nor a folder", input.display());
    }
    let mut v: Vec<PathBuf> = std::fs::read_dir(input)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.extension().and_then(|e| e.to_str()).is_some_and(|e| IMAGE_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
        })
        .collect();
    v.sort();
    Ok(v)
}

fn gib(bytes: u64) -> String {
    format!("{:.2} GB", bytes as f64 / (1u64 << 30) as f64)
}

fn main() {
    let code = match run() {
        Ok(code) => code,
        Err(e) => {
            eprintln!("error: {e:#}");
            2
        }
    };
    std::process::exit(code);
}

fn run() -> Result<i32> {
    let cli = Cli::parse();
    // before the settings: the helper copy swaps files whatever they hold
    let mut cfg = Config::load()?;
    match cli.command {
        Cmd::Doctor => {
            let device = limn_core::hardware::Device::for_trace();
            println!("Device: {}", device.label);
            if let Some(n) = device.free_gib { println!("Available memory: {n:.1} GiB"); }
            if let Some(t) = limn_core::hardware::Device::detect().targets.first() { println!("Recommended accelerator: {}", t.backend); }
            let build = device.build()?;
            println!("Engine: {} ({})", build.display(), engine::start_check(&build)?);
            match paths::models_dir() {
                Ok(dir) => {
                    for f in models::status(&dir)? { println!("Model: {} ({})", f.file.name, f.state); }
                }
                Err(_) => println!("Models: choose a folder on the Models page to set up tracing."),
            }
        }
        Cmd::Dev { action: DevCmd::Prepare { image, out } } => {
            let p = limn_core::prepare::prepare(&image)?;
            p.image.save(&out)?;
            println!("{} -> {} (placed {:?}, source {:?})", image.display(), out.display(), p.placed, p.source_size);
        }
        Cmd::Config { action } => match action {
            ConfigCmd::Path => println!("{}", paths::settings_file().display()),
            ConfigCmd::Show => print!("{}", toml_string(&cfg)?),
            ConfigCmd::Set { key, value } => {
                cfg.set(&key, &value)?;
                cfg.save()?;
                println!("{key} = {value}");
            }
        },
        Cmd::Engine { action } => match action {
            EngineCmd::Folder { dir } => {
                std::fs::create_dir_all(&dir)?;
                cfg.folders.engine_dir = dir.display().to_string();
                cfg.save()?;
                println!("engine folder: {}", dir.display());
            }
            EngineCmd::Status if limn_core::hardware::Device::for_trace().cpu() => {
                let device = limn_core::hardware::Device::for_trace();
                println!("{} · bundled CPU engine {}", device.label, engine::start_check(&device.build()?)?);
            }
            EngineCmd::Check | EngineCmd::Install if limn_core::hardware::Device::detect().cpu() => {
                let device = limn_core::hardware::Device::for_trace();
                let build = device.build()?;
                println!("{} · bundled CPU engine {}", device.label, engine::start_check(&build)?);
            }
            EngineCmd::Status => {
                let dir = paths::engine_dir()?;
                println!("engine folder: {}", dir.display());
                for b in engine::list(&dir)? {
                    let mark = if b.active { "* " } else if b.previous { "  (previous) " } else { "  " };
                    let v = engine::version(Path::new(&b.path)).unwrap_or_default();
                    println!("{mark}{}  {}  {}", b.name, gib(b.bytes), v);
                }
            }
            EngineCmd::Add { dir, name } => {
                let name = name.unwrap_or_else(|| format!("local-{}", limn_core::util::stamp()));
                let dst = engine::add_local(&paths::engine_dir()?, &dir, &name)?;
                println!("added and active: {} ({})", name, engine::version(&dst).unwrap_or_default());
            }
            EngineCmd::Check => {
                let r = engine::latest()?;
                let active = paths::engine_dir().ok().and_then(|dir| engine::current(&dir).ok()).and_then(|d| d.file_name().map(|n| n.to_string_lossy().to_string()));
                println!("newest for this machine: {} ({}, {})", r.build_name, gib(r.size as u64), r.published);
                println!("active: {}", active.as_deref().unwrap_or("none"));
            }
            EngineCmd::Install => {
                let dir = paths::engine_dir()?;
                let r = engine::latest()?;
                eprintln!("installing {} ({})", r.build_name, gib(r.size as u64));
                let cancel = std::sync::atomic::AtomicBool::new(false);
                let mut last = String::new();
                let name = engine::install(&dir, &r, &cancel, &mut |phase, done, total| {
                    let line = if total > 1 { format!("{phase} {}%", done * 100 / total) } else { phase.to_string() };
                    if line != last {
                        eprint!("\r{line}    ");
                        last = line;
                    }
                })?;
                eprintln!();
                println!("installed and active: {name} ({})", engine::version(&dir.join(&name)).unwrap_or_default());
            }
            EngineCmd::Use { build } => {
                engine::use_build(&paths::engine_dir()?, &build)?;
                println!("active: {build}");
            }
        },
        Cmd::Models { action } => match action {
            ModelsCmd::Folder { dir } => {
                std::fs::create_dir_all(&dir)?;
                cfg.folders.models_dir = dir.display().to_string();
                cfg.save()?;
                println!("models folder: {}", dir.display());
            }
            ModelsCmd::Status => {
                for s in models::status(&paths::models_dir()?)? {
                    println!("{:<8} {:<40} {} / {}", s.state, s.file.name, gib(s.bytes), gib(s.file.size));
                }
            }
            ModelsCmd::Verify => {
                let bad = models::verify(&paths::models_dir()?, &mut |name, done, size| {
                    if done == size {
                        eprintln!("verified {name}");
                    }
                })?;
                if bad.is_empty() {
                    println!("installed model files match the catalog");
                } else {
                    println!("not matching: {}", bad.join(", "));
                    return Ok(1);
                }
            }
            ModelsCmd::Download { quant } => {
                let quants = models::quants_to_download(quant.as_deref().unwrap_or(&cfg.trace.quant), &cfg.engine.kv, cfg.trace.max_new_tokens);
                eprintln!("downloading the projector and the {} decoder", quants.join(" and "));
                let cancel = std::sync::atomic::AtomicBool::new(false);
                let mut last = String::new();
                models::download(&paths::models_dir()?, &quants, &cancel, &mut |file, phase, done, total| {
                    let line = format!("{file}: {phase} {}%", done * 100 / total.max(1));
                    if line != last {
                        eprint!("\r{line}    ");
                        last = line;
                    }
                })?;
                eprintln!();
                println!("done");
            }
            ModelsCmd::Import { dir } => {
                models::import(&paths::models_dir()?, &dir, &mut |name| eprintln!("importing {name}"))?;
                println!("done");
            }
        },
        Cmd::Trace { input, out, preset, seed, quant, kv, max_tokens, no_loop_guard, keep_canvas, keep_raw, json } => {
            let t = &cfg.trace;
            let opts = trace::Options {
                preset: preset.unwrap_or_else(|| t.preset.clone()),
                seed: seed.unwrap_or(t.seed),
                max_new_tokens: max_tokens.unwrap_or(t.max_new_tokens),
                loop_guard: !no_loop_guard && t.loop_guard,
                keep_canvas: keep_canvas || t.keep_canvas,
                keep_raw: keep_raw || t.keep_raw,
                out_dir: out,
            };
            return trace_cmd(&cfg, &input, opts, quant.unwrap_or_else(|| t.quant.clone()), kv.unwrap_or_else(|| cfg.engine.kv.clone()), json);
        }
    }
    Ok(0)
}

fn toml_string(cfg: &Config) -> Result<String> {
    Ok(limn_core::config::to_toml(cfg)?)
}

fn trace_cmd(cfg: &Config, input: &Path, mut opts: trace::Options, quant: String, kv: String, json: bool) -> Result<i32> {
    let images = images_in(input)?;
    if images.is_empty() {
        bail!("no images in {}", input.display());
    }
    let device = limn_core::hardware::Device::for_trace();
    let build = device.build()?;
    let models_dir = paths::models_dir()?;
    let p = device.trace_plan(&quant, &kv, &models::available_quants(&models_dir), opts.max_new_tokens)?;
    opts.max_new_tokens = p.max_new_tokens;
    let (decoder, projector) = models::files_for(&models_dir, &p.quant)?;
    let t0 = Instant::now();
    let mut emit = |e: Event| {
        if json {
            println!("{}", serde_json::to_string(&e).unwrap_or_default());
        } else {
            match &e {
                Event::JobStart { quant, kv, ctx, note, .. } => {
                    eprintln!("engine: {quant} decoder, {kv} KV cache, {ctx} tokens of context");
                    if let Some(n) = note {
                        eprintln!("note: {n}");
                    }
                }
                Event::Server { state, seconds } => eprintln!("engine {state}{}", seconds.map(|s| format!(" in {s:.1} s")).unwrap_or_default()),
                Event::FileStart { file, index, total } => eprintln!("[{}/{}] {file}", index + 1, total),
                Event::FileDone { outcome: o } => eprintln!(
                    "  -> {} ({} tokens, {:.1} s, ended: {}{})",
                    o.svg_path.as_deref().unwrap_or("no SVG"),
                    o.tokens,
                    o.seconds,
                    o.stop,
                    if o.warnings.is_empty() { String::new() } else { format!("; {}", o.warnings.join("; ")) }
                ),
                Event::FileError { file, error } => eprintln!("  !! {file}: {error}"),
                _ => {}
            }
        }
    };
    emit(Event::JobStart {
        files: images.len(),
        quant: p.quant.clone(),
        kv: p.kv.clone(),
        ctx: p.ctx,
        engine: build.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
        note: p.note.clone(),
    });
    let srv = server::Server::new(&build, limn_core::server_args(&decoder, &projector, &p, &cfg.engine.flash_attn, device.cpu()), &paths::log_dir(), device.uuid);
    let cancel = AtomicBool::new(false);
    emit(Event::Server { state: "starting".into(), seconds: None });
    let ready = srv.ensure_ready(&cancel)?;
    emit(Event::Server { state: "ready".into(), seconds: Some(ready) });
    let (mut ok, mut failed) = (0, 0);
    for (i, img) in images.iter().enumerate() {
        emit(Event::FileStart { file: img.display().to_string(), index: i, total: images.len() });
        match trace::trace_image(&srv, img, &opts, &cancel, &mut emit) {
            Ok(o) => {
                if o.svg_path.is_some() {
                    ok += 1;
                } else {
                    failed += 1;
                }
                emit(Event::FileDone { outcome: o });
            }
            Err(e) => {
                failed += 1;
                emit(Event::FileError { file: img.display().to_string(), error: format!("{e:#}") });
            }
        }
    }
    srv.stop();
    emit(Event::Server { state: "stopped".into(), seconds: None });
    emit(Event::JobDone { files: images.len(), ok, failed, seconds: t0.elapsed().as_secs_f64() });
    Ok(if failed > 0 { 1 } else { 0 })
}
