//! llama-server, supervised (Sift's `llm/`): started on the first trace, kept warm while the user
//! works, stopped when idle, killed with the app (Job Object on Windows, PDEATHSIG on Linux).
//!
//! One request per image on the native `/completion` endpoint: the exact prompt
//! `<media marker> SVG:` (BOS + 1,057 image tokens + " SVG:" = Baidu's 1,060 tokens; the marker is
//! random per server start and read from `/props`), streamed, so the window can draw the SVG as it
//! is written, Cancel stops at the next token (the connection is dropped) and the loop guard can
//! stop a trace stuck repeating.

pub mod jobobject;

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

pub fn server_exe(build_dir: &Path) -> PathBuf {
    build_dir.join(if cfg!(windows) { "llama-server.exe" } else { "llama-server" })
}

fn free_port() -> Result<u16> {
    Ok(TcpListener::bind("127.0.0.1:0")?.local_addr()?.port())
}

pub struct Server {
    pub build_dir: PathBuf,
    pub args: Vec<String>,
    cuda_device: Option<String>,
    pub log_dir: PathBuf,
    inner: Mutex<Inner>,
    http: reqwest::blocking::Client,
}

#[derive(Default)]
struct Inner {
    child: Option<Child>,
    port: u16,
    ready: bool,
    marker: String,
    log_path: Option<PathBuf>,
    ready_after: f64,
}

/// What one streamed request returned.
#[derive(Clone, Debug, Default)]
pub struct Completion {
    pub text: String,
    pub token_ids: Vec<i64>,
    /// "eos" | "limit" | "cancel" | "loop" | "error"
    pub stop: String,
    pub prompt_tokens: u64,
    pub prompt_ms: f64,
    pub decode_tok_per_s: f64,
    pub tokens: u64,
}

/// The loop guard, as measured in bench/eval/loop_check.py: the last `window` generated tokens
/// repeat with a period of at most `max_period` tokens. Never fired on the 30 golden traces.
pub fn stuck_in_loop(tokens: &[i64], window: usize, max_period: usize) -> bool {
    if tokens.len() < window + max_period {
        return false;
    }
    let tail = &tokens[tokens.len() - window - max_period..];
    (1..=max_period).any(|p| tail[tail.len() - window..] == tail[tail.len() - window - p..tail.len() - p])
}

impl Server {
    pub fn new(build_dir: &Path, args: Vec<String>, log_dir: &Path, cuda_device: Option<String>) -> Server {
        Server {
            build_dir: build_dir.into(),
            args,
            cuda_device,
            log_dir: log_dir.into(),
            inner: Mutex::new(Inner::default()),
            http: reqwest::blocking::Client::builder()
                .timeout(None)
                .connect_timeout(Duration::from_secs(5))
                .build()
                .expect("http client"),
        }
    }

    pub fn is_running(&self) -> bool {
        self.inner.lock().unwrap().child.is_some()
    }

    pub fn log_path(&self) -> Option<PathBuf> {
        self.inner.lock().unwrap().log_path.clone()
    }

    fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.inner.lock().unwrap().port)
    }

    fn log_tail(&self, n: usize) -> String {
        let Some(p) = self.log_path() else { return String::new() };
        let s = std::fs::read_to_string(p).unwrap_or_default();
        let lines: Vec<&str> = s.lines().collect();
        lines[lines.len().saturating_sub(n)..].join("\n")
    }

    fn spawn(&self) -> Result<()> {
        let mut g = self.inner.lock().unwrap();
        if g.child.is_some() {
            return Ok(());
        }
        let exe = server_exe(&self.build_dir);
        if !exe.exists() {
            bail!("llama-server not found in {}. Choose an engine build: limn engine status", self.build_dir.display());
        }
        let port = free_port()?;
        std::fs::create_dir_all(&self.log_dir)?;
        let log_path = self.log_dir.join(format!("llama-server-{}-{port}.log", crate::util::stamp()));
        let mut log = std::fs::File::create(&log_path)?;
        let mut cl: Vec<String> = self.args.clone();
        cl.extend(["--host".into(), "127.0.0.1".into(), "--port".into(), port.to_string()]);
        writeln!(log, "{} {}\n", exe.display(), cl.join(" "))?;
        let mut cmd = Command::new(&exe);
        cmd.args(&cl).current_dir(&self.build_dir).stdin(Stdio::null()).stdout(log.try_clone()?).stderr(log);
        // llama.cpp must never reach the network while tracing (local only)
        cmd.env("LLAMA_ARG_OFFLINE", "1");
        if let Some(uuid) = &self.cuda_device { cmd.env("CUDA_VISIBLE_DEVICES", uuid); }
        crate::engine::configure_library_path(&mut cmd, &self.build_dir)?;
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
            cmd.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
        }
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::process::CommandExt;
            unsafe extern "C" {
                fn prctl(option: std::ffi::c_int, arg2: usize, arg3: usize, arg4: usize, arg5: usize) -> std::ffi::c_int;
            }
            unsafe {
                cmd.pre_exec(|| {
                    prctl(1, 9, 0, 0, 0); // PR_SET_PDEATHSIG, SIGKILL
                    Ok(())
                });
            }
        }
        let child = cmd.spawn()?;
        jobobject::register(&child);
        g.child = Some(child);
        g.port = port;
        g.ready = false;
        g.log_path = Some(log_path);
        Ok(())
    }

    /// Start (once) and wait until the model is loaded; reads the media marker.
    pub fn ensure_ready(&self, cancel: &AtomicBool) -> Result<f64> {
        if self.inner.lock().unwrap().ready {
            return Ok(0.0);
        }
        self.spawn()?;
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_secs(600) {
            if cancel.load(Ordering::Relaxed) {
                self.stop();
                bail!("cancelled while the engine was starting");
            }
            {
                let mut g = self.inner.lock().unwrap();
                let Some(child) = g.child.as_mut() else { bail!("the engine was stopped while starting") };
                if let Ok(Some(status)) = child.try_wait() {
                    g.child = None;
                    drop(g);
                    if status.code().map(|c| c as u32) == Some(0xC000_0135) {
                        bail!(
                            "llama-server could not start: a DLL it needs is missing (0xC0000135). Install the newest engine build: Engine â†’ Download and use."
                        );
                    }
                    bail!("llama-server exited with {status}.\n{}", self.log_tail(25));
                }
            }
            if let Ok(r) = self.http.get(format!("{}/health", self.base_url())).timeout(Duration::from_secs(2)).send()
                && r.status().is_success()
            {
                let props: Value = self.http.get(format!("{}/props", self.base_url())).send()?.json()?;
                let marker = props["media_marker"].as_str().unwrap_or("<__media__>").to_string();
                let mut g = self.inner.lock().unwrap();
                g.ready = true;
                g.marker = marker;
                g.ready_after = t0.elapsed().as_secs_f64();
                return Ok(g.ready_after);
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        self.stop();
        bail!("llama-server did not become ready in 10 minutes.\n{}", self.log_tail(25))
    }

    pub fn stop(&self) {
        let child = {
            let mut g = self.inner.lock().unwrap();
            g.ready = false;
            g.child.take()
        };
        if let Some(mut c) = child {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    /// One image -> streamed completion. `on_text(delta, n_tokens)` gets each piece as it comes.
    /// Stops on EOS, the token cap, `cancel`, or the loop guard (when `loop_guard`).
    pub fn trace(
        &self,
        png: &[u8],
        sampling: &Value,
        max_new_tokens: u32,
        loop_guard: bool,
        cancel: &AtomicBool,
        on_text: &mut dyn FnMut(&str, u64),
    ) -> Result<Completion> {
        use base64::Engine;
        let marker = self.inner.lock().unwrap().marker.clone();
        let mut payload = json!({
            "prompt": {"prompt_string": format!("{marker} SVG:"), "multimodal_data": [base64::engine::general_purpose::STANDARD.encode(png)]},
            "n_predict": max_new_tokens,
            "stream": true,
            "cache_prompt": false,
            "return_tokens": true,
        });
        if let Some(obj) = sampling.as_object() {
            for (k, v) in obj {
                payload[k] = v.clone();
            }
        }
        let response = self.http.post(format!("{}/completion", self.base_url())).json(&payload).send()?;
        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().unwrap_or_default();
            bail!("the engine refused the image ({status}): {body}");
        }
        let mut out = Completion::default();
        let reader = BufReader::new(response);
        for line in reader.lines() {
            let line = line?;
            let Some(data) = line.strip_prefix("data: ") else { continue };
            let chunk: Value = serde_json::from_str(data).map_err(|e| anyhow!("bad stream chunk: {e}: {data}"))?;
            if let Some(err) = chunk.get("error") {
                bail!("engine error: {err}");
            }
            let piece = chunk["content"].as_str().unwrap_or("");
            if let Some(ids) = chunk["tokens"].as_array() {
                out.token_ids.extend(ids.iter().filter_map(|v| v.as_i64()));
            }
            out.text.push_str(piece);
            if !piece.is_empty() {
                on_text(piece, out.token_ids.len() as u64);
            }
            if chunk["stop"].as_bool() == Some(true) {
                let t = &chunk["timings"];
                out.prompt_tokens = t["prompt_n"].as_u64().unwrap_or(0);
                out.prompt_ms = t["prompt_ms"].as_f64().unwrap_or(0.0);
                out.tokens = t["predicted_n"].as_u64().unwrap_or(out.token_ids.len() as u64);
                out.decode_tok_per_s = t["predicted_per_second"].as_f64().unwrap_or(0.0);
                out.stop = match chunk["stop_type"].as_str() {
                    Some("eos") | Some("word") => "eos".into(),
                    Some("limit") => "limit".into(),
                    Some(other) => other.into(),
                    None => "eos".into(),
                };
                return Ok(out);
            }
            if cancel.load(Ordering::Relaxed) {
                out.stop = "cancel".into();
                out.tokens = out.token_ids.len() as u64;
                return Ok(out); // dropping the response closes the connection: the engine stops
            }
            if loop_guard && out.token_ids.len() % 16 == 0 && stuck_in_loop(&out.token_ids, 256, 8) {
                out.stop = "loop".into();
                out.tokens = out.token_ids.len() as u64;
                return Ok(out);
            }
        }
        bail!("the engine closed the stream before the end.\n{}", self.log_tail(15))
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::stuck_in_loop;

    #[test]
    fn loop_guard_needs_a_long_short_period() {
        let mut t: Vec<i64> = (0..300).collect();
        assert!(!stuck_in_loop(&t, 256, 8));
        t.extend(std::iter::repeat_n([7, 9], 140).flatten());
        assert!(stuck_in_loop(&t, 256, 8));
        let varied: Vec<i64> = (0..600).map(|i| (i * 7919) % 1000).collect();
        assert!(!stuck_in_loop(&varied, 256, 8));
    }
}
