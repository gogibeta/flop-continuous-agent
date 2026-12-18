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
#[test]
fn simulate_writes_catalog_cheapest_and_dashboard_bridge() {
    let root = std::env::temp_dir().join(format!("flop-it-dash-{}", std::process::id()));
    let agent01 = root.join("flop-agent");
    std::fs::create_dir_all(&agent01).unwrap();
    // dashboard.py bridge stub: master signature status/index/log
    std::fs::write(
        agent01.join("dashboard.py"),
        "import sys\nopen(sys.argv[2],'w').write('<html>generated-by-dashboard-py</html>')\n",
    )
    .unwrap();
    let out = Command::new(bin())
        .args(["simulate", "--cycles", "1", "--root", root.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    let index = std::fs::read_to_string(agent01.join("dashboard/index.html")).unwrap();
    assert!(index.contains("generated-by-dashboard-py"), "dashboard.py bridge ran");
    // catalog pick fixture -> choices state file (master names)
    let choices = std::fs::read_to_string(agent01.join("state/catalog-choices.json")).unwrap();
    assert!(choices.contains("miner000"), "catalog choices: {}", choices);
    // cheapest.json master shape for dashboard.py
    let cheapest = std::fs::read_to_string(agent01.join("state/cheapest.json")).unwrap();
    assert!(cheapest.contains("cheapest_le_cap"), "cheapest shape: {}", &cheapest[..200.min(cheapest.len())]);
    assert!(agent01.join("state/live-pick.json").exists());
    assert!(agent01.join("state/mailbox-offers.json").exists());
}
#[test]
fn hourly_reclaim_dry_run_reports_all_agents() {
    let root = std::env::temp_dir().join(format!("flop-it-hourly-{}", std::process::id()));
    for n in [1u32, 6, 7, 8, 10] {
        let dir = if n == 1 { root.join("flop-agent") } else { root.join(format!("flop-agent-{:02}", n)) };
        std::fs::create_dir_all(dir.join("state")).unwrap();
        std::fs::create_dir_all(dir.join("keys")).unwrap();
    }
    let out = Command::new(bin())
        .args([
            "reclaim",
            "--hourly",
            "--staging",
            "--dry-run",
            "--root",
            root.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(out.status.success(), "{}", text);
    assert_eq!(text.matches("dry-run").count(), 5, "one line per agent: {}", text);
    assert!(text.contains("hourly scan/reclaim done"));
}
#[test]
fn run_refuses_when_daemon_flock_held_externally() {
    // Hold flop-fleetd.lock with an external flock(2) holder (as a
    // shell daemon would); `run` must exit instead of overlapping.
    let root = std::env::temp_dir().join(format!(
        "flop-it-lock-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let lock_path = root.join("flop-fleetd.lock");
    let mut holder = Command::new("python3")
        .args([
            "-c",
            &format!(
                "import fcntl,time; f=open({:?},'w'); fcntl.flock(f,fcntl.LOCK_EX); print('held',flush=True); time.sleep(30)",
                lock_path.to_str().unwrap()
            ),
        ])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    // wait until holder has the lock
    let mut held = false;
    for _ in 0..50 {
        std::thread::sleep(std::time::Duration::from_millis(100));
        if lock_path.exists() {
            // probe: flock -n should fail while held
            let probe = Command::new("flock")
                .args(["-n", lock_path.to_str().unwrap(), "true"])
                .output()
                .unwrap();
            if !probe.status.success() {
                held = true;
                break;
            }
        }
    }
    assert!(held, "external holder acquired flock");
    let out = Command::new(bin())
        .args([
            "run",
            "--staging",
            "--no-spend",
            "--cycles",
            "1",
            "--root",
            root.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let _ = holder.kill();
    assert!(!out.status.success(), "second daemon must refuse");
    let err = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(err.contains("another daemon already holds"), "stderr: {}", err);
}
#[test]
fn self_test_reports_auto_escalation_rung() {
    // Seeded ladder state + auto flag must surface in self-test
    // (deploy verification path; no spend, staging root only).
    let root = std::env::temp_dir().join(format!("flop-it-esc-{}", std::process::id()));
    for (dir, rung) in [("flop-agent", 1), ("flop-agent-06", 0)] {
        let state = root.join(dir).join("state");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::create_dir_all(root.join(dir).join("keys")).unwrap();
        std::fs::write(state.join("multi_turn_mode"), "auto\n").unwrap();
        std::fs::write(
            state.join("escalation.json"),
            format!("{{\"rung\":{},\"ema_latency_secs\":103.0,\"seed_reason\":\"test\"}}", rung),
        )
        .unwrap();
    }
    let out = Command::new(bin())
        .args(["self-test", "--staging", "--root", root.to_str().unwrap()])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(out.status.success(), "{}", text);
    assert!(text.contains("escalation18dec: auto ladder"), "{}", text);
    assert!(text.contains("multi_turn_mode=Auto escalation rung=1"), "{}", text);
    assert!(text.contains("multi_turn_mode=Auto escalation rung=0"), "{}", text);
    assert!(text.contains("target_gn=4000000"), "rung1 target: {}", text);
}
