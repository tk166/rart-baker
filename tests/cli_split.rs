//! 门禁测试（`PLAN22_6 Phase 3 / S1-C`）：
//! 确认 `rart-baker` 与 `rart-eval` 二进制职责完全隔离。

use std::process::Command;

const BAKER_CMDS: &[&str] = &[
    "build", "preflight", "art", "modart", "bake", "gate", "report", "stages",
    "inspect", "repair", "dedupe", "cavity", "from-raves",
];

const EVAL_CMDS: &[&str] = &[
    "eval", "echo", "compare", "sim-rs", "sim-rt",
    "verify", "solve", "integrate", "t60", "bench-lu", "fem", "early", "latet60",
];

fn extract_listed_commands(help_out: &str) -> Vec<String> {
    help_out
        .lines()
        .filter(|l| l.starts_with("  ") && !l.starts_with("  rart-") && !l.starts_with("  生产") && !l.starts_with("  评测"))
        .filter_map(|l| l.split_whitespace().next())
        .map(str::to_string)
        .collect()
}

#[test]
fn rart_baker_help_lists_only_13_production_commands() {
    let out = Command::new(env!("CARGO_BIN_EXE_rart-baker"))
        .arg("--help")
        .output()
        .expect("run rart-baker --help");
    assert!(out.status.success(), "rart-baker --help failed: {:?}", out.status);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let listed = extract_listed_commands(&stdout);
    for &c in BAKER_CMDS {
        assert!(listed.iter().any(|x| x == c), "rart-baker --help missing `{c}`; got {listed:?}");
    }
    for &c in EVAL_CMDS {
        assert!(!listed.iter().any(|x| x == c), "rart-baker --help must NOT list eval cmd `{c}`");
    }
    assert_eq!(listed.len(), BAKER_CMDS.len(), "expected exactly 13 commands, got {listed:?}");
}

#[cfg(feature = "eval")]
#[test]
fn rart_eval_help_lists_only_13_eval_commands() {
    let out = Command::new(env!("CARGO_BIN_EXE_rart-eval"))
        .arg("--help")
        .output()
        .expect("run rart-eval --help");
    assert!(out.status.success(), "rart-eval --help failed: {:?}", out.status);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let listed = extract_listed_commands(&stdout);
    for &c in EVAL_CMDS {
        assert!(listed.iter().any(|x| x == c), "rart-eval --help missing `{c}`; got {listed:?}");
    }
    for &c in BAKER_CMDS {
        assert!(!listed.iter().any(|x| x == c), "rart-eval --help must NOT list baker cmd `{c}`");
    }
    assert_eq!(listed.len(), EVAL_CMDS.len(), "expected exactly 13 commands, got {listed:?}");
}

#[test]
fn cross_invocation_returns_exit_2_with_migration_hint() {
    let out = Command::new(env!("CARGO_BIN_EXE_rart-baker"))
        .arg("sim-rt")
        .output()
        .expect("run rart-baker sim-rt");
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("rart-eval"), "expected migration hint to rart-eval, got: {stderr}");

    #[cfg(feature = "eval")]
    {
        let out2 = Command::new(env!("CARGO_BIN_EXE_rart-eval"))
            .arg("build")
            .output()
            .expect("run rart-eval build");
        assert_eq!(out2.status.code(), Some(2));
        let stderr2 = String::from_utf8_lossy(&out2.stderr);
        assert!(stderr2.contains("rart-baker"), "expected migration hint to rart-baker, got: {stderr2}");
    }
}
