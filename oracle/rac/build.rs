//! RAC oracle 的构建脚本。
//!
//! 两件事，都是"下游必须自己做"的（`[踩过]` `rart-core` 的 link-arg 不会传下来）：
//! 1. 链 `libRoomAcoustiCpp.dylib`（LGPL，动态链接，可替换）
//! 2. 给 arpack / superlu / rac 三个目录加 **rpath**（否则运行时 SIGABRT）

use std::path::PathBuf;

fn main() {
    // RAC 动态库：环境变量优先，其次按工作区相对路径查找（零个人绝对路径硬编码）
    let rac = std::env::var("RAC_LIB_DIR").map(PathBuf::from).unwrap_or_else(|_| {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../261204-space-audio/studio/tools/rac/dist")
    });
    println!("cargo:rerun-if-env-changed=RAC_LIB_DIR");
    println!("cargo:rerun-if-env-changed=RART_CORE_DIR");
    if !rac.join("libRoomAcoustiCpp.dylib").exists() {
        println!("cargo:warning=找不到 {}（设 RAC_LIB_DIR）", rac.display());
    } else {
        println!("cargo:rustc-link-search=native={}", rac.display());
        println!("cargo:rustc-link-lib=dylib=RoomAcoustiCpp");
        println!("cargo:rustc-link-arg=-Wl,-rpath,{}", rac.display());
    }

    // rart-core 的 arpack / superlu
    let core = std::env::var("RART_CORE_DIR").map(PathBuf::from).unwrap_or_else(|_| {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../261211-rart-core")
    });
    for sub in ["arpack", "superlu"] {
        let d = core.join("tools").join(sub).join("dist");
        if d.exists() { println!("cargo:rustc-link-arg=-Wl,-rpath,{}", d.display()) }
        else { println!("cargo:warning=缺 {}", d.display()) }
    }
}
