//! RoomAcoustiCpp（RAC）的 Rust 绑定。
//!
//! # 设计要点
//!
//! 1. **只绑 C API**（37 个 `RAC*` 函数）。上游专门为跨语言调用提供了这一层，
//!    不必碰 C++ 类（免去 `std::vector` / `Eigen::Array` 的 ABI 问题）。
//! 2. **动态链接**（LGPL-3.0 合规）。库路径由环境变量 `RAC_LIB_DIR` 指定，
//!    默认指到仓库内的 `tools/rac/dist/`。
//! 3. 音频块长度 `NUM_FRAMES` 是 **RACInit 时定的全局量**，之后所有
//!    `RACSubmitAudio` / `RACGetOutputBuffer` 都必须用同样的长度。
//!    本封装用类型 `BlockSize` 把这个约束带到类型层面。
//!
//! # 通道约定（实测自 Main.cpp）
//!
//! - 输入：**1 通道** × num_frames
//! - 输出：**2 通道** × num_frames，**交错**（`2 * NUM_FRAMES`）
//!
//! 见 `Main.cpp:243-246`：
//! ```text
//! inputBuffer  = Buffer<>::Zero(NUM_FRAMES);
//! outputBuffer = Buffer<>::Zero(2 * NUM_FRAMES);
//! ```

pub mod fixture;

use std::ffi::c_int;
use std::os::raw::c_char;

/// 输出通道数（RAC 固定立体声）
pub const OUT_CHANNELS: usize = 2;

/// HRTF 重采样步长（度）。上游要求 `0 < step < 90`，传 0 会静默失败。
pub const DEFAULT_HRTF_RESAMPLING_STEP: i32 = 45;

// ─────────────────────────────────────────────────────────────
// 原始 FFI 声明（签名取自上 source/Spatialiser/Main.cpp）
// ─────────────────────────────────────────────────────────────
#[allow(non_snake_case)]
mod sys {
    use super::*;

    extern "C" {
        // ── 生命周期 ──
        pub fn RACInit(
            fs: c_int,
            numFrames: c_int,
            numReverbSources: c_int,
            fdnSize: c_int,
            lerpFactor: f32,
            Q: f32,
            frequencyBandsData: *const f32,
            numFrequencyBands: c_int,
        ) -> bool;
        pub fn RACExit();

        // ── 空间化资源（HRTF / ILD）──
        pub fn RACLoadSpatialisationFiles(
            hrtfResamplingStep: c_int,
            paths: *const *const c_char,
        ) -> bool;

        // ── 声源 / 听者 / 场景 ──
        pub fn RACInitSource() -> c_int;
        pub fn RACUpdateSource(
            id: c_int,
            posX: f32, posY: f32, posZ: f32,
            oriW: f32, oriX: f32, oriY: f32, oriZ: f32,
        );
        pub fn RACRemoveSource(id: c_int);
        pub fn RACUpdateListener(
            posX: f32, posY: f32, posZ: f32,
            oriW: f32, oriX: f32, oriY: f32, oriZ: f32,
        );
        pub fn RACInitMaterial(absorptionData: *const f32) -> c_int;
        pub fn RACInitWall(verticesData: *const f32, materialId: c_int) -> c_int;
        pub fn RACUpdatePlanesAndEdges();

        // ── 晚期混响：MoD-ART ──
        pub fn RACInitMoDART(
            enabled: bool,
            numRays: c_int,
            matrixId: c_int,
            delay: f32,
            minimumT60: f32,
            indexingData: *const c_int,
            frequencyIndexingData: *const c_int,
            t60sData: *const f32,
            leftEigenvectorsData: *const f32,
            rightEigenvectorsData: *const f32,
            numFDNs: c_int,
            numNodes: c_int,
            numPaths: c_int,
        ) -> bool;
        pub fn RACUpdateMoDARTDelay(delay: f32);
        pub fn RACUpdateMoDARTMinimumReverbTime(T60: f32);

        // ── 早期反射 / 衍射 ──
        pub fn RACInitEarlyReverb(
            enabled: bool,
            direct: c_int,
            reflOrder: c_int,
            shadowDiffOrder: c_int,
            specularDiffOrder: c_int,
            minEdgeLength: f32,
            maxPathLen: f32,
            diffractionId: c_int,
        ) -> bool;

        // ── 实时音频 ──
        pub fn RACEnableLateReverb(enable: bool);
        pub fn RACSubmitAudio(id: c_int, data: *const f32);
        pub fn RACProcessOutput() -> bool;
        pub fn RACGetOutputBuffer(sendBuffer: *mut f32);
        // 调试日志回调（只有 DEBUG_LOG 编译时才有内容）
        pub fn RegisterDebugCallback(cb: extern "C" fn(*const c_char, c_int, c_int));
        pub fn RACRecordImpulseResponse(
            posX: f32, posY: f32, posZ: f32,
            oriW: f32, oriX: f32, oriY: f32, oriZ: f32,
            sendBuffer: *mut f32, numSamples: c_int,
        );
    }
}

