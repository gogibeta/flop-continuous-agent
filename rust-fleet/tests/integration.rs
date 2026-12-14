//! Integration: run the built binary against staging fixtures only.
//! No network, no spend, no claim.
use std::process::Command;

fn bin() -> String {
    env!("CARGO_BIN_EXE_flop-fleetd").to_string()
}
#[test]
fn self_test_and_simulate_and_bench() {
    let root = std::env::temp_dir().join(format!("flop-it-{}", std::process::id()));
    let out = Command::new(bin())
        .args(["self-test", "--staging", "--root", root.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    assert!(String::from_utf8_lossy(&out.stdout).contains("self-test PASS"));

    let sim_root = std::env::temp_dir().join(format!("flop-it-sim-{}", std::process::id()));
    let out = Command::new(bin())
        .args(["simulate", "--cycles", "2", "--root", sim_root.to_str().unwrap()])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(out.status.success(), "{}", text);
    assert!(text.contains("all refused"), "{}", text);
    // status.json written per agent, fleet payload shape present
    assert!(sim_root.join("flop-agent/dashboard/status.json").exists());
    assert!(sim_root.join("flop-agent-10/dashboard/status.json").exists());

    let out = Command::new(bin()).arg("cpu-bench").output().unwrap();
    assert!(out.status.success());
}
#[test]
fn staging_refuses_live_root() {
    let out = Command::new(bin())
        .args(["self-test", "--staging", "--root", "/opt"])
        .output()
        .unwrap();
    assert!(!out.status.success());
}
