//! **网格文件读取（预检侧）**：`OBJ` / `GLB` / `glTF 2.0` → 三角汤。
//!
//! # 为什么 `rart-baker` 自己读 GLB
//!
//! 预检要回答的是"**用户导入的这份文件**是否可算"（`PLAN22_6 Phase 3B §3.1`）。
//! `rart-ar` 导入 GLB 用的是 `gltf` crate（它的 `Cargo.lock` 里本来就有），
//! 而 `rart-baker` 的生产依赖表**故意只有 `rart-core` + `serde`**（不拉渲染/图形栈）。
//! 为了一次预检引入整套 glTF 依赖并不划算，所以这里只实现**读预检所需的子集**：
//!
//! | 支持 | 不支持（明确报错，不静默出错） |
//! |---|---|
//! | GLB 容器（JSON + BIN 块）、glTF 2.0 JSON | Draco / meshopt 压缩、KHR 扩展 |
//! | `meshes[].primitives[]` 的 `POSITION` + `indices` | 非 `TRIANGLES`(mode 4) 的图元 |
//! | 节点层级 `matrix` / `TRS`（位置预检必须带上变换）| 蒙皮动画、目标形态 |
//! | `data:` base64 内嵌 buffer 与外部 `.bin` | 稀疏 accessor |
//!
//! ⚠️ 烘焙（`.sabundle`）**只吃 raves 命名的 OBJ**（`usemtl Patch_<k>_Mat_<name>`）：
//! GLB 没有"patch / 声学材质"语义，必须先经 `rart-ar` 的面材质绘制再导出 OBJ。

use std::path::{Path, PathBuf};

/// 三角汤（预检用）：顶点 + 三角形下标。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TriMesh {
    pub verts: Vec<[f64; 3]>,
    pub tris: Vec<[usize; 3]>,
}

impl TriMesh {
    pub fn num_vertices(&self) -> usize {
        self.verts.len()
    }
    pub fn num_triangles(&self) -> usize {
        self.tris.len()
    }
}

/// 按扩展名（必要时按文件头）读取网格。
///
/// 支持 `.obj`（raves 或普通 OBJ，`v` / `usemtl` / `f`，多边形按扇形三角化）、
/// `.glb`、`.gltf`。
pub fn load_any_mesh(path: &Path) -> Result<TriMesh, String> {
    if !path.exists() {
        return Err(format!("找不到网格文件 {}", path.display()));
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "obj" => load_obj(path),
        "glb" => load_glb(path),
        "gltf" => load_gltf(path),
        other => {
            let bytes = std::fs::read(path).map_err(|e| format!("读 {} 失败: {e}", path.display()))?;
            if bytes.starts_with(b"glTF") {
                load_glb(path)
            } else if other.is_empty() && looks_like_obj(&bytes) {
                load_obj(path)
            } else {
                Err(format!(
                    "不支持的网格扩展名 `.{other}`（{}）：预检支持 .obj / .glb / .gltf",
                    path.display()
                ))
            }
        }
    }
}

fn looks_like_obj(bytes: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(512)]);
    head.lines()
        .any(|l| l.trim_start().starts_with("v ") || l.trim_start().starts_with("f "))
}

fn load_obj(path: &Path) -> Result<TriMesh, String> {
    let raw = rart_core::geom::obj::load_obj_raw(path)?;
    if raw.faces.is_empty() {
        return Err(format!(
            "{} 里没有三角形：OBJ 是否只写了顶点（`v`）但没有面（`f`）？",
            path.display()
        ));
    }
    Ok(TriMesh {
        verts: raw.verts,
        tris: raw
            .faces
            .iter()
            .map(|f| [f[0] as usize, f[1] as usize, f[2] as usize])
            .collect(),
    })
}

// ─────────────────────────────────────────────────────────────
// GLB / glTF 2.0（最小可预检子集）
// ─────────────────────────────────────────────────────────────

const GLB_MAGIC: &[u8; 4] = b"glTF";
const GLB_CHUNK_JSON: u32 = 0x4E4F_534A;
const GLB_CHUNK_BIN: u32 = 0x004E_4942;

fn load_glb(path: &Path) -> Result<TriMesh, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("读 {} 失败: {e}", path.display()))?;
    if bytes.len() < 12 || &bytes[0..4] != GLB_MAGIC {
        return Err(format!("{} 不是 GLB（缺少 `glTF` 文件头）", path.display()));
    }
    let version = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    if version != 2 {
        return Err(format!(
            "{} 是 GLB v{version}，本工具只支持 glTF 2.0（v2）",
            path.display()
        ));
    }
    let total = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    let end = total.min(bytes.len());

    let mut json: Option<serde_json::Value> = None;
    let mut bin: Option<Vec<u8>> = None;
    let mut off = 12usize;
    while off + 8 <= end {
        let clen = u32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
            as usize;
        let ctype = u32::from_le_bytes([
            bytes[off + 4],
            bytes[off + 5],
            bytes[off + 6],
            bytes[off + 7],
        ]);
        let start = off + 8;
        let stop = start.saturating_add(clen).min(end);
        match ctype {
            GLB_CHUNK_JSON => {
                let v: serde_json::Value = serde_json::from_slice(&bytes[start..stop])
                    .map_err(|e| format!("{} 的 JSON 块解析失败: {e}", path.display()))?;
                json = Some(v);
            }
            GLB_CHUNK_BIN => bin = Some(bytes[start..stop].to_vec()),
            _ => {} // 未知块按 GLB 规范跳过
        }
        off = start + clen;
    }

    let json = json.ok_or_else(|| format!("{} 里没有 JSON 块", path.display()))?;
    let buffers = collect_buffers(&json, bin.as_deref(), path.parent().unwrap_or(Path::new(".")))?;
    tri_mesh_from_gltf(&json, &buffers, path)
}

fn load_gltf(path: &Path) -> Result<TriMesh, String> {
    let txt = std::fs::read_to_string(path).map_err(|e| format!("读 {} 失败: {e}", path.display()))?;
    let json: serde_json::Value =
        serde_json::from_str(&txt).map_err(|e| format!("{} 解析失败: {e}", path.display()))?;
    let buffers = collect_buffers(&json, None, path.parent().unwrap_or(Path::new(".")))?;
    tri_mesh_from_gltf(&json, &buffers, path)
}