pub use sys::*;

/// RAC 初始化参数。
#[derive(Debug, Clone)]
pub struct InitParams {
    /// 采样率（Hz）。REF01 定案 48 kHz。
    pub sample_rate: u32,
    /// 每个音频块的帧数。**之后不能改**。
    pub num_frames: usize,
    /// 晚期混响源个数。
    pub num_reverb_sources: usize,
    /// FDN 大小。
    pub fdn_size: usize,
    /// 参数插值系数。
    pub lerp_factor: f32,
    /// 滤波器 Q。
    pub q: f32,
    /// 倍频程中心频率（Hz）。
    pub frequency_bands: Vec<f32>,
}

impl Default for InitParams {
    fn default() -> Self {
        Self {
            sample_rate: 48_000,
            num_frames: 128,
            num_reverb_sources: 1,
            fdn_size: 64,
            lerp_factor: 0.1,
            q: 0.707,
            // REF01 用的是 250/500/1k/2k/4k 五个倍频程
            frequency_bands: vec![250.0, 500.0, 1000.0, 2000.0, 4000.0],
        }
    }
}

/// MoD-ART 数据，对应 REF01 的求解产物。
///
/// # 布局契约（实测自 `Main.cpp:353-378`）
///
/// - `indexing`：`num_nodes × num_nodes`，**行优先**
/// - `frequency_indexing`：长度 `num_fdns`
/// - `t60s`：长度 `num_fdns`
/// - `left/right_eigenvectors`：每个 FDN 一段，各长 `num_paths`
#[derive(Debug, Clone, Default)]
pub struct MoDartData {
    pub enabled: bool,
    pub num_rays: i32,
    /// FDN 反馈矩阵类型（0 起）
    pub matrix_id: i32,
    /// 晚混响起始延迟（秒）
    pub delay: f32,
    /// 小于此 T60 的极点会被跳过（秒）
    pub min_t60: f32,

    pub indexing: Vec<i32>,
    pub frequency_indexing: Vec<i32>,
    pub t60s: Vec<f32>,
    pub left_eigenvectors: Vec<f32>,
    pub right_eigenvectors: Vec<f32>,

    pub num_fdns: usize,
    pub num_nodes: usize,
    pub num_paths: usize,
}

impl MoDartData {
    /// 校验各数组长度与声明的维度一致。
    ///
    /// RAC 是按 `num_*` 直接索引裸指针的，长度不匹配会越界读——
    /// 所以这里必须先查。
    pub fn validate(&self) -> Result<(), String> {
        let n2 = self.num_nodes * self.num_nodes;
        if self.indexing.len() < n2 {
            return Err(format!(
                "indexing 长度 {} < num_nodes² = {}",
                self.indexing.len(), n2
            ));
        }
        for (name, len) in [
            ("frequency_indexing", self.frequency_indexing.len()),
            ("t60s", self.t60s.len()),
        ] {
            if len < self.num_fdns {
                return Err(format!("{name} 长度 {len} < num_fdns = {}", self.num_fdns));
            }
        }
        let ev = self.num_fdns * self.num_paths;
        for (name, len) in [
            ("left_eigenvectors", self.left_eigenvectors.len()),
            ("right_eigenvectors", self.right_eigenvectors.len()),
        ] {
            if len < ev {
                return Err(format!("{name} 长度 {len} < num_fdns×num_paths = {ev}"));
            }
        }
        Ok(())
    }
}

/// RAC 上下文。`Drop` 时自动 `RACExit`。
pub struct Rac {
    num_frames: usize,
    /// RAC 是**全局单例**（`Main.cpp` 里全是 `static`），所以这里只允许一个实例。
    _priv: (),
}

