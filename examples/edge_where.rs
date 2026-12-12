//! 打印一阶衍射路径的命中点（诊断）。
use rart_core::geom::bvh::Occluder;
use rart_core::geom::edges;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mesh = rart_core::geom::obj::load_obj(std::path::Path::new(&a[1])).unwrap();
    let p = |s: &str| -> [f64; 3] { let v: Vec<f64> = s.split(',').map(|x| x.parse().unwrap()).collect(); [v[0], v[1], v[2]] };
    let (src, rcv) = (p(&a[2]), p(&a[3]));
    let occ = Occluder::new(&mesh);
    let ed = edges::extract_edges(&mesh, 20.0);
    let patch_self = a.get(4).map(|x| x == "patch").unwrap_or(false);
    let paths = if patch_self {
        edges::diffraction_paths_patch_self(&occ, &ed, src, rcv, 0.01, &[], true, &|_| true)
    } else {
        edges::diffraction_paths_checked(&occ, &ed, src, rcv, 0.001, &[], true, &|_| true)
    };
    println!("棱 {} 条，路径 {} 条", ed.len(), paths.len());
    for e in ed.iter() {
        println!("  棱 a={:?} b={:?} n={:.2} convex={} boundary={}", e.a, e.b, e.wedge_n, e.convex, e.boundary);
    }
    for pth in &paths {
        println!("  edge#{:2} t={:7.3} ms excess={:.4} q=({:8.4},{:8.4},{:8.4}) n={:.2}",
                 pth.edge, pth.length / 343.0 * 1e3, pth.excess,
                 pth.point[0], pth.point[1], pth.point[2], pth.wedge_n);
    }
}
