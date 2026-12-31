#![cfg(feature = "eval")]

use serde_json::{json, Value};
use std::{fs, path::PathBuf, process::Command};

struct Fixture(PathBuf);
impl Fixture {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("rart-{name}-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        fs::write(
            path.join("mesh.obj"),
            "v 0 -1 0\nv 0 1 0\nv 0 1 2\nv 0 -1 2\nusemtl Surf\nf 1 2 3\nf 1 3 4\n",
        )
        .unwrap();
        fs::write(
            path.join("m.csv"),
            "Frequencies,125,250,500,1000,2000,4000\nSurf,0,0,0,0,0,0\nSurf,0,0,0,0,0,0\n",
        )
        .unwrap();
        Self(path)
    }

    fn cmd(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_rart-eval"));
        cmd.current_dir(&self.0);
        cmd
    }

    fn batch(&self, mut cfg: Value) -> std::process::Output {
        cfg["mesh"] = json!("mesh.obj");
        cfg["materials"] = json!("m.csv");
        cfg["jobs"] = json!([{"src":[3,2,1],"rcv":[3,-2,1],"out":"batch.wav"}]);
        fs::write(self.0.join("batch.json"), cfg.to_string()).unwrap();
        self.cmd()
            .args(["sim-rs-batch", "batch.json"])
            .output()
            .unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn diffraction_speed_is_used_by_both_commands() {
    let f = Fixture::new("speed");
    for c in [341.81, 343.0] {
        let batch = f.batch(json!({"sound_speed":c,"diffraction":0.0}));
        assert!(
            batch.status.success(),
            "{}",
            String::from_utf8_lossy(&batch.stderr)
        );
        let single = f
            .cmd()
            .args([
                "sim-rs",
                "mesh.obj",
                "--materials",
                "m.csv",
                "--src",
                "3,2,1",
                "--rcv",
                "3,-2,1",
                "--fs",
                "44100",
                "--duration",
                "0.05",
                "--diffraction",
                "0",
                "--sound-speed",
                &c.to_string(),
                "-o",
                "single.wav",
            ])
            .output()
            .unwrap();
        assert!(
            single.status.success(),
            "{}",
            String::from_utf8_lossy(&single.stderr)
        );
        let read = |file| fs::read(f.0.join(file)).unwrap();
        assert_eq!(read("batch.wav"), read("single.wav"));
        let meta: Value = serde_json::from_slice(&read("batch.wav.meta.json")).unwrap();
        let r = &meta["result"];
        assert!((r["direct_ms"].as_f64().unwrap() - 4000.0 / c).abs() < 0.0001);
        assert_eq!(r["diff_refl"], 1);
    }
    assert_eq!(f.batch(json!({"sound_speed":0})).status.code(), Some(2));
}

#[test]
fn budget_is_visible_even_without_sidecars() {
    let f = Fixture::new("budget");
    fs::write(
        f.0.join("mesh.obj"),
        "v 0 -5 0\nv 0 5 0\nv 0 5 4\nv 6 -5 0\nv 6 5 0\nv 6 5 4\nusemtl Surf\nf 1 2 3\nf 4 5 6\n",
    )
    .unwrap();
    let r = f.batch(json!({"order":3,"node_budget":1,"write_meta":false}));
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    let summary: Value = serde_json::from_slice(&r.stdout).unwrap();
    assert_eq!(summary["truncated_jobs"], 1);
    assert_eq!(summary["truncated_job_indices"], json!([0]));
}