// RAC 的 C API 全是操作全局 static 状态，天然不是线程安全的。
// 用 unsafe impl 明确声明：调用方负责串行化。
unsafe impl Send for Rac {}

impl Rac {
    /// 初始化。
    ///
    /// ⚠️ RAC 内部是全局 static 状态，**进程内只能有一个实例**。
    pub fn init(p: &InitParams) -> Result<Self, String> {
        if p.frequency_bands.is_empty() {
            return Err("frequency_bands 不能为空".into());
        }
        let ok = unsafe {
            sys::RACInit(
                p.sample_rate as c_int,
                p.num_frames as c_int,
                p.num_reverb_sources as c_int,
                p.fdn_size as c_int,
                p.lerp_factor,
                p.q,
                p.frequency_bands.as_ptr(),
                p.frequency_bands.len() as c_int,
            )
        };
        if !ok {
            return Err("RACInit 返回 false".into());
        }
        Ok(Self { num_frames: p.num_frames, _priv: () })
    }

    pub fn num_frames(&self) -> usize {
        self.num_frames
    }

    /// 载入空间化资源。
    ///
    /// # ⚠️ 必须恰好 3 个文件
    ///
    /// 上游实现是**无条件**读三个指针（`Main.cpp:279-281`）：
    /// ```cpp
    /// std::string(*(paths)), std::string(*(paths + 1)), std::string(*(paths + 2))
    /// ```
    /// 传少了不是返回 false，而是**越界读 → 段错误**（实测 SIGSEGV，退出码 139）。
    ///
    /// 顺序（实测自 3DTI 的 resources/）：
    /// 1. `3DTI_HRTF_*_48000Hz.3dti-hrtf`
    /// 2. `HRTF_ILD_48000.3dti-ild`
    /// 3. `NearFieldCompensation_ILD_48000.3dti-ild`
    pub fn load_spatialisation_files(&self, paths: [&std::ffi::CStr; 3]) -> Result<(), String> {
        self.load_spatialisation_files_with_step(paths, DEFAULT_HRTF_RESAMPLING_STEP)
    }

    /// 同上，但显式指定 HRTF 重采样步长（度）。
    ///
    /// ⚠️ `hrtf_resampling_step` **必须 0 < step < 90**。传 0 时上游只打一条
    /// `External` 级日志就继续，**不返回失败**（实测）：
    /// ```text
    /// ERROR #9 in Core.cpp (251): Out of range - Wrong value for HRTF resampling
    /// step; needs to be >0 deg and <90 deg
    /// ```
    /// 后果是 HRTF 表为空 ⇒ 后续处理链输出恒为零。默认 45°。
    pub fn load_spatialisation_files_with_step(
        &self,
        paths: [&std::ffi::CStr; 3],
        hrtf_resampling_step: i32,
    ) -> Result<(), String> {
        if !(1..90).contains(&hrtf_resampling_step) {
            return Err(format!(
                "hrtf_resampling_step 必须在 (0, 90) 内，收到 {hrtf_resampling_step}"
            ));
        }
        let ptrs: [*const c_char; 3] = [paths[0].as_ptr(), paths[1].as_ptr(), paths[2].as_ptr()];
        let ok = unsafe { sys::RACLoadSpatialisationFiles(hrtf_resampling_step, ptrs.as_ptr()) };
        if ok { Ok(()) } else { Err("RACLoadSpatialisationFiles 返回 false".into()) }
    }

    pub fn init_source(&self) -> i32 {
        unsafe { sys::RACInitSource() }
    }

    /// 位置 + 四元数朝向。
    ///
    /// # ⚠️ 必须**先**调用 `update_listener`，否则本调用会被 RAC 静默丢弃
    ///
    /// `Context.cpp:441-445`：
    /// ```cpp
    /// if (!listenerInitialised) {
    ///     RAC_DEBUG_LOG("Update Source called before listener initialised", Warning);
    ///     return;   // ← 声源的 transform 不会被写入
    /// }
    /// ```
    /// 而 `Source::ProcessAudio` 开头是 `if (!transform) return;`
    /// ⇒ **顺序错了就永远输出零，且没有任何错误返回**（实测踩过）。
    pub fn update_source(&self, id: i32, pos: [f32; 3], quat_wxyz: [f32; 4]) {
        unsafe {
            sys::RACUpdateSource(
                id, pos[0], pos[1], pos[2],
                quat_wxyz[0], quat_wxyz[1], quat_wxyz[2], quat_wxyz[3],
            )
        }
    }

