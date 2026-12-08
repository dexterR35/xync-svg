//! What this build is (Sift's `build_info.rs`): version, git commit, target triple, update lane.
//! `build.rs` fills them in at compile time.

/// The workspace version (`0.1.0-dev.1`).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The full git commit, or `"unknown"` outside a git checkout.
pub const COMMIT: &str = env!("LIMN_GIT_COMMIT");

/// The target triple (`x86_64-pc-windows-msvc`).
pub const TARGET: &str = env!("LIMN_TARGET");

/// The update lane of this build: `"dev"` (a pre-release version) or `"release"`.
pub const LANE: &str = env!("LIMN_BUILD_LANE");

/// A debug build (a local development build).
pub const IS_DEV_BUILD: bool = cfg!(debug_assertions);

/// The first 7 characters of [`COMMIT`], or `"dev"` without git.
pub fn short_commit() -> &'static str {
    if COMMIT.is_empty() || COMMIT == "unknown" {
        return "dev";
    }
    let end = COMMIT.len().min(7);
    if COMMIT.is_char_boundary(end) { &COMMIT[..end] } else { COMMIT }
}

/// The commit's Unix time, or 0 without git.
pub fn commit_time() -> u64 {
    env!("LIMN_GIT_COMMIT_TIME").parse().unwrap_or(0)
}

/// The lane a setting means (`"auto"`, `"release"`, `"dev"`; Sift's old `"stable"` and `"beta"`
/// too): `"auto"` follows this build's lane.
pub fn effective_lane(configured: &str) -> &'static str {
    match configured.trim().to_ascii_lowercase().as_str() {
        "release" | "stable" => "release",
        "dev" | "beta" => "dev",
        _ => {
            if LANE == "release" {
                "release"
            } else {
                "dev"
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lane_resolution_defaults_to_build_lane() {
        assert_eq!(effective_lane("release"), "release");
        assert_eq!(effective_lane("stable"), "release");
        assert_eq!(effective_lane("DEV"), "dev");
        assert_eq!(effective_lane("beta"), "dev");
        assert_eq!(effective_lane("auto"), LANE);
        assert_eq!(effective_lane(""), LANE);
        assert!(!VERSION.is_empty());
        assert!(!short_commit().is_empty());
    }
}
