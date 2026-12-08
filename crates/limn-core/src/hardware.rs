use crate::{engine, meters, paths, plan, server};
use anyhow::{Context, Result, bail};
use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct Device {
    pub label: String,
    pub free_gib: Option<f64>,
    pub uuid: Option<String>,
    pub targets: Vec<engine::Target>,
    pub awaiting_gpu_build: bool,
}

impl Device {
    pub fn cpu(&self) -> bool {
        self.targets.is_empty()
    }

    fn host(reason: &str) -> Self {
        Self {
            label: format!("CPU · {reason}"),
            free_gib: meters::available_ram_gib(),
            uuid: None,
            targets: vec![],
            awaiting_gpu_build: false,
        }
    }

    pub fn detect() -> Self {
        if std::env::var("XYNC_SVG_BACKEND").as_deref() == Ok("cpu") {
            return Self::host("selected manually");
        }
        #[cfg(target_os = "macos")]
        {
            if cfg!(target_arch = "aarch64") {
                if let Some(free_gib) = plan::metal_budget_gib() {
                    if free_gib < 4.0 {
                        return Self::host("low Metal memory budget");
                    }
                    return Self {
                        label: "Apple Silicon · Metal".into(),
                        free_gib: Some(free_gib),
                        uuid: None,
                        awaiting_gpu_build: false,
                        targets: vec![engine::Target {
                            backend: "metal".into(),
                            label: "Apple Silicon (Metal)".into(),
                        }],
                    };
                }
            }
            Self::host("Metal acceleration unavailable")
        }
        #[cfg(not(target_os = "macos"))]
        {
            let Some(driver) = engine::driver_cuda() else {
                return Self::host("NVIDIA driver unavailable");
            };
            if driver < (12, 0) {
                return Self::host("NVIDIA driver supports CUDA earlier than 12");
            }
            let inventory = engine::smi(&[
                "--query-gpu=index,uuid,compute_cap,memory.free,name",
                "--format=csv,noheader,nounits",
            ]);
            let visible = std::env::var("CUDA_VISIBLE_DEVICES").ok();
            inventory
                .and_then(|rows| select_cuda(&rows, driver, visible.as_deref()))
                .unwrap_or_else(|| Self::host("no visible compatible NVIDIA GPU with 4 GiB free"))
        }
    }

    pub fn for_trace() -> Self {
        let candidate = Self::detect();
        if !candidate.cpu()
            && candidate
                .build()
                .and_then(|path| engine::start_check(&path))
                .is_err()
        {
            let mut device = Self::host(&format!(
                "install the matching engine to enable {}",
                candidate.label
            ));
            device.awaiting_gpu_build = true;
            return device;
        }
        candidate
    }

    pub fn build(&self) -> Result<PathBuf> {
        if self.cpu() {
            #[cfg(target_arch = "x86_64")]
            if !(std::is_x86_feature_detected!("avx2")
                && std::is_x86_feature_detected!("fma")
                && std::is_x86_feature_detected!("f16c")
                && std::is_x86_feature_detected!("bmi2"))
            {
                bail!("The bundled x64 CPU engine requires AVX2, FMA, F16C and BMI2.");
            }
            let adjacent = std::env::current_exe()?.with_file_name("cpu-engine");
            let dir = if server::server_exe(&adjacent).is_file() {
                adjacent
            } else {
                paths::catalog_dir()
                    .parent()
                    .context("missing application resources")?
                    .join("cpu-engine")
            };
            if !server::server_exe(&dir).is_file() {
                bail!("The bundled CPU engine is missing. Reinstall xync-svg.");
            }
            return Ok(dir);
        }
        let dir = engine::current(&paths::engine_dir()?)?;
        let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if name.starts_with(engine::TAG_PREFIX)
            && !self
                .targets
                .iter()
                .any(|t| name.ends_with(&format!("-{}", t.backend)))
        {
            bail!(
                "The active engine does not match {}. Install the recommended build on the Engine page.",
                self.label
            );
        }
        Ok(dir)
    }

    pub fn trace_plan(
        &self,
        quant: &str,
        kv: &str,
        available: &[String],
        limit: u32,
    ) -> Result<plan::Plan> {
        let p = self.plan(quant, kv, available, limit);
        let free = self
            .free_gib
            .context("Could not measure the memory available for tracing.")?;
        if free < p.needed_gib {
            bail!(
                "{} has {free:.1} GiB available. This model needs at least {:.1} GiB. Free memory or select a smaller decoder.",
                self.label,
                p.needed_gib
            );
        }
        Ok(p)
    }

    pub fn plan(&self, quant: &str, kv: &str, available: &[String], limit: u32) -> plan::Plan {
        // CPU inference uses the host's available RAM and the standard f16 cache.
        plan::plan(
            self.free_gib,
            quant,
            if self.cpu() { "f16" } else { kv },
            available,
            limit,
        )
    }
}

#[cfg(any(not(target_os = "macos"), test))]
fn select_cuda(rows: &str, driver: (u32, u32), visible: Option<&str>) -> Option<Device> {
    rows.lines()
        .filter_map(|row| {
            let mut fields = row.splitn(5, ',').map(str::trim);
            let (index, uuid, cc, memory, name) = (
                fields.next()?,
                fields.next()?,
                fields.next()?,
                fields.next()?,
                fields.next()?,
            );
            if !uuid.starts_with("GPU-")
                || visible.is_some_and(|v| {
                    !v.split(',').map(str::trim).any(|s| {
                        s == index || (s.starts_with("GPU-") && s.len() > 4 && uuid.starts_with(s))
                    })
                })
            {
                return None;
            }
            let (major, minor) = cc.split_once('.')?;
            let cc = major
                .parse::<u32>()
                .ok()?
                .checked_mul(10)?
                .checked_add(minor.parse().ok()?)?;
            let free = memory.parse::<u64>().ok()?;
            let targets = engine::cuda_targets(driver, cc).ok()?;
            if free < 4096 {
                return None;
            }
            Some((
                free,
                Device {
                    targets,
                    label: format!("{name} · CUDA"),
                    free_gib: Some(free as f64 / 1024.0),
                    uuid: Some(uuid.into()),
                    awaiting_gpu_build: false,
                },
            ))
        })
        .max_by_key(|(free, _)| *free)
        .map(|(_, d)| d)
}

#[cfg(test)]
mod tests {
    use super::*;
    const ROWS: &str =
        "0, GPU-aaa, 3.5, 20000, old\n1, GPU-bbb, 8.6, 7500, RTX A\n2, GPU-ccc, 6.1, 9500, GTX B";
    #[test]
    fn device_memory_and_family_belong_to_same_visible_card() {
        let d = select_cuda(ROWS, (13, 5), None).unwrap();
        assert_eq!(d.uuid.as_deref(), Some("GPU-ccc"));
        assert_eq!(d.targets[0].backend, "cuda-12.9-pascal");
        assert_eq!(d.free_gib, Some(9500.0 / 1024.0));
        assert_eq!(
            select_cuda(ROWS, (13, 5), Some("1"))
                .unwrap()
                .uuid
                .as_deref(),
            Some("GPU-bbb")
        );
        for mask in ["-1", "", "0"] {
            assert!(select_cuda(ROWS, (13, 5), Some(mask)).is_none());
        }
        assert!(select_cuda("0, GPU-a, 8.6, 1024, RTX", (12, 9), None).is_none());
    }
}