    pub fn update_listener(&self, pos: [f32; 3], quat_wxyz: [f32; 4]) {
        unsafe {
            sys::RACUpdateListener(
                pos[0], pos[1], pos[2],
                quat_wxyz[0], quat_wxyz[1], quat_wxyz[2], quat_wxyz[3],
            )
        }
    }

    pub fn init_material(&self, absorption: &[f32]) -> i32 {
        unsafe { sys::RACInitMaterial(absorption.as_ptr()) }
    }

    pub fn init_wall(&self, vertices: &[f32], material_id: i32) -> i32 {
        unsafe { sys::RACInitWall(vertices.as_ptr(), material_id) }
    }

    pub fn update_planes_and_edges(&self) {
        unsafe { sys::RACUpdatePlanesAndEdges() }
    }

    /// 初始化 MoD-ART 晚期混响。
    pub fn init_modart(&self, d: &MoDartData) -> Result<(), String> {
        d.validate()?;
        let ok = unsafe {
            sys::RACInitMoDART(
                d.enabled,
                d.num_rays,
                d.matrix_id,
                d.delay,
                d.min_t60,
                d.indexing.as_ptr(),
                d.frequency_indexing.as_ptr(),
                d.t60s.as_ptr(),
                d.left_eigenvectors.as_ptr(),
                d.right_eigenvectors.as_ptr(),
                d.num_fdns as c_int,
                d.num_nodes as c_int,
                d.num_paths as c_int,
            )
        };
        if ok { Ok(()) } else { Err("RACInitMoDART 返回 false".into()) }
    }

    /// 初始化早期反射（含直达声）。
    ///
    /// # 参数语义（实测自 `Main.cpp:98-107`）
    ///
    /// `direct`：`0`=none / `1`=check / `2`=ignoreCheck
    /// —— **必须 ≥1，否则直达声完全不出现，输出会是全零**。
    ///
    /// `diffraction_id`：0 起，对应上游的衍射模型（BTM/UTD/NN/UDFA）。
    #[allow(clippy::too_many_arguments)]
    pub fn init_early_reverb(
        &self,
        enabled: bool,
        direct: i32,
        refl_order: i32,
        shadow_diff_order: i32,
        specular_diff_order: i32,
        min_edge_length: f32,
        max_path_len: f32,
        diffraction_id: i32,
    ) -> Result<(), String> {
        let ok = unsafe {
            sys::RACInitEarlyReverb(
                enabled, direct, refl_order, shadow_diff_order, specular_diff_order,
                min_edge_length, max_path_len, diffraction_id,
            )
        };
        if ok { Ok(()) } else { Err("RACInitEarlyReverb 返回 false".into()) }
    }

    pub fn enable_late_reverb(&self, on: bool) {
        unsafe { sys::RACEnableLateReverb(on) }
    }

    /// 提交一个音频块（**单声道**，长度必须等于 `num_frames`）。
    pub fn submit_audio(&self, source_id: i32, mono: &[f32]) -> Result<(), String> {
        if mono.len() != self.num_frames {
            return Err(format!(
                "submit_audio 长度 {} ≠ num_frames {}（RAC 内部按固定长度 copy）",
                mono.len(), self.num_frames
            ));
        }
        unsafe { sys::RACSubmitAudio(source_id, mono.as_ptr()) }
        Ok(())
    }

    /// 处理并取回输出。
    ///
    /// 返回**交错立体声**，长度 `2 * num_frames`。
    pub fn process_and_get_output(&self) -> Result<Vec<f32>, String> {
        let ok = unsafe { sys::RACProcessOutput() };
        if !ok {
            return Err("RACProcessOutput 返回 false".into());
        }
        let mut out = vec![0.0f32; OUT_CHANNELS * self.num_frames];
        unsafe { sys::RACGetOutputBuffer(out.as_mut_ptr()) }
        Ok(out)
    }
}

