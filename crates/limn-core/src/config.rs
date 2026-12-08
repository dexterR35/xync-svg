//! Settings: one `settings.toml` shared by the window and the command line (`paths::settings_file`).
//! Priority: command-line flags > the settings file > the defaults below. Flags never change the file.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(default)]
pub struct Folders {
    pub engine_dir: String,
    pub models_dir: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(default)]
pub struct Trace {
    /// auto | q8_0 | q4_k_m (auto: from the GPU's free memory, `plan.rs`)
    pub quant: String,
    /// exact (greedy) | drawing (temperature 0.3) | photo (0.6): Baidu's README advice
    pub preset: String,
    pub seed: u32,
    /// Baidu's cap
    pub max_new_tokens: u32,
    /// stop a trace stuck repeating (no token before it changes)
    pub loop_guard: bool,
    /// keep the model's 1024 square (grey bars included) instead of cropping to the image
    pub keep_canvas: bool,
    /// always write `<name>.raw.txt`, not only when the SVG is incomplete
    pub keep_raw: bool,
}
impl Default for Trace {
    fn default() -> Self {
        Trace {
            quant: "auto".into(),
            preset: "exact".into(),
            seed: 0,
            max_new_tokens: 30000,
            loop_guard: true,
            keep_canvas: false,
            keep_raw: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(default)]
pub struct Engine {
    /// stop llama-server (free VRAM and RAM) after this many idle minutes in the window
    pub idle_minutes: u32,
    /// KV cache type: auto | f16 | q8_0
    pub kv: String,
    /// flash attention for the decoder: auto | on | off
    pub flash_attn: String,
}
impl Default for Engine {
    fn default() -> Self {
        Engine { idle_minutes: 10, kv: "auto".into(), flash_attn: "auto".into() }
    }
}

/// Limn's own updates (`updater.rs`): nothing is fetched unless checked by hand or opted into.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(default)]
pub struct Updates {
    /// auto (this build's lane: dev for a preview build, release otherwise) | release | dev
    #[serde(alias = "channel")]
    pub lane: String,
    /// look for a newer Limn on GitHub when the window opens
    pub check_at_startup: bool,
    /// when that check finds one, download and check it so the restart is instant
    pub download_in_background: bool,
    /// after an update restart, open the page and the image that were open
    pub reopen_after_restart: bool,
}
impl Default for Updates {
    fn default() -> Self {
        Updates { lane: "auto".into(), check_at_startup: false, download_in_background: false, reopen_after_restart: true }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(default)]
pub struct Config {
    pub folders: Folders,
    pub trace: Trace,
    pub engine: Engine,
    pub updates: Updates,
}

impl Config {
    /// The saved settings (defaults where the file or a key is missing).
    pub fn load() -> Result<Config> {
        let path = crate::paths::settings_file();
        if !path.exists() {
            return Ok(Config::default());
        }
        let text = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
        toml::from_str(&text).with_context(|| format!("{} is not valid settings", path.display()))
    }

    pub fn save(&self) -> Result<()> {
        let path = crate::paths::settings_file();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, toml::to_string_pretty(self)?)?;
        std::fs::rename(&tmp, &path)?;
        Ok(())
    }

    /// `section.key = value` from the command line (`limn config set`).
    pub fn set(&mut self, key: &str, value: &str) -> Result<()> {
        if key == "updates.lane" || key == "updates.channel" {
            self.updates.lane = match value.trim().to_ascii_lowercase().as_str() {
                "auto" => "auto",
                "release" | "stable" => "release",
                "dev" | "beta" => "dev",
                _ => anyhow::bail!("updates.lane is auto, release or dev"),
            }
            .into();
            return Ok(());
        }
        let mut doc: toml::Table = toml::from_str(&toml::to_string(self)?)?;
        let (section, name) = key.split_once('.').context("use section.key, e.g. trace.preset")?;
        let table = doc.get_mut(section).and_then(|v| v.as_table_mut()).with_context(|| format!("no section [{section}]"))?;
        let old = table.get(name).with_context(|| format!("no key {key}"))?;
        let new = match old {
            toml::Value::Boolean(_) => toml::Value::Boolean(value.parse().context("true or false")?),
            toml::Value::Integer(_) => toml::Value::Integer(value.parse().context("a whole number")?),
            _ => toml::Value::String(value.into()),
        };
        table.insert(name.into(), new);
        *self = toml::from_str(&toml::to_string(&doc)?)?;
        Ok(())
    }
}

pub fn to_toml(cfg: &Config) -> Result<String> {
    Ok(toml::to_string_pretty(cfg)?)
}

/// The sampling settings of a preset (Baidu: greedy by default; 0-0.3 for diagrams, charts, CAD;
/// 0.5-0.8 for photos; sampling over the whole distribution, as `infer_vllm.py`: top_k 0, top_p 1).
pub fn sampling(preset: &str, seed: u32) -> serde_json::Value {
    let temperature = match preset {
        "drawing" => 0.3,
        "photo" => 0.6,
        _ => 0.0,
    };
    serde_json::json!({
        "temperature": temperature, "top_k": if temperature > 0.0 { 0 } else { 1 }, "top_p": 1.0,
        "min_p": 0.0, "repeat_penalty": 1.0, "seed": seed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_updates_lane_validates_values() {
        let mut cfg = Config::default();
        assert_eq!(cfg.updates.lane, "auto");
        cfg.set("updates.lane", "DEV").expect("dev allowed");
        assert_eq!(cfg.updates.lane, "dev");
        cfg.set("updates.lane", "release").expect("release allowed");
        assert_eq!(cfg.updates.lane, "release");
        cfg.set("updates.channel", "beta").expect("Sift's old name allowed");
        assert_eq!(cfg.updates.lane, "dev");
        cfg.set("updates.channel", "stable").expect("Sift's old name allowed");
        assert_eq!(cfg.updates.lane, "release");
        cfg.set("updates.lane", "auto").expect("auto allowed");
        assert_eq!(cfg.updates.lane, "auto");
        assert!(cfg.set("updates.lane", "nightly").is_err());
        cfg.set("updates.check_at_startup", "true").expect("a plain key");
        assert!(cfg.updates.check_at_startup);
    }
}
