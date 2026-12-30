//! 可选的低频声压模态。沿用 legacy::cmd_fem 的体素、最近三角形质心与模态阻尼口径。
use rart_core::bundle::{FemModes, Materials};
use rart_core::{fem, geom, Mesh};

pub(crate) fn solve(mesh: &Mesh, materials: &Materials) -> Result<FemModes, String> {
    const C: f64 = 343.2; // 与 ART 的传播延迟一致
    let bands = &materials.band_centers_hz;
    let rows: Vec<_> = materials.materials.values().collect();
    if bands.is_empty()
        || bands.iter().any(|b| !b.is_finite() || *b <= 0.0)
        || rows.iter().any(|m| m.absorption.len() != bands.len())
    {
        return Err("吸声系数与频带不匹配".into());
    }
    // 使用 ART 已完成绑定的材质编号，避免再次解析 OBJ 和 CSV。
    let surface = geom::MeshData {
        verts: (0..mesh.num_vertices())
            .map(|i| mesh.vertex(i).map(f64::from))
            .collect(),
        faces: mesh
            .triangles
            .chunks_exact(3)
            .map(|t| [t[0], t[1], t[2]])
            .collect(),
        patches: mesh.patch_ids.clone(),
        mats: vec![String::new(); mesh.num_triangles()],
    };
    let mut centers = Vec::with_capacity(mesh.num_triangles());
    for (i, &id) in mesh.material_ids.iter().enumerate() {
        if id as usize >= rows.len() || id > u16::MAX as u32 {
            return Err(format!("三角形 {i} 材质编号 {id} 无效"));
        }
        let [a, b, c] = surface.tri(i);
        let center: [f64; 3] = std::array::from_fn(|j| (a[j] + b[j] + c[j]) / 3.0);
        centers.push((center, id as u16));
    }
    let mat_of = |p: [f64; 3]| {
        let mut best = (f64::INFINITY, 0u16);
        for &(q, id) in &centers {
            let d = (p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2);
            if d < best.0 {
                best = (d, id);
            }
        }
        best.1
    };
    let (mask, _) = geom::voxel::air_mask_smart(&surface, [0.25; 3], 0.0)?;
    if !mask.cells.iter().any(|&active| active) {
        return Err("体素网格中没有空气".into());
    }
    let grid = fem::BrickMesh::from_mask(mask.dims, mask.origin, mask.h, mask.cells);
    let mut basis = fem::room_modes_with_materials(&grid, C, 120.0, 60, 1e-10, Some(&mat_of))?;
    // 求解器按原始频率预留色散校正余量，打包时按校正后的频率截断。
    basis.modes.retain(|mode| mode.f <= 120.0);
    if basis.modes.is_empty() {
        return Err("120 Hz 以下没有非直流模态".into());
    }
    let alpha = |id: u16, band: usize| rows[id as usize].absorption[band];
    let band_of = |f: f64| {
        let distance = |b: f64| (f.ln() - b.ln()).abs();
        (0..bands.len())
            .min_by(|&i, &j| distance(bands[i]).total_cmp(&distance(bands[j])))
            .unwrap()
    };
    let damping = basis.damping(C, &basis.wall_faces, &alpha, &band_of);
    let modes = fem::damping::to_bundle_fem_modes(&grid, &basis, &damping, 0.5);
    modes.validate()?;
    if modes.psi.iter().any(|x| !x.is_finite()) || modes.psi.iter().all(|&x| x == 0.0) {
        return Err("采样振型无效".into());
    }
    Ok(modes)
}
