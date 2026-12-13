//! Build script that embeds the compiled `DeviceNet` stack version string.
//!
//! Populates the `DEVICENET_STACK_VERSION` compile-time environment variable exposed by
//! `dn_stack_version()` from an explicit `DEVICENET_STACK_VERSION` override, or otherwise from
//! `CARGO_PKG_VERSION`, Git HEAD revision/dirty status, and enabled Cargo features, while emitting
//! `cargo:rerun-if-*` hints.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn sanitize_ascii(input: &str) -> String {
    input
        .bytes()
        .filter(|&b| b.is_ascii_graphic() || b == b' ')
        .map(char::from)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn find_git_dir(start: &Path) -> Option<PathBuf> {
    for dir in start.ancestors() {
        let dot_git = dir.join(".git");
        if dot_git.is_dir() {
            return Some(dot_git);
        }
        if dot_git.is_file()
            && let Ok(content) = fs::read_to_string(&dot_git)
            && let Some(rest) = content.trim().strip_prefix("gitdir:")
        {
            let target = Path::new(rest.trim());
            return Some(if target.is_absolute() {
                target.to_path_buf()
            } else {
                dir.join(target)
            });
        }
    }
    None
}

fn resolve_common_git_dir(git_dir: &Path) -> PathBuf {
    let commondir = git_dir.join("commondir");
    if let Ok(content) = fs::read_to_string(&commondir) {
        let rel = content.trim();
        if !rel.is_empty() {
            let target = Path::new(rel);
            return if target.is_absolute() {
                target.to_path_buf()
            } else {
                git_dir.join(target)
            };
        }
    }
    git_dir.to_path_buf()
}

fn emit_git_rerun_hints(git_dir: &Path) {
    let head = git_dir.join("HEAD");
    if !head.exists() {
        return;
    }
    println!("cargo:rerun-if-changed={}", head.display());
    let index = git_dir.join("index");
    if index.exists() {
        println!("cargo:rerun-if-changed={}", index.display());
    }
    let commondir_file = git_dir.join("commondir");
    if commondir_file.exists() {
        println!("cargo:rerun-if-changed={}", commondir_file.display());
    }
    let common_dir = resolve_common_git_dir(git_dir);
    if let Ok(content) = fs::read_to_string(&head)
        && let Some(ref_path) = content.trim().strip_prefix("ref:")
    {
        let ref_rel = ref_path.trim();
        let resolved = git_dir.join(ref_rel);
        if resolved.exists() {
            println!("cargo:rerun-if-changed={}", resolved.display());
        } else if common_dir != git_dir {
            let common_resolved = common_dir.join(ref_rel);
            if common_resolved.exists() {
                println!("cargo:rerun-if-changed={}", common_resolved.display());
            }
        }
        let packed = common_dir.join("packed-refs");
        if packed.exists() {
            println!("cargo:rerun-if-changed={}", packed.display());
        }
    }
}

fn git_short_sha_and_dirty(manifest_dir: &Path, git_dir: &Path) -> Option<(String, bool)> {
    let sha_from_cmd = Command::new("git")
        .args(["rev-parse", "--short=7", "HEAD"])
        .current_dir(manifest_dir)
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .map(|s| sanitize_ascii(&s))
        .filter(|s| !s.is_empty());

    let sha = sha_from_cmd.or_else(|| read_head_short_sha(git_dir))?;

    let dirty = Command::new("git")
        .args(["status", "--porcelain", "--untracked-files=no"])
        .current_dir(manifest_dir)
        .output()
        .ok()
        .filter(|out| out.status.success())
        .is_some_and(|out| !out.stdout.is_empty());

    Some((sha, dirty))
}

fn read_head_short_sha(git_dir: &Path) -> Option<String> {
    let head = fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let trimmed = head.trim();
    let full = if let Some(ref_path) = trimmed.strip_prefix("ref:") {
        let ref_rel = ref_path.trim();
        fs::read_to_string(git_dir.join(ref_rel))
            .or_else(|_| fs::read_to_string(resolve_common_git_dir(git_dir).join(ref_rel)))
            .ok()?
            .trim()
            .to_owned()
    } else {
        trimmed.to_owned()
    };
    let clean = sanitize_ascii(&full);
    if let Some(short) = clean.get(..7)
        && clean.bytes().all(|b| b.is_ascii_hexdigit())
    {
        Some(short.to_owned())
    } else {
        None
    }
}

fn collect_features() -> String {
    let mut features: Vec<String> = env::vars()
        .filter_map(|(key, _)| {
            let suffix = key.strip_prefix("CARGO_FEATURE_")?;
            let name = suffix.to_ascii_lowercase().replace('_', "-");
            (name != "default").then_some(name)
        })
        .collect();
    features.sort();
    features.dedup();

    // `device` is an internal umbrella feature implied by every concrete device/profile feature.
    let has_specific_device_feature = features
        .iter()
        .any(|f| !matches!(f.as_str(), "device" | "host"));
    if has_specific_device_feature {
        features.retain(|f| f != "device");
    }

    if features.is_empty() {
        "none".to_owned()
    } else {
        features.join(",")
    }
}

fn main() {
    println!("cargo:rerun-if-env-changed=DEVICENET_STACK_VERSION");

    if let Ok(override_val) = env::var("DEVICENET_STACK_VERSION") {
        let sanitized = sanitize_ascii(&override_val);
        if !sanitized.is_empty() {
            println!("cargo:rustc-env=DEVICENET_STACK_VERSION={sanitized}");
            return;
        }
    }

    let pkg_version = env::var("CARGO_PKG_VERSION").map_or_else(
        |_| "0.0.0".to_owned(),
        |v| {
            let s = sanitize_ascii(&v);
            if s.is_empty() { "0.0.0".to_owned() } else { s }
        },
    );
    let features = collect_features();

    let git_suffix = env::var_os("CARGO_MANIFEST_DIR")
        .map(PathBuf::from)
        .and_then(|manifest_dir| {
            if let Some(lockfile) = manifest_dir
                .ancestors()
                .map(|dir| dir.join("Cargo.lock"))
                .find(|path| path.is_file())
            {
                println!("cargo:rerun-if-changed={}", lockfile.display());
            }
            let git_dir = find_git_dir(&manifest_dir)?;
            emit_git_rerun_hints(&git_dir);
            let (sha, dirty) = git_short_sha_and_dirty(&manifest_dir, &git_dir)?;
            Some(if dirty {
                format!("+{sha}-dirty")
            } else {
                format!("+{sha}")
            })
        })
        .unwrap_or_default();

    let version = sanitize_ascii(&format!(
        "devicenet-rs {pkg_version}{git_suffix} ({features})"
    ));
    println!("cargo:rustc-env=DEVICENET_STACK_VERSION={version}");
}