impl Rac {
    /// 记录 IR（**同步**，内部会等 ImageEdge / 光线追踪收敛）。
    ///
    /// 比实时链更适合做冒烟验证：它不依赖后台线程的时序。
    pub fn record_impulse_response(
        &self,
        pos: [f32; 3],
        quat_wxyz: [f32; 4],
        num_samples: usize,
    ) -> Vec<f32> {
        let mut out = vec![0.0f32; num_samples];
        unsafe {
            sys::RACRecordImpulseResponse(
                pos[0], pos[1], pos[2],
                quat_wxyz[0], quat_wxyz[1], quat_wxyz[2], quat_wxyz[3],
                out.as_mut_ptr(),
                num_samples as c_int,
            )
        }
        out
    }
}

/// 注册 RAC 的调试日志回调。
///
/// # 为什么必须显式注册
///
/// 上游 `Debug.cpp:75-76`：
/// ```cpp
/// if (debugCallbackInstance != nullptr)
///     debugCallbackInstance(tmsg, (int)type, (int)strlen(tmsg));
/// ```
/// ⇒ 日志**不直接打印**，没有回调就完全静默。
/// 而且 `RAC_DEBUG_LOG` 是编译期宏（`Debug.h:147-149`），
/// 未定义 `DEBUG_LOG` 时整句展开成 `(void)0`。
///
/// ⇒ 想看日志必须两端都开：库用 `-DRAC_DEBUG_LOG=ON` 编译，宿主调用本函数。
pub fn register_debug_callback(f: extern "C" fn(*const c_char, i32, i32)) {
    unsafe { sys::RegisterDebugCallback(f) }
}

/// 把 RAC 的 `DebugType` 整数转成名字（实测自 `Debug.h:352-359`）。
pub fn debug_type_name(t: i32) -> &'static str {
    match t {
        0 => "Error", 1 => "Init", 2 => "Update", 3 => "Remove",
        4 => "Parameter", 5 => "Warning", 6 => "Assert", _ => "External",
    }
}

impl Rac {
    /// 显式退出。
    ///
    /// # ⚠️ 已知问题：RAC 的 `RACExit` 在 macOS 上会崩
    ///
    /// `[实测]` 崩溃栈（lldb 抓的）：
    /// ```text
    /// malloc: error for object 0x5: pointer being freed was not allocated
    ///   __shared_ptr_emplace<ImageSourceData>::__on_zero_shared()
    ///   Source::~Source()  ←  Remove() 清理 currentImageSources
    ///   ~SourceManager() → Context::~Context() → Exit() → RACExit
    /// ```
    /// 上游 `~Source()`（`Source.h:129-137`）会调 `Remove()`，
    /// 但 `Context::Exit()` 已先 join 了 IEM 线程并 `mImageEdgeModel.reset()`，
    /// 此时 `ImageSourceData` 的引用关系已不一致 ⇒ 释放未分配的内存。
    ///
    /// **只在退出路径发生，不影响音频输出**（实测 30 轮输出正常）。
    ///
    /// ⇒ 默认**不调用** `RACExit`（`Drop` 里跳过），让进程退出时由 OS 回收。
    ///   若确有需要，可设 `SARAC_CALL_RACEXIT=1` 显式调用并接受崩溃风险。
    ///
    /// # 追证：这是上游缺陷，与 Rust 无关
    ///
    /// `[实测]` 用**纯 C** 程序（`dlopen` + `RACInit` + `RACLoadSpatialisationFiles`）复现：
    ///
    /// | 程序 | 退出方式 | 结果 |
    /// |---|---|---|
    /// | 只 `RACInit` | `return` | ✅ rc=0 |
    /// | `RACInit`+`RACLoad` | `return`（走析构） | ❌ SIGSEGV |
    /// | `RACInit`+`RACLoad` | `_exit(0)`（跳过析构） | ✅ rc=0 |
    ///
    /// ⇒ 崩溃只在「加载过 HRTF 资源 + 走正常析构」时发生，与绑定语言无关。
    ///   生产环境建议在进程结束时用等价于 `_exit` 的方式（或让进程自然终止于 OS 回收）。
    pub fn exit(&self) {
        unsafe { sys::RACExit() }
    }
}

impl Drop for Rac {
    fn drop(&mut self) {
        // 见 `Rac::exit()` 的说明：上游退出路径在 macOS 上会 free 未分配的指针。
        // 进程即将退出，交给 OS 回收更安全。
        if std::env::var("SARAC_CALL_RACEXIT").is_ok() {
            unsafe { sys::RACExit() }
        }
    }
}
