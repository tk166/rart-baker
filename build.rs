//! 给**本 crate 的**产物加 rpath。
//!
//! # 为什么 app 侧还要写一遍（`[踩过]`）
//!
//! `rart-core/build.rs` 已经给 `libarpack_bundle.dylib` / `libsuperlu.dylib` 加了
//! `-Wl,-rpath`，但 **`cargo:rustc-link-arg` 只在声明它的那个包里生效，不会传给下游**。
//! 而 `cargo:rustc-link-search` **会**传（它进的是 native-libs 元数据）。
//!
//! 表现：链接成功、一运行就 `dyld: Library not loaded ... (signal 6 SIGABRT)`，
//! 而且所有测试目标都挂——很容易被误判成"代码崩了"。
//!
//! ⇒ 任何链接 `rart-core` 的**可执行产物**都要自己加一次 rpath。

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-env-changed=RART_CORE_DIR");
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));

    // 找 `rart-core` 的源码树：环境变量优先，其次开发布局，最后 submodule 布局
    let core: Option<PathBuf> = std::env::var("RART_CORE_DIR").ok().map(PathBuf::from).or_else(|| {
        ["../261211-rart-core", "vendor/rart-core", "../rart-core"]
            .iter()
            .map(|c| manifest.join(c))
            .find(|p| p.join("Cargo.toml").exists())
    });

    let Some(core) = core else {
        println!("cargo:warning=找不到 rart-core 源码树（设 RART_CORE_DIR）；\
                  运行时可能因找不到 arpack/superlu 动态库而 SIGABRT");
        return;
    };

    let mut found = 0;
    for sub in ["arpack", "superlu"] {
        let dir = core.join("tools").join(sub).join("dist");
        if dir.exists() {
            println!("cargo:rustc-link-arg=-Wl,-rpath,{}", dir.display());
            found += 1;
        }
    }
    if found == 0 {
        println!("cargo:warning={}/tools/*/dist 都没找到（arpack/superlu 缺失 ⇒ 部分子命令会在启动时 SIGABRT）",
                 core.display());
    }
}