/// 把 `buffers[]` 变成字节数组：`data:` base64 内嵌、GLB BIN 块、或同目录外部 `.bin`。
fn collect_buffers(
    json: &serde_json::Value,
    glb_bin: Option<&[u8]>,
    base_dir: &Path,
) -> Result<Vec<Vec<u8>>, String> {
    let mut out = Vec::new();
    let empty = Vec::new();
    let buffers = json.get("buffers").and_then(|b| b.as_array()).unwrap_or(&empty);
    for (i, b) in buffers.iter().enumerate() {
        let uri = b.get("uri").and_then(|u| u.as_str());
        let bytes = match uri {
            None => glb_bin
                .map(|d| d.to_vec())
                .ok_or_else(|| format!("buffers[{i}] 没有 uri 且文件里没有 BIN 块（GLB 才能省略 uri）"))?,
            Some(u) if u.starts_with("data:") => decode_data_uri(u)
                .ok_or_else(|| format!("buffers[{i}] 的 data: URI 无法解码（只支持 base64）"))?,
            Some(u) => {
                let p: PathBuf = base_dir.join(u);
                std::fs::read(&p).map_err(|e| format!("读外部 buffer {} 失败: {e}", p.display()))?
            }
        };
        out.push(bytes);
    }
    Ok(out)
}

/// `data:application/octet-stream;base64,AAAA` → 原始字节。
fn decode_data_uri(uri: &str) -> Option<Vec<u8>> {
    let idx = uri.find("base64,")?;
    base64_decode(&uri[idx + "base64,".len()..])
}

/// 极简 base64 解码（标准字母表，忽略空白；`=` 结束）。
fn base64_decode(s: &str) -> Option<Vec<u8>> {
    fn val(c: u8) -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    }
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let mut acc: u32 = 0;
    let mut bits = 0u32;
    for &c in s.as_bytes() {
        if c == b'=' {
            break;
        }
        if c.is_ascii_whitespace() {
            continue;
        }
        acc = (acc << 6) | val(c)?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

/// 4×4 矩阵（列主序，与 glTF 一致）。
type Mat4 = [[f64; 4]; 4];

fn mat4_identity() -> Mat4 {
    let mut m = [[0.0; 4]; 4];
    for (i, row) in m.iter_mut().enumerate() {
        row[i] = 1.0;
    }
    m
}

fn mat4_mul(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut out = [[0.0; 4]; 4];
    for (r, row) in out.iter_mut().enumerate() {
        for (c, slot) in row.iter_mut().enumerate() {
            let mut acc = 0.0;
            for k in 0..4 {
                acc += a[r][k] * b[k][c];
            }
            *slot = acc;
        }
    }
    out
}

fn mat4_apply(m: &Mat4, p: [f64; 3]) -> [f64; 3] {
    let v = [p[0], p[1], p[2], 1.0];
    let mut out = [0.0; 3];
    for (r, slot) in out.iter_mut().enumerate() {
        *slot = m[r][0] * v[0] + m[r][1] * v[1] + m[r][2] * v[2] + m[r][3] * v[3];
    }
    out
}

/// 世界矩阵 3×3 线性部分的行列式：`< 0` 表示该节点实例含镜像（手性翻转）。
fn mat4_det3(m: &Mat4) -> f64 {
    m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
}

fn node_matrix(node: &serde_json::Value) -> Mat4 {
    if let Some(arr) = node.get("matrix").and_then(|m| m.as_array()) {
        if arr.len() == 16 {
            // glTF 的 `matrix` 是**列主序**（`arr[col * 4 + row]`），而内部 `Mat4`
            // 按行主序存储（`m[row][col]`，平移在最后一列）——必须转置后再用。
            let mut m = [[0.0; 4]; 4];
            for (col, c) in arr.chunks_exact(4).enumerate() {
                for (row, v) in c.iter().enumerate() {
                    m[row][col] = v.as_f64().unwrap_or(0.0);
                }
            }
            return m;
        }
    }
    let get3 = |key: &str, dflt: [f64; 3]| -> [f64; 3] {
        match node.get(key).and_then(|v| v.as_array()) {
            Some(a) if a.len() == 3 => [
                a[0].as_f64().unwrap_or(dflt[0]),
                a[1].as_f64().unwrap_or(dflt[1]),
                a[2].as_f64().unwrap_or(dflt[2]),
            ],
            _ => dflt,
        }
    };
    let t = get3("translation", [0.0; 3]);
    let s = get3("scale", [1.0; 3]);
    // 旋转是 4 分量的单位四元数 (x, y, z, w)——不能走 `get3`（它要求 len == 3，
    // 会把四元数整个丢掉、退化成恒等旋转）。缺省/非法时用单位四元数。
    let (x, y, z, w) = match node.get("rotation").and_then(|v| v.as_array()) {
        Some(a) if a.len() == 4 => (
            a[0].as_f64().unwrap_or(0.0),
            a[1].as_f64().unwrap_or(0.0),
            a[2].as_f64().unwrap_or(0.0),
            a[3].as_f64().unwrap_or(1.0),
        ),
        _ => (0.0, 0.0, 0.0, 1.0),
    };
    // 四元数 → 旋转矩阵（标准公式，右手系）
    let rot = [
        [
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y - z * w),
            2.0 * (x * z + y * w),
            0.0,
        ],
        [
            2.0 * (x * y + z * w),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z - x * w),
            0.0,
        ],
        [
            2.0 * (x * z - y * w),
            2.0 * (y * z + x * w),
            1.0 - 2.0 * (x * x + y * y),
            0.0,
        ],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let mut scale = mat4_identity();
    scale[0][0] = s[0];
    scale[1][1] = s[1];
    scale[2][2] = s[2];
    let mut translate = mat4_identity();
    translate[0][3] = t[0];
    translate[1][3] = t[1];
    translate[2][3] = t[2];
    mat4_mul(&translate, &mat4_mul(&rot, &scale))
}

/// 读取一个 `VEC3/FLOAT` accessor。
fn accessor_vec3_f64(
    json: &serde_json::Value,
    buffers: &[Vec<u8>],
    index: usize,
) -> Result<Vec<[f64; 3]>, String> {
    let acc = json
        .get("accessors")
        .and_then(|a| a.get(index))
        .ok_or_else(|| format!("accessors[{index}] 不存在"))?;
    if acc.get("sparse").is_some() {
        return Err(format!(
            "accessors[{index}] 使用了 sparse（稀疏 accessor）：本工具不支持稀疏存储，请先导出为普通（紧密）accessor"
        ));
    }
    let atype = acc.get("type").and_then(|t| t.as_str()).unwrap_or("VEC3");
    if atype != "VEC3" {
        return Err(format!(
            "accessors[{index}] 的 type = {atype}（POSITION 必须是 VEC3）"
        ));
    }
    let count = acc.get("count").and_then(|c| c.as_u64()).unwrap_or(0) as usize;
    let ctype = acc.get("componentType").and_then(|c| c.as_u64()).unwrap_or(5126);
    if ctype != 5126 {
        return Err(format!(
            "accessors[{index}] 的 componentType = {ctype}（POSITION 必须是 5126 = FLOAT）"
        ));
    }
    let (bytes, stride) = buffer_bytes(json, buffers, acc, 12)?;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let o = i * stride;
        if o + 12 > bytes.len() {
            return Err(format!("accessors[{index}] 越界（count = {count}）"));
        }
        let f = |k: usize| -> f64 {
            let b = [
                bytes[o + k * 4],
                bytes[o + k * 4 + 1],
                bytes[o + k * 4 + 2],
                bytes[o + k * 4 + 3],
            ];
            f32::from_le_bytes(b) as f64
        };
        out.push([f(0), f(1), f(2)]);
    }
    Ok(out)
}

