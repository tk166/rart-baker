//! 给本 crate 的可执行产物配置 rpath，并在编译期注入 `rart-baker` 与 `rart-core` 的 git SHA。
//!
//! # 为什么 app 侧还要加一次 rpath
//!
//! `rart-core/build.rs` 给 `libarpack_bundle.dylib` / `libsuperlu.dylib` 声明了 `-Wl,-rpath`，
//! 但 `cargo:rustc-link-arg` 不会从库依赖传递到下游二进制 crate，所以可执行包需要按同一优先级
//! （`ARPACK_LIB_DIR` / `SUPERLU_LIB_DIR` > `RART_CORE_DIR` > 相对开发布局）补齐 rpath。

use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=RART_CORE_DIR");
    println!("cargo:rerun-if-env-changed=ARPACK_LIB_DIR");
    println!("cargo:rerun-if-env-changed=SUPERLU_LIB_DIR");

    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let core: Option<PathBuf> = std::env::var("RART_CORE_DIR").ok().map(PathBuf::from).or_else(|| {
        ["../261211-rart-core", "vendor/rart-core", "../rart-core"]
            .iter()
            .map(|c| manifest.join(c))
            .find(|p| p.join("Cargo.toml").exists())
    });

    // 编译期注入双仓 git SHA（供 provenance.rs 溯源，避免运行时受 CWD 影响）
    let baker_sha = git_sha(&manifest);
    println!("cargo:rustc-env=RART_BAKER_GIT_SHA={baker_sha}");
    if let Some(ref c) = core {
        let core_sha = git_sha(c);
        println!("cargo:rustc-env=RART_CORE_GIT_SHA={core_sha}");
    } else {
        println!("cargo:rustc-env=RART_CORE_GIT_SHA=unknown");
    }

    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "macos" {
        panic!(
            "rart-baker 当前短期锁定 macOS（依赖 rart-core/native-solvers 的 Accelerate 与 macOS dylib），\
             不支持目标平台 `{target_os}`。"
        );
    }

    let arpack_dir = std::env::var("ARPACK_LIB_DIR")
        .ok()
        .map(PathBuf::from)
        .or_else(|| core.as_ref().map(|c| c.join("tools/arpack/dist")));
    let superlu_dir = std::env::var("SUPERLU_LIB_DIR")
        .ok()
        .map(PathBuf::from)
        .or_else(|| core.as_ref().map(|c| c.join("tools/superlu/dist")));

    let mut found = 0usize;
    for (label, opt_dir) in [("arpack", arpack_dir), ("superlu", superlu_dir)] {
        if let Some(dir) = opt_dir {
            if dir.exists() {
                println!("cargo:rustc-link-arg=-Wl,-rpath,{}", dir.display());
                found += 1;
            } else {
                println!("cargo:warning={label} 动态库目录不存在：{}", dir.display());
            }
        }
    }
    if found == 0 {
        println!(
            "cargo:warning=未找到 arpack/superlu 动态库目录（可设 ARPACK_LIB_DIR / SUPERLU_LIB_DIR / RART_CORE_DIR）"
        );
    }
}

fn git_sha(repo: &Path) -> String {
    let head = repo.join(".git/HEAD");
    if head.exists() {
        println!("cargo:rerun-if-changed={}", head.display());
        if let Ok(content) = std::fs::read_to_string(&head) {
            if let Some(ref_path) = content.trim().strip_prefix("ref: ") {
                let ref_file = repo.join(".git").join(ref_path);
                if ref_file.exists() {
                    println!("cargo:rerun-if-changed={}", ref_file.display());
                }
            }
        }
    }
    let out = Command::new("git")
        .args(["rev-parse", "--short=12", "HEAD"])
        .current_dir(repo)
        .output()
        .ok();
    let base = out
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_string());
    let dirty = Command::new("git")
        .args(["status", "--porcelain"])
        .current_dir(repo)
        .output()
        .ok()
        .map(|o| o.status.success() && !o.stdout.is_empty())
        .unwrap_or(false);
    if dirty && base != "unknown" {
        format!("{base}-dirty")
    } else {
        base
    }
}
