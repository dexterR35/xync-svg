//! Build provenance for `build_info.rs` (Sift's): the git commit, its time, the target triple and
//! the update lane, with no build dependency. The lane is `LIMN_BUILD_LANE` (release | dev) or,
//! without it, `dev` for a version with a pre-release part (`0.1.0-dev.1`) and `release` otherwise.

use std::path::Path;
use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (!s.is_empty()).then_some(s)
}

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        cc::Build::new().file("src/metal_memory.m").flag("-fobjc-arc").compile("xync_metal_memory");
        println!("cargo:rustc-link-lib=framework=Metal");
        println!("cargo:rustc-link-lib=framework=Foundation");
        println!("cargo:rustc-link-lib=objc");
        println!("cargo:rerun-if-changed=src/metal_memory.m");
    }
    println!("cargo:rerun-if-env-changed=GITHUB_SHA");
    println!("cargo:rerun-if-env-changed=LIMN_BUILD_LANE");

    let git_dir = Path::new("../../.git");
    let head = git_dir.join("HEAD");
    if head.is_file() {
        println!("cargo:rerun-if-changed={}", head.display());
        if let Ok(text) = std::fs::read_to_string(&head)
            && let Some(r) = text.trim().strip_prefix("ref:")
        {
            let ref_path = git_dir.join(r.trim());
            if ref_path.is_file() {
                println!("cargo:rerun-if-changed={}", ref_path.display());
            }
        }
    }

    let commit = std::env::var("GITHUB_SHA")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| git(&["rev-parse", "HEAD"]))
        .unwrap_or_else(|| "unknown".into());
    let commit_time = git(&["show", "-s", "--format=%ct", "HEAD"]).unwrap_or_else(|| "0".into());
    let target = std::env::var("TARGET").unwrap_or_else(|_| "unknown".into());
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let lane = std::env::var("LIMN_BUILD_LANE")
        .ok()
        .map(|s| match s.trim().to_ascii_lowercase().as_str() {
            "release" | "stable" => "release".to_string(),
            "dev" | "beta" => "dev".to_string(),
            _ => String::new(),
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| if version.contains('-') { "dev".into() } else { "release".into() });

    println!("cargo:rustc-env=LIMN_GIT_COMMIT={commit}");
    println!("cargo:rustc-env=LIMN_GIT_COMMIT_TIME={commit_time}");
    println!("cargo:rustc-env=LIMN_TARGET={target}");
    println!("cargo:rustc-env=LIMN_BUILD_LANE={lane}");
}