/// 读取 `SCALAR` 索引 accessor。
fn accessor_indices_u32(
    json: &serde_json::Value,
    buffers: &[Vec<u8>],
    index: usize,
) -> Result<Vec<u32>, String> {
    let acc = json
        .get("accessors")
        .and_then(|a| a.get(index))
        .ok_or_else(|| format!("accessors[{index}] 不存在"))?;
    if acc.get("sparse").is_some() {
        return Err(format!(
            "accessors[{index}] 使用了 sparse（稀疏 accessor）：本工具不支持稀疏存储，请先导出为普通（紧密）accessor"
        ));
    }
    let atype = acc.get("type").and_then(|t| t.as_str()).unwrap_or("SCALAR");
    if atype != "SCALAR" {
        return Err(format!(
            "accessors[{index}] 的 type = {atype}（索引 accessor 必须是 SCALAR）"
        ));
    }
    let count = acc.get("count").and_then(|c| c.as_u64()).unwrap_or(0) as usize;
    let ctype = acc.get("componentType").and_then(|c| c.as_u64()).unwrap_or(5123);
    let width = match ctype {
        5121 => 1usize,
        5123 => 2,
        5125 => 4,
        other => {
            return Err(format!(
                "accessors[{index}] 的索引 componentType = {other}（只支持 5121/5123/5125）"
            ))
        }
    };
    let (bytes, stride) = buffer_bytes(json, buffers, acc, width)?;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let o = i * stride;
        if o + width > bytes.len() {
            return Err(format!("accessors[{index}] 越界（count = {count}）"));
        }
        out.push(match width {
            1 => bytes[o] as u32,
            2 => u16::from_le_bytes([bytes[o], bytes[o + 1]]) as u32,
            _ => u32::from_le_bytes([bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]]),
        });
    }
    Ok(out)
}

/// accessor → (buffer 切片, 实际跨距)。`stride` 缺省为紧密排列（`elem_bytes`）。
fn buffer_bytes<'a>(
    json: &serde_json::Value,
    buffers: &'a [Vec<u8>],
    acc: &serde_json::Value,
    elem_bytes: usize,
) -> Result<(&'a [u8], usize), String> {
    let bv_idx = acc
        .get("bufferView")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| "accessor 没有 bufferView（稀疏/sparse accessor 不支持）".to_string())?
        as usize;
    let bv = json
        .get("bufferViews")
        .and_then(|v| v.get(bv_idx))
        .ok_or_else(|| format!("bufferViews[{bv_idx}] 不存在"))?;
    let buf_idx = bv.get("buffer").and_then(|b| b.as_u64()).unwrap_or(0) as usize;
    let bytes = buffers
        .get(buf_idx)
        .ok_or_else(|| format!("buffers[{buf_idx}] 不存在"))?;
    let bv_off = bv.get("byteOffset").and_then(|o| o.as_u64()).unwrap_or(0) as usize;
    let acc_off = acc.get("byteOffset").and_then(|o| o.as_u64()).unwrap_or(0) as usize;
    let stride = bv
        .get("byteStride")
        .and_then(|s| s.as_u64())
        .map(|s| s as usize)
        .unwrap_or(elem_bytes)
        .max(elem_bytes);
    let start = bv_off + acc_off;
    if start > bytes.len() {
        return Err(format!("accessor 起始偏移 {start} 超出 buffer 长度 {}", bytes.len()));
    }
    Ok((&bytes[start..], stride))
}

fn tri_mesh_from_gltf(
    json: &serde_json::Value,
    buffers: &[Vec<u8>],
    path: &Path,
) -> Result<TriMesh, String> {
    let mut mesh = TriMesh::default();
    // 场景根节点：`scene` 指向 scenes[]，缺省用 scenes[0]；没有 `scenes` 时用**未被任何
    // 节点引用为 children 的节点**（父节点缺失的根），与 `rart-ar` 的导入行为一致。
    // 不能把全部节点都当根：否则子节点会先以恒等变换输出一次、再随父节点输出一次。
    let scenes = json.get("scenes").and_then(|s| s.as_array());
    let roots: Vec<usize> = match scenes {
        Some(list) => {
            let idx = json.get("scene").and_then(|s| s.as_u64()).unwrap_or(0) as usize;
            list.get(idx)
                .and_then(|s| s.get("nodes"))
                .and_then(|n| n.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_u64().map(|x| x as usize))
                        .collect()
                })
                .unwrap_or_default()
        }
        None => {
            let nodes = json.get("nodes").and_then(|n| n.as_array());
            let mut is_child = vec![false; nodes.map(|a| a.len()).unwrap_or(0)];
            if let Some(list) = nodes {
                for n in list {
                    if let Some(children) = n.get("children").and_then(|c| c.as_array()) {
                        for ci in children.iter().filter_map(|v| v.as_u64()) {
                            if let Some(slot) = is_child.get_mut(ci as usize) {
                                *slot = true;
                            }
                        }
                    }
                }
            }
            is_child
                .iter()
                .enumerate()
                .filter(|(_, is_c)| !**is_c)
                .map(|(i, _)| i)
                .collect()
        }
    };

    let mut stack: Vec<(usize, Mat4)> = roots
        .into_iter()
        .map(|i| (i, mat4_identity()))
        .collect();
    // 防御：节点环会死循环
    let mut visited = 0usize;
    let max_visits = json
        .get("nodes")
        .and_then(|n| n.as_array())
        .map(|a| a.len())
        .unwrap_or(0)
        * 4
        + 8;

    while let Some((ni, parent)) = stack.pop() {
        visited += 1;
        if visited > max_visits {
            return Err(format!("{} 的节点层级疑似有环（访问超过 {max_visits} 次）", path.display()));
        }
        let Some(node) = json.get("nodes").and_then(|n| n.get(ni)) else {
            continue;
        };
        let world = mat4_mul(&parent, &node_matrix(node));
        if let Some(mi) = node.get("mesh").and_then(|m| m.as_u64()) {
            append_gltf_mesh(json, buffers, mi as usize, &world, &mut mesh)?;
        }
        if let Some(children) = node.get("children").and_then(|c| c.as_array()) {
            for c in children.iter().rev() {
                if let Some(ci) = c.as_u64() {
                    stack.push((ci as usize, world));
                }
            }
        }
    }

    if mesh.tris.is_empty() {
        return Err(format!(
            "{} 里没有三角形图元（只支持 mode=4 的 TRIANGLES，且必须有 POSITION 属性）",
            path.display()
        ));
    }
    Ok(mesh)
}

