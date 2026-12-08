//! Fitting the GPU (the worker's lesson: decide before tracing, never spill into system RAM).
//!
//! llama-server holds, on the GPU: the decoder weights, the vision projector, the KV cache for
//! the whole context (reserved at start), and compute buffers (the decoder's, and the vision
//! encoder's for one 2048 image). The plan picks the decoder quantization, the context and the
//! KV cache type for the GPU's free memory now. Numbers: docs/LEARNINGS.md (track G, app).

use serde::Serialize;

const GIB: f64 = (1u64 << 30) as f64;

/// Bytes on the GPU besides the KV cache, measured per quantization (weights + projector +
/// compute buffers + CUDA context), with the row-block SAM attention of our llama.cpp branch.
fn fixed_gib(quant: &str) -> f64 {
    match quant {
        "q8_0" => 2.91 + 0.81 + 0.95,
        _ => 1.73 + 0.81 + 0.95,
    }
}

/// KV cache per token: 12 layers x (K + V) x 10 heads x 128 dims, f16 = 61,440 bytes; q8_0 ~ 34/64 of it.
fn kv_bytes_per_token(kv: &str) -> f64 {
    if kv == "q8_0" { 61_440.0 * 34.0 / 64.0 } else { 61_440.0 }
}

/// Baidu's 30,000 new tokens + the 1,060-token prompt, rounded up.
pub const FULL_CONTEXT: u32 = 31_232;
const MARGIN_GIB: f64 = 0.35;

#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Plan {
    pub quant: String,
    pub kv: String,
    pub ctx: u32,
    pub max_new_tokens: u32,
    pub free_gib: f64,
    pub needed_gib: f64,
    /// a sentence for the user when the plan had to give something up
    pub note: Option<String>,
}

/// Memory available to the model on the current GPU.
#[cfg(target_os = "macos")]
pub fn free_vram_gib() -> Option<f64> {
    unsafe extern "C" { fn xync_metal_budget() -> u64; }
    let bytes = unsafe { xync_metal_budget() };
    (bytes > 0).then_some(bytes as f64 / GIB)
}

#[cfg(not(target_os = "macos"))]
pub fn free_vram_gib() -> Option<f64> {
    let mut cmd = std::process::Command::new("nvidia-smi");
    cmd.args(["--query-gpu=memory.free", "--format=csv,noheader,nounits"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd.output().ok()?;
    String::from_utf8_lossy(&out.stdout).lines().next()?.trim().parse::<f64>().ok().map(|mib| mib / 1024.0)
}

fn needed(quant: &str, kv: &str, ctx: u32) -> f64 {
    fixed_gib(quant) + kv_bytes_per_token(kv) * ctx as f64 / GIB
}

/// `quant`/`kv`: "auto" or a forced value; `available`: decoder quantizations on disk.
pub fn plan(free_gib: Option<f64>, quant: &str, kv: &str, available: &[String], max_new_tokens: u32) -> Plan {
    let free = free_gib.unwrap_or(0.0);
    let wanted_ctx = (max_new_tokens + 1_232).min(FULL_CONTEXT);
    let quants: Vec<&str> = match quant {
        "auto" => ["q8_0", "q4_k_m"].into_iter().filter(|q| available.iter().any(|a| a == q)).collect(),
        q => vec![q],
    };
    let kvs: Vec<&str> = match kv {
        "auto" => vec!["f16", "q8_0"],
        k => vec![k],
    };
    // best first: higher precision weights, then exact (f16) KV, at the full context
    for q in &quants {
        for k in &kvs {
            let need = needed(q, k, wanted_ctx) + MARGIN_GIB;
            if need <= free {
                let note = (*k == "q8_0" && kv == "auto")
                    .then(|| "The KV cache is stored in 8 bits to fit the full 30,000 tokens on this GPU.".to_string());
                return Plan { quant: q.to_string(), kv: k.to_string(), ctx: wanted_ctx, max_new_tokens, free_gib: free, needed_gib: need, note };
            }
        }
    }
    // nothing fits the full context: the smallest weights and KV, and a shorter cap
    let q = quants.last().copied().unwrap_or("q4_k_m");
    let k = kvs.last().copied().unwrap_or("q8_0");
    let room = free - MARGIN_GIB - fixed_gib(q);
    let ctx = ((room * GIB / kv_bytes_per_token(k)) as u32).clamp(2_048.min(wanted_ctx), wanted_ctx);
    let max_new = ctx.saturating_sub(1_232).max(512).min(max_new_tokens);
    Plan {
        quant: q.into(),
        kv: k.into(),
        ctx,
        max_new_tokens: max_new,
        free_gib: free,
        needed_gib: needed(q, k, ctx) + MARGIN_GIB,
        note: Some(format!(
            "Only {free:.1} GB of GPU memory is free: traces stop after {max_new} tokens (Baidu's cap is 30,000). Close other GPU apps for longer traces."
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn both() -> Vec<String> {
        vec!["q8_0".into(), "q4_k_m".into()]
    }

    #[test]
    fn an_8_gb_card_gets_q8_0() {
        let p = plan(Some(7.2), "auto", "auto", &both(), 30_000);
        assert_eq!((p.quant.as_str(), p.ctx), ("q8_0", 31_232), "{p:?}");
    }

    #[test]
    fn a_6_gb_card_gets_q4_k_m_full_context() {
        let p = plan(Some(5.3), "auto", "auto", &both(), 30_000);
        assert_eq!(p.quant, "q4_k_m", "{p:?}");
        assert_eq!(p.max_new_tokens, 30_000);
    }

    #[test]
    fn a_small_card_gets_a_shorter_cap_and_a_note() {
        let p = plan(Some(3.6), "auto", "auto", &both(), 30_000);
        assert!(p.max_new_tokens < 30_000 && p.note.is_some(), "{p:?}");
    }
}
