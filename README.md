# rart-baker

> 📄 **文档不放在本仓**：架构、验收标准、排查记录统一在
> `/Users/tkalpha/prj/261204-space-audio/doc/`（demo 工程）。
> 本仓只放干净的代码；临时产物/数据集在 `/Users/tkalpha/prj/261208-sa-temp/`。

**RART Baker** —— 空间音频**离线烘焙**：几何预处理 → ART → MoD-ART → 指标报告 → `.sabundle`。

架构见 `rart-core/doc/PLAN21_全链路架构_RART_Core_Baker_SpatialAudio.md`。

## 现状（M2 骨架）

| 能力 | 状态 |
|---|---|
| 老 CLI 的 16 个子命令（`inspect` / `repair` / `art` / `modart` / `bake` / `verify` / `early` …）| ✅ **整块移植复用**（`src/legacy.rs`，零逻辑改动）|
| **产物门禁** `gate` | ✅ 新增，7 条判据（`pipeline.rs`）|
| **指标报告** `report` | ✅ 新增，ISO 3382-1 主体（`report.rs`）|
| 建模 GUI / 3D 预览 | ❌ 未做（`PLAN21 §3.2`，M4）|
| 一键流水线（`cmd_*` 拆成 `pipeline` 步骤）| ❌ 待做（现在是整块 CLI）|

## 用法

```bash
rart-baker stages                     # 打印流水线 8 个阶段
rart-baker --help                     # 老 CLI 的 16 个子命令
rart-baker gate   <bundle_dir>        # 出库前门禁（7 条判据）
rart-baker report <bundle_dir>        # 指标报告 → 同时写 <bundle_dir>/report.json
rart-baker report <bundle_dir> --ir ir.json --fs 48000   # 用实测 IR 算全套指标
```

## 两道门（新增的、可被 GUI/CI 直接调用的库函数）

```rust
use rart_baker::{check_bundle, BakeReport};

let b = rart_core::bundle::Bundle::read(dir)?;
let v = check_bundle(&b);           // 7 条判据，Errors / Warnings 分开
assert!(v.ok());

let rep = BakeReport::from_ir(&ir, 48000.0, &rart_baker::DEFAULT_BANDS_HZ);
```

| 判据 | 级别 | 为什么 |
|---|---|---|
| `poles-on-unit-circle` | **Error** | `\|λ\|≥1 ⟺ T60≤0` ⇒ 能量不灭 |
| `eigenvector-shape` | **Error** | RAC 按下标取值，不等长是**静默算错** |
| `coefficients-in-range` | **Error** | α / s 必须在 [0,1] |
| `material-index` | **Error** | 逐面材质下标越界 |
| `format-major` | **Error** | 产物 major 不符直接拒 |
| `normals-inward` | ⚠️ Warn | 判定用"指向质心投票"，**非凸房间会误判** |
| `mesh-closed` | ⚠️ Warn | 开放边会漏能量，但薄壳模型是合法用法 |

## 构建注意

⚠️ `build.rs` 必须给本 crate 的产物加 **rpath**。原因：`rart-core` 给 `libarpack_bundle.dylib` /
`libsuperlu.dylib` 加的 `-Wl,-rpath` **不会传给下游**（`rustc-link-arg` 是包内的，`rustc-link-search` 才传播）。
不写就会「链接成功、一运行 `dyld: Library not loaded` → SIGABRT」。

找不到 `rart-core` 源码树时可用 `RART_CORE_DIR` 指定。

## 依赖关系

```
rart-baker → rart-core（现在是 path 依赖；等 core 有远端后改 submodule + tag）
```

## 许可证（License）

本项目采用 **GNU General Public License v3.0 or later (`GPL-3.0-or-later`)** 强传染性开源协议发布，详见 [LICENSE](LICENSE)。任何分发或基于本项目的衍生作品均须遵循 GPL-3.0 条款公开相应源代码。