fn append_gltf_mesh(
    json: &serde_json::Value,
    buffers: &[Vec<u8>],
    mesh_index: usize,
    world: &Mat4,
    out: &mut TriMesh,
) -> Result<(), String> {
    let prims = json
        .get("meshes")
        .and_then(|m| m.get(mesh_index))
        .and_then(|m| m.get("primitives"))
        .and_then(|p| p.as_array())
        .ok_or_else(|| format!("meshes[{mesh_index}].primitives 不存在"))?;

    // glTF 2.0：节点世界矩阵行列式为负（镜像实例，例如负缩放）时，三角形绕序必须反转，
    // 否则镜像后的外法向/有符号体积会反号（与 rart-ar 导入结果不一致）。
    let mirrored = mat4_det3(world) < 0.0;

    for (pi, prim) in prims.iter().enumerate() {
        let mode = prim.get("mode").and_then(|m| m.as_u64()).unwrap_or(4);
        if mode != 4 {
            return Err(format!(
                "meshes[{mesh_index}].primitives[{pi}] 的 mode = {mode}：只支持 4（TRIANGLES）"
            ));
        }
        let pos_idx = prim
            .get("attributes")
            .and_then(|a| a.get("POSITION"))
            .and_then(|p| p.as_u64())
            .ok_or_else(|| {
                format!("meshes[{mesh_index}].primitives[{pi}] 缺少 POSITION 属性")
            })? as usize;

        let positions = accessor_vec3_f64(json, buffers, pos_idx)?;
        let base = out.verts.len();
        out.verts
            .extend(positions.iter().map(|&p| mat4_apply(world, p)));

        let idx: Vec<u32> = match prim.get("indices").and_then(|i| i.as_u64()) {
            Some(i) => accessor_indices_u32(json, buffers, i as usize)?,
            None => (0..positions.len() as u32).collect(),
        };
        if idx.len() % 3 != 0 {
            return Err(format!(
                "meshes[{mesh_index}].primitives[{pi}] 的索引数 {} 不是 3 的倍数",
                idx.len()
            ));
        }
        for ch in idx.chunks_exact(3) {
            let max = positions.len() as u32;
            if ch.iter().any(|&i| i >= max) {
                return Err(format!(
                    "meshes[{mesh_index}].primitives[{pi}] 的索引越界（顶点数 {max}）"
                ));
            }
            let (i0, i1, i2) = (
                base + ch[0] as usize,
                base + ch[1] as usize,
                base + ch[2] as usize,
            );
            // 镜像实例：交换后两个顶点（[a, b, c] → [a, c, b]）以保持外向绕序。
            out.tris.push(if mirrored { [i0, i2, i1] } else { [i0, i1, i2] });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "rart_baker_model_io_{}_{tag}",
            std::process::id()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn cube_obj() -> String {
        let mut s = String::from(
            "v 0 0 0\nv 4 0 0\nv 4 3 0\nv 0 3 0\nv 0 0 2.5\nv 4 0 2.5\nv 4 3 2.5\nv 0 3 2.5\n\
             usemtl Patch_1_Mat_wall\n",
        );
        // 外向绕序（与 mesh_preflight 测试一致）
        for f in [
            [0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7],
            [0, 1, 5], [0, 5, 4], [3, 7, 6], [3, 6, 2],
            [0, 4, 7], [0, 7, 3], [1, 2, 6], [1, 6, 5],
        ] {
            s.push_str(&format!("f {} {} {}\n", f[0] + 1, f[1] + 1, f[2] + 1));
        }
        s
    }

    #[test]
    fn obj_loads_and_triangulates() {
        let d = tmpdir("obj");
        let p = d.join("box.obj");
        std::fs::write(&p, cube_obj()).unwrap();
        let m = load_any_mesh(&p).unwrap();
        assert_eq!(m.num_vertices(), 8);
        assert_eq!(m.num_triangles(), 12);
        // 与 mesh_preflight 的判据一致：水密
        assert!(crate::mesh_preflight::analyze_mesh_preflight(&m.verts, &m.tris).is_watertight);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn obj_ngon_is_fan_triangulated() {
        let d = tmpdir("ngon");
        let p = d.join("quad.obj");
        std::fs::write(&p, "v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nf 1 2 3 4\n").unwrap();
        let m = load_any_mesh(&p).unwrap();
        assert_eq!(m.num_triangles(), 2, "四边形应三角化成 2 个三角形");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn glb_with_bin_chunk_and_node_transform_loads() {
        let d = tmpdir("glb");
        let p = d.join("tri.glb");
        // 1 个三角形，node 平移 (10, 0, 0) ⇒ 预检必须看到平移后的包围盒
        let positions: [f32; 9] = [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        let mut bin = Vec::new();
        for v in positions {
            bin.extend_from_slice(&v.to_le_bytes());
        }
        let json = serde_json::json!({
            "asset": {"version": "2.0"},
            "scene": 0,
            "scenes": [{"nodes": [0]}],
            "nodes": [{"mesh": 0, "translation": [10.0, 0.0, 0.0]}],
            "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "mode": 4}]}],
            "accessors": [{
                "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
                "min": [0.0, 0.0, 0.0], "max": [1.0, 1.0, 0.0]
            }],
            "bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": 36}],
            "buffers": [{"byteLength": 36}]
        });
        let mut json_bytes = serde_json::to_vec(&json).unwrap();
        while json_bytes.len() % 4 != 0 {
            json_bytes.push(b' ');
        }
        while bin.len() % 4 != 0 {
            bin.push(0);
        }
        let mut glb = Vec::new();
        let total = 12 + 8 + json_bytes.len() + 8 + bin.len();
        glb.extend_from_slice(b"glTF");
        glb.extend_from_slice(&2u32.to_le_bytes());
        glb.extend_from_slice(&(total as u32).to_le_bytes());
        glb.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
        glb.extend_from_slice(&GLB_CHUNK_JSON.to_le_bytes());
        glb.extend_from_slice(&json_bytes);
        glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        glb.extend_from_slice(&GLB_CHUNK_BIN.to_le_bytes());
        glb.extend_from_slice(&bin);
        std::fs::write(&p, &glb).unwrap();

        let m = load_any_mesh(&p).unwrap();
        assert_eq!(m.num_vertices(), 3);
        assert_eq!(m.num_triangles(), 1);
        let rep = crate::mesh_preflight::analyze_mesh_preflight(&m.verts, &m.tris);
        assert!((rep.bbox_min[0] - 10.0).abs() < 1e-6, "{:?}", rep.bbox_min);
        assert!((rep.bbox_max[0] - 11.0).abs() < 1e-6, "{:?}", rep.bbox_max);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn gltf_with_base64_buffer_loads() {
        let d = tmpdir("gltf");
        let p = d.join("tri.gltf");
        let positions: [f32; 9] = [0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 2.0, 0.0];
        let mut bin = Vec::new();
        for v in positions {
            bin.extend_from_slice(&v.to_le_bytes());
        }
        let b64 = base64_encode(&bin);
        let json = serde_json::json!({
            "asset": {"version": "2.0"},
            "scenes": [{"nodes": [0]}],
            "nodes": [{"mesh": 0}],
            "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}],
            "accessors": [{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3"}],
            "bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": 36}],
            "buffers": [{"byteLength": 36, "uri": format!("data:application/octet-stream;base64,{b64}")}]
        });
        std::fs::write(&p, serde_json::to_string(&json).unwrap()).unwrap();
        let m = load_any_mesh(&p).unwrap();
        assert_eq!(m.num_triangles(), 1);
        assert_eq!(m.verts[1], [2.0, 0.0, 0.0]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn unsupported_mode_reports_clear_error() {
        let d = tmpdir("mode");
        let p = d.join("strip.gltf");
        let json = serde_json::json!({
            "asset": {"version": "2.0"},
            "scenes": [{"nodes": [0]}],
            "nodes": [{"mesh": 0}],
            "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "mode": 5}]}],
            "accessors": [{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3"}],
            "bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": 36}],
            "buffers": [{"byteLength": 36, "uri": format!("data:application/octet-stream;base64,{}", base64_encode(&[0u8; 36]))}]
        });
        std::fs::write(&p, serde_json::to_string(&json).unwrap()).unwrap();
        let err = load_any_mesh(&p).unwrap_err();
        assert!(err.contains("mode"), "{err}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn missing_file_is_reported() {
        let err = load_any_mesh(Path::new("no_such_mesh_xyz.obj")).unwrap_err();
        assert!(err.contains("找不到"), "{err}");
    }

    // ── 节点变换回归测试（四元数旋转 / 列主序 matrix / 嵌套 TRS / 负缩放） ──

    /// 绕 Z 轴 +90° 的单位四元数 `(x, y, z, w)`：`(x, y, z) → (−y, x, z)`。
    const Q_Z90: [f64; 4] = [0.0, 0.0, std::f64::consts::FRAC_1_SQRT_2, std::f64::consts::FRAC_1_SQRT_2];

    /// 逐顶点断言（容差 1e-6）。
    fn assert_verts(m: &TriMesh, expected: &[[f64; 3]]) {
        assert_eq!(m.verts.len(), expected.len(), "verts = {:?}", m.verts);
        for (i, (got, want)) in m.verts.iter().zip(expected).enumerate() {
            for k in 0..3 {
                assert!(
                    (got[k] - want[k]).abs() < 1e-6,
                    "vert[{i}][{k}]: got {got:?}, want {want:?}（全部顶点 {:?}）",
                    m.verts
                );
            }
        }
    }

    /// 用真实预检路径断言世界包围盒与三轴尺寸。
    fn assert_bounds(m: &TriMesh, lo: [f64; 3], hi: [f64; 3]) {
        let rep = crate::mesh_preflight::analyze_mesh_preflight(&m.verts, &m.tris);
        for k in 0..3 {
            assert!((rep.bbox_min[k] - lo[k]).abs() < 1e-6, "bbox_min = {:?}, want {lo:?}", rep.bbox_min);
            assert!((rep.bbox_max[k] - hi[k]).abs() < 1e-6, "bbox_max = {:?}, want {hi:?}", rep.bbox_max);
            assert!(
                (rep.extents_m[k] - (hi[k] - lo[k])).abs() < 1e-6,
                "extents_m = {:?}, want {:?}",
                rep.extents_m,
                [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]]
            );
        }
    }

    /// 回归 (a)：只有 `rotation` 的节点必须真的旋转三角形。
    ///
    /// 旧实现用 `get3("rotation", …)` 读四元数（要求 len == 3），4 分量永远被丢弃，
    /// 结果等同于恒等旋转：包围盒仍是 x/y 正向的 `[0,1]×[0,1]`。
    #[test]
    fn gltf_rotation_quaternion_rotates_triangle() {
        let m = load_tri_with_nodes(
            "rot_z90",
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            serde_json::json!([{"mesh": 0, "rotation": Q_Z90}]),
            &[0],
        );
        assert_eq!(m.num_triangles(), 1);
        // Rz(+90°): (1,0,0)→(0,1,0)，(0,1,0)→(−1,0,0)，(0,0,1) 不动。
        assert_verts(&m, &[[0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0]]);
        assert_bounds(&m, [-1.0, 0.0, 0.0], [0.0, 1.0, 1.0]);
    }

    /// 回归 (a')：绕 (1,1,1) 轴转 120°（q = (0.5, 0.5, 0.5, 0.5)）循环三个坐标轴，
    /// 同时约束 x/y/z 与 w 四个分量的符号约定。
    #[test]
    fn gltf_rotation_quaternion_cycles_axes() {
        let m = load_tri_with_nodes(
            "rot_xyz120",
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            serde_json::json!([{"mesh": 0, "rotation": [0.5, 0.5, 0.5, 0.5]}]),
            &[0],
        );
        // (1,0,0)→(0,1,0)，(0,1,0)→(0,0,1)，(0,0,1)→(1,0,0)。
        assert_verts(&m, &[[0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]]);
        assert_bounds(&m, [0.0, 0.0, 0.0], [1.0, 1.0, 1.0]);
    }

    /// 回归 (b)：`matrix` 按 glTF 的**列主序**解析（内部行主序存储，需转置）。
    ///
    /// 矩阵 = T(10, 20, 30) · Rz(+90°) · S(2, 3, 5)，行主序为
    /// `[[0,-3,0,10], [2,0,0,20], [0,0,5,30], [0,0,0,1]]`，
    /// 按 glTF 列主序写成 16 个浮点数即下面的 `matrix`。
    #[test]
    fn gltf_matrix_is_column_major() {
        let matrix = [
            0.0, 2.0, 0.0, 0.0, // 第 0 列
            -3.0, 0.0, 0.0, 0.0, // 第 1 列
            0.0, 0.0, 5.0, 0.0, // 第 2 列
            10.0, 20.0, 30.0, 1.0, // 第 3 列：平移
        ];
        let m = load_tri_with_nodes(
            "matrix_colmajor",
            [[1.0, 2.0, 3.0], [1.0, 0.0, 0.0], [0.0, 0.0, 0.0]],
            serde_json::json!([{"mesh": 0, "matrix": matrix}]),
            &[0],
        );
        // p → Rz(S·p) + t：
        // (1,2,3) → S(2,6,15) → R(−6,2,15) → (4,22,45)
        // (1,0,0) → S(2,0,0)  → R(0,2,0)  → (10,22,30)
        // (0,0,0) → (10,20,30)
        assert_verts(&m, &[[4.0, 22.0, 45.0], [10.0, 22.0, 30.0], [10.0, 20.0, 30.0]]);
        assert_bounds(&m, [4.0, 20.0, 30.0], [10.0, 22.0, 45.0]);
    }

    /// 回归 (c)：嵌套父子节点，世界矩阵 = 父世界 · 子局部（T·R·S 各自组合）。
    ///
    /// 父：T(10,0,0) · Rz(+90°) · S(2,1,1)；子：T(2,0,0) · Rz(+90°) · S(1,3,1)。
    /// 顶点 (1,0,0) → 子 (0,1,0)+(2,0,0)=(2,1,0) → 父 (−1,4,0)+(10,0,0)=(9,4,0)
    /// 顶点 (0,1,0) → 子 (−3,0,0)+(2,0,0)=(−1,0,0) → 父 (0,−2,0)+(10,0,0)=(10,−2,0)
    /// 顶点 (0,0,0) → 子 (2,0,0) → 父 (0,4,0)+(10,0,0)=(10,4,0)
    #[test]
    fn gltf_nested_parent_child_trs() {
        let m = load_tri_with_nodes(
            "nested_trs",
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 0.0]],
            serde_json::json!([
                {
                    "children": [1],
                    "translation": [10.0, 0.0, 0.0],
                    "rotation": Q_Z90,
                    "scale": [2.0, 1.0, 1.0]
                },
                {
                    "mesh": 0,
                    "translation": [2.0, 0.0, 0.0],
                    "rotation": Q_Z90,
                    "scale": [1.0, 3.0, 1.0]
                }
            ]),
            &[0],
        );
        assert_verts(&m, &[[9.0, 4.0, 0.0], [10.0, -2.0, 0.0], [10.0, 4.0, 0.0]]);
        assert_bounds(&m, [9.0, -2.0, 0.0], [10.0, 4.0, 0.0]);
    }

    /// 回归 (d)：负缩放 + 非均匀缩放，且仍按 T·R·S 顺序组合。
    ///
    /// 节点：T(10,0,0) · Rz(+90°) · S(−2, 3, 4)。
    /// (1,2,3) → S(−2,6,12) → R(−6,−2,12) → (4,−2,12)
    /// (1,0,0) → S(−2,0,0)  → R(0,−2,0)   → (10,−2,0)
    /// (0,0,0) → (10,0,0)
    /// 若误写成 T·S·R，(1,2,3) 会落到 (14,3,12)，此测试会失败。
    #[test]
    fn gltf_negative_and_non_uniform_scale() {
        let m = load_tri_with_nodes(
            "neg_nonuniform",
            [[1.0, 2.0, 3.0], [1.0, 0.0, 0.0], [0.0, 0.0, 0.0]],
            serde_json::json!([{
                "mesh": 0,
                "translation": [10.0, 0.0, 0.0],
                "rotation": Q_Z90,
                "scale": [-2.0, 3.0, 4.0]
            }]),
            &[0],
        );
        assert_verts(&m, &[[4.0, -2.0, 12.0], [10.0, -2.0, 0.0], [10.0, 0.0, 0.0]]);
        assert_bounds(&m, [4.0, -2.0, 0.0], [10.0, 0.0, 12.0]);
    }

    /// 回归：镜像节点（世界矩阵 det < 0）必须翻转三角形绕序，保持外向法向与有符号体积。
    ///
    /// 立方体 `[0,4]×[0,3]×[0,2.5]`，外向绕序：V = 30 m³、S = 59 m²。
    /// 不翻转时镜像实例的 `signed_volume_m3` 会变成 −30；翻转后与未镜像一致为 +30，
    /// 且每个三角形的几何法向都背离立方体中心（朝外）。
    #[test]
    fn gltf_mirrored_node_keeps_outward_winding_and_positive_volume() {
        // 顶点顺序与 mesh_preflight 测试的 box_verts([0,0,0],[4,3,2.5]) 相同。
        let positions: [[f32; 3]; 8] = [
            [0.0, 0.0, 0.0], [4.0, 0.0, 0.0], [4.0, 3.0, 0.0], [0.0, 3.0, 0.0],
            [0.0, 0.0, 2.5], [4.0, 0.0, 2.5], [4.0, 3.0, 2.5], [0.0, 3.0, 2.5],
        ];
        let indices: [u32; 36] = [
            0, 2, 1, 0, 3, 2, 4, 5, 6, 4, 6, 7, 0, 1, 5, 0, 5, 4,
            3, 7, 6, 3, 6, 2, 0, 4, 7, 0, 7, 3, 1, 2, 6, 1, 6, 5,
        ];
        // 绕 Z +90° 的四元数，用于“旋转 × 镜像”组合（det = det(R)·det(S) = −1）。
        let q_z90 = [0.0, 0.0, std::f64::consts::FRAC_1_SQRT_2, std::f64::consts::FRAC_1_SQRT_2];
        // 每个用例：(标签, nodes, roots, 期望包围盒中心, 期望 bbox_min, 期望 bbox_max)
        let cases: [(&str, serde_json::Value, Vec<usize>, [f64; 3], [f64; 3], [f64; 3]); 6] = [
            (
                "mirror_identity",
                serde_json::json!([{"mesh": 0}]),
                vec![0],
                [2.0, 1.5, 1.25],
                [0.0, 0.0, 0.0],
                [4.0, 3.0, 2.5],
            ),
            (
                "mirror_scale_x",
                serde_json::json!([{"mesh": 0, "scale": [-1.0, 1.0, 1.0]}]),
                vec![0],
                [-2.0, 1.5, 1.25],
                [-4.0, 0.0, 0.0],
                [0.0, 3.0, 2.5],
            ),
            (
                "mirror_matrix",
                // 列主序：diag(−1, 1, 1) + 平移 (10, 0, 0)，det = −1。
                serde_json::json!([{"mesh": 0, "matrix": [
                    -1.0, 0.0, 0.0, 0.0,
                    0.0, 1.0, 0.0, 0.0,
                    0.0, 0.0, 1.0, 0.0,
                    10.0, 0.0, 0.0, 1.0
                ]}]),
                vec![0],
                [8.0, 1.5, 1.25],
                [6.0, 0.0, 0.0],
                [10.0, 3.0, 2.5],
            ),
            (
                "mirror_parent",
                serde_json::json!([
                    {"children": [1], "scale": [-1.0, 1.0, 1.0]},
                    {"mesh": 0}
                ]),
                vec![0],
                [-2.0, 1.5, 1.25],
                [-4.0, 0.0, 0.0],
                [0.0, 3.0, 2.5],
            ),
            (
                "mirror_twice_det_positive",
                serde_json::json!([
                    {"children": [1], "scale": [-1.0, 1.0, 1.0]},
                    {"mesh": 0, "scale": [-1.0, 1.0, 1.0]}
                ]),
                vec![0],
                [2.0, 1.5, 1.25],
                [0.0, 0.0, 0.0],
                [4.0, 3.0, 2.5],
            ),
            (
                "mirror_rotation_x_mirror",
                // Rz(+90°)·S(−1,1,1)：det = (+1)·(−1) = −1。
                serde_json::json!([{"mesh": 0, "rotation": q_z90, "scale": [-1.0, 1.0, 1.0]}]),
                vec![0],
                [-1.5, -2.0, 1.25],
                [-3.0, -4.0, 0.0],
                [0.0, 0.0, 2.5],
            ),
        ];
        for (tag, nodes, roots, center, lo, hi) in cases {
            let m = load_indexed_with_nodes(tag, &positions, &indices, nodes, Some(&roots));
            assert_eq!(m.num_vertices(), 8, "{tag}");
            assert_eq!(m.num_triangles(), 12, "{tag}");
            assert_bounds(&m, lo, hi);
            let rep = crate::mesh_preflight::analyze_mesh_preflight(&m.verts, &m.tris);
            assert!(rep.is_watertight, "{tag}: {rep:?}");
            assert!(rep.open_boundary_edges.is_empty(), "{tag}");
            assert!(rep.non_manifold_edges.is_empty(), "{tag}");
            assert!(rep.degenerate_triangles.is_empty(), "{tag}");
            assert!((rep.surface_area_m2 - 59.0).abs() < 1e-6, "{tag}: S = {}", rep.surface_area_m2);
            assert!(
                (rep.signed_volume_m3 - 30.0).abs() < 1e-6,
                "{tag}: 镜像后应仍为 +30 m³（未翻转绕序会得到 −30），实际 {}",
                rep.signed_volume_m3
            );
            // 几何法向必须背离包围盒中心（全部朝外）。
            for (ti, t) in m.tris.iter().enumerate() {
                let [a, b, c] = [m.verts[t[0]], m.verts[t[1]], m.verts[t[2]]];
                let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
                let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
                let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
                let ctr = [(a[0] + b[0] + c[0]) / 3.0, (a[1] + b[1] + c[1]) / 3.0, (a[2] + b[2] + c[2]) / 3.0];
                let out = [ctr[0] - center[0], ctr[1] - center[1], ctr[2] - center[2]];
                let dot = n[0] * out[0] + n[1] * out[1] + n[2] * out[2];
                assert!(dot > 0.0, "{tag}: 三角形 #{ti} 法向朝内（dot = {dot}）");
            }
        }
    }

    /// 回归 M3：没有 `scenes` 的 glTF 只能把“无父节点”的节点当根（与 rart-ar 一致）。
    ///
    /// 旧实现把 `0..nodes.len()` 全部当根：子节点 nodes[1] 会先以恒等变换输出一次，
    /// 再随父节点平移 (10,0,0) 输出一次 ⇒ 2 个三角形 / 6 个顶点、包围盒
    /// `[0,0,0]..[11,1,0]`、面积 1.0。正确结果：1 个三角形 / 3 个顶点，
    /// 仅父节点变换下的 `[10,0,0]..[11,1,0]`，面积 0.5。
    #[test]
    fn gltf_without_scenes_uses_parentless_nodes_as_roots() {
        let positions = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        // 父节点（根）平移 +10，子节点挂 mesh；文件里没有 "scenes" / "scene"。
        let m = load_indexed_with_nodes(
            "noscenes",
            &positions,
            &[0, 1, 2],
            serde_json::json!([
                {"children": [1], "translation": [10.0, 0.0, 0.0]},
                {"mesh": 0}
            ]),
            None,
        );
        assert_eq!(m.num_triangles(), 1, "无 scenes 时子节点不能被重复输出");
        assert_eq!(m.num_vertices(), 3);
        assert_verts(&m, &[[10.0, 0.0, 0.0], [11.0, 0.0, 0.0], [10.0, 1.0, 0.0]]);
        let rep = crate::mesh_preflight::analyze_mesh_preflight(&m.verts, &m.tris);
        assert_eq!(rep.bbox_min, [10.0, 0.0, 0.0], "{:?}", rep.bbox_min);
        assert_eq!(rep.bbox_max, [11.0, 1.0, 0.0], "{:?}", rep.bbox_max);
        assert!((rep.surface_area_m2 - 0.5).abs() < 1e-12, "area = {}", rep.surface_area_m2);
        assert!(rep.signed_volume_m3.abs() < 1e-12, "平面三角形体积应为 0，实际 {}", rep.signed_volume_m3);

        // 深度 2 的链 0 → 1 → 2(mesh)：旧实现会输出 3 次，正确只输出 1 次。
        let m = load_indexed_with_nodes(
            "noscenes_chain",
            &positions,
            &[0, 1, 2],
            serde_json::json!([
                {"children": [1], "translation": [10.0, 0.0, 0.0]},
                {"children": [2], "translation": [0.0, 20.0, 0.0]},
                {"mesh": 0}
            ]),
            None,
        );
        assert_eq!(m.num_triangles(), 1, "三级链只应输出一次");
        assert_eq!(m.num_vertices(), 3);
        assert_verts(&m, &[[10.0, 20.0, 0.0], [11.0, 20.0, 0.0], [10.0, 21.0, 0.0]]);
    }

    /// 回归 L5：带 `sparse` 的 accessor 必须明确报错，不能静默读出未做稀疏替换的 base 数据。
    /// 同时验证 POSITION 必须是 `VEC3`、索引 accessor 必须是 `SCALAR`。
    #[test]
    fn gltf_sparse_and_wrong_type_accessors_are_rejected() {
        let d = tmpdir("sparse");
        let positions: [f32; 9] = [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        let mut bin = Vec::new();
        for v in positions {
            bin.extend_from_slice(&v.to_le_bytes());
        }
        let pos_bytes = bin.len();
        for i in [0u32, 1, 2] {
            bin.extend_from_slice(&i.to_le_bytes());
        }
        let idx_bytes = bin.len() - pos_bytes;
        let b64 = base64_encode(&bin);
        // (pos_sparse, idx_sparse, pos_type, idx_type)
        let build = |pos_sparse: bool, idx_sparse: bool, pos_type: &str, idx_type: &str| -> serde_json::Value {
            let mut pos_acc = serde_json::json!({
                "bufferView": 0, "componentType": 5126, "count": 3, "type": pos_type
            });
            let mut idx_acc = serde_json::json!({
                "bufferView": 1, "componentType": 5125, "count": 3, "type": idx_type
            });
            if pos_sparse {
                // 真实 sparse 还需要 indices/values，但读取路径应在解析这些之前就拒绝。
                pos_acc["sparse"] = serde_json::json!({"count": 1});
            }
            if idx_sparse {
                idx_acc["sparse"] = serde_json::json!({"count": 1});
            }
            serde_json::json!({
                "asset": {"version": "2.0"},
                "scenes": [{"nodes": [0]}],
                "nodes": [{"mesh": 0}],
                "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "indices": 1, "mode": 4}]}],
                "accessors": [pos_acc, idx_acc],
                "bufferViews": [
                    {"buffer": 0, "byteOffset": 0, "byteLength": pos_bytes},
                    {"buffer": 0, "byteOffset": pos_bytes, "byteLength": idx_bytes}
                ],
                "buffers": [{"byteLength": bin.len(), "uri": format!("data:application/octet-stream;base64,{b64}")}]
            })
        };
        let read = |tag: &str, json: serde_json::Value| -> Result<TriMesh, String> {
            let p = d.join(format!("{tag}.gltf"));
            std::fs::write(&p, serde_json::to_string(&json).unwrap()).unwrap();
            load_any_mesh(&p)
        };
        // 对照：同一份数据不带 sparse、类型正确时可以正常读出一个三角形。
        let ok = read("dense", build(false, false, "VEC3", "SCALAR")).unwrap();
        assert_eq!(ok.num_triangles(), 1);
        assert_eq!(ok.num_vertices(), 3);
        // sparse 在 POSITION 或 indices 任一处都必须报错，且错误信息含 "sparse"。
        for (tag, pos_sparse, idx_sparse) in [("sparse_pos", true, false), ("sparse_idx", false, true)] {
            let err = read(tag, build(pos_sparse, idx_sparse, "VEC3", "SCALAR")).unwrap_err();
            assert!(err.contains("sparse"), "{tag}: 错误应说明 sparse 不支持，实际: {err}");
        }
        // 类型校验：POSITION 非 VEC3、索引非 SCALAR 都必须明确报错。
        let err = read("pos_vec2", build(false, false, "VEC2", "SCALAR")).unwrap_err();
        assert!(err.contains("VEC3"), "POSITION 类型错误应提到 VEC3，实际: {err}");
        let err = read("idx_vec3", build(false, false, "VEC3", "VEC3")).unwrap_err();
        assert!(err.contains("SCALAR"), "索引类型错误应提到 SCALAR，实际: {err}");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 构造带索引的 `.gltf`（`positions` + `indices`，单个 TRIANGLES 图元），`nodes` 由调用方
    /// 给出（节点 0 挂 mesh 0）。`roots` 为 `Some` 时写入 `scene`/`scenes`；为 `None` 时
    /// 不写场景字段（用于测试无 `scenes` 的 glTF）。读回变换后的三角汤。
    fn load_indexed_with_nodes(
        tag: &str,
        positions: &[[f32; 3]],
        indices: &[u32],
        nodes: serde_json::Value,
        roots: Option<&[usize]>,
    ) -> TriMesh {
        let d = tmpdir(tag);
        let p = d.join("mesh.gltf");
        let mut bin = Vec::new();
        for v in positions {
            for c in v {
                bin.extend_from_slice(&c.to_le_bytes());
            }
        }
        let pos_bytes = bin.len();
        for i in indices {
            bin.extend_from_slice(&i.to_le_bytes());
        }
        let idx_bytes = bin.len() - pos_bytes;
        let total = bin.len();
        let n_pos = positions.len();
        let n_idx = indices.len();
        let b64 = base64_encode(&bin);
        let mut json = serde_json::json!({
            "asset": {"version": "2.0"},
            "nodes": nodes,
            "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "indices": 1, "mode": 4}]}],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "count": n_pos, "type": "VEC3"},
                {"bufferView": 1, "componentType": 5125, "count": n_idx, "type": "SCALAR"}
            ],
            "bufferViews": [
                {"buffer": 0, "byteOffset": 0, "byteLength": pos_bytes},
                {"buffer": 0, "byteOffset": pos_bytes, "byteLength": idx_bytes}
            ],
            "buffers": [{"byteLength": total, "uri": format!("data:application/octet-stream;base64,{b64}")}]
        });
        if let Some(roots) = roots {
            json["scene"] = serde_json::json!(0);
            json["scenes"] = serde_json::json!([{"nodes": roots}]);
        }
        std::fs::write(&p, serde_json::to_string(&json).unwrap()).unwrap();
        let m = load_any_mesh(&p).unwrap();
        let _ = std::fs::remove_dir_all(&d);
        m
    }

    /// 构造只含一个三角形（3 顶点、索引 [0,1,2]）的 `.gltf` 并读取为三角汤。
    fn load_tri_with_nodes(
        tag: &str,
        positions: [[f32; 3]; 3],
        nodes: serde_json::Value,
        roots: &[usize],
    ) -> TriMesh {
        load_indexed_with_nodes(tag, &positions, &[0, 1, 2], nodes, Some(roots))
    }

    /// 测试用 base64 编码（仅测试，非生产路径）。
    fn base64_encode(bytes: &[u8]) -> String {
        const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for ch in bytes.chunks(3) {
            let b = [
                ch[0],
                *ch.get(1).unwrap_or(&0),
                *ch.get(2).unwrap_or(&0),
            ];
            let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
            out.push(T[(n >> 18) as usize & 63] as char);
            out.push(T[(n >> 12) as usize & 63] as char);
            out.push(if ch.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
            out.push(if ch.len() > 2 { T[n as usize & 63] as char } else { '=' });
        }
        out
    }

    #[test]
    fn base64_roundtrip() {
        for original in [&b"abc"[..], &b"ab"[..], &b"a"[..], &b""[..], &[0u8, 255, 128, 7][..]] {
            let enc = base64_encode(original);
            assert_eq!(base64_decode(&enc).unwrap(), original.to_vec(), "enc = {enc}");
        }
    }
}
