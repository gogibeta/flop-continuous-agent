#![recursion_limit = "256"]
//! flop-fleetd — Rust fleet daemon for the FLOP testnet continuous agents.
//! Default-safe: staging/dry-run/no-spend unless explicitly confirmed.
//! Live spend requires --confirm-spend AND env CONFIRM_SPEND=yes AND a
//! non-staging root. Never in tests.
mod balance_mode;
mod candidates;
mod config;
mod dashboard;
mod engine;
mod escalation;
mod faucet;
mod faucet_native;
mod fee;
mod guards;
mod health;
mod http;
mod keystore;
mod ops;
mod prompt_pool;
mod reclaim_native;
mod registry;
mod rpc_pool;
mod session;
mod state;
mod surge;
mod util;

use config::{discover_agent, discover_agents, process_env_map, FleetConfig, Guards};
use engine::Engine;
use http::FixtureTransport;
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn usage() -> &'static str {
    "flop-fleetd <command> [options]\n\
     Commands:\n\
       run                 fleet daemon (agent cycles + faucet shots + sniper)\n\
       once --agent N      one agent cycle (--dry-run default-safe)\n\
       dashboard           dashboard HTTP server (Basic Auth)\n\
       fee-sniper          fee-dip early-wake poller (--once for one poll)\n\
       watchdog            supervision scan (--execute to revive; staging=report-only)\n\
       reclaim --agent N   reclaim scan (--dry-run default; --live per state/reclaim_native_mode node|shadow|native)\n\
       reclaim --hourly    hourly scan+reclaim all agents once (watchdog parity)\n\
       self-test           config/guard check, no network, no spend\n\
       mode-check          pure BalanceMode resolve (no writes): --balance X [--locked Y|--locked-unknown] [--prev MODE] [--approved] [--session-sdk]\n\
       simulate            staging simulation: AGENT_COUNT agents (default 10) vs fixtures\n\
       cpu-bench           guard/candidate hot-loop benchmark\n\
     Options:\n\
       --root DIR          fleet root containing flop-agent[-NN] (default /opt)\n\
       --staging           staging mode: separate root required, spend/claim forbidden\n\
       --dry-run           plan only\n\
       --no-spend          forbid spend/claim execution\n\
       --confirm-spend     with env CONFIRM_SPEND=yes enables live spend (non-staging only)\n\
       --port N            dashboard port (default 18080 staging / 8080 live)\n\
       --bind ADDR         dashboard bind (default 127.0.0.1)\n\
       --interval SECS     loop interval (default 120)\n\
       --cycles N          run/simulate cycles (default: run=forever, simulate=3)\n"
}

#[derive(Debug, Default)]
struct Args {
    cmd: String,
    root: Option<PathBuf>,
    staging: bool,
    dry_run: bool,
    no_spend: bool,
    confirm_spend: bool,
    agent: Option<u32>,
    port: Option<u16>,
    bind: Option<String>,
    interval: Option<u64>,
    cycles: Option<u64>,
    once: bool,
    balance: Option<f64>,
    locked: f64,
    locked_unknown: bool,
    prev_mode: Option<String>,
    approved: bool,
    session_sdk: bool,
    execute: bool,
    live: bool,
    hourly: bool,
}
fn parse_args() -> Args {
    let mut a = Args::default();
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < argv.len() {
        match argv[i].as_str() {
            "--staging" => a.staging = true,
            "--dry-run" => a.dry_run = true,
            "--no-spend" => a.no_spend = true,
            "--confirm-spend" => a.confirm_spend = true,
            "--once" => a.once = true,
            "--balance" => { i += 1; a.balance = argv.get(i).and_then(|v| v.parse().ok()); }
            "--locked" => { i += 1; a.locked = argv.get(i).and_then(|v| v.parse().ok()).unwrap_or(0.0); }
            "--locked-unknown" => a.locked_unknown = true,
            "--prev" => { i += 1; a.prev_mode = argv.get(i).cloned(); }
            "--approved" => a.approved = true,
            "--session-sdk" => a.session_sdk = true,
            "--execute" => a.execute = true,
            "--live" => a.live = true,
            "--hourly" => a.hourly = true,
            "--root" => {
                i += 1;
                a.root = argv.get(i).map(PathBuf::from);
            }
            "--agent" => {
                i += 1;
                a.agent = argv.get(i).and_then(|v| v.parse().ok());
            }
            "--port" => {
                i += 1;
                a.port = argv.get(i).and_then(|v| v.parse().ok());
            }
            "--bind" => {
                i += 1;
                a.bind = argv.get(i).cloned();
            }
            "--interval" => {
                i += 1;
                a.interval = argv.get(i).and_then(|v| v.parse().ok());
            }
            "--cycles" => {
                i += 1;
                a.cycles = argv.get(i).and_then(|v| v.parse().ok());
            }
            "-h" | "--help" | "help" => {
                print!("{}", usage());
                std::process::exit(0);
            }
            other if a.cmd.is_empty() && !other.starts_with('-') => a.cmd = other.to_string(),
            other => {
                eprintln!("unknown arg: {}\n{}", other, usage());
                std::process::exit(2);
            }
        }
        i += 1;
    }
    a
}

fn build_config(args: &Args) -> FleetConfig {
    let env = process_env_map();
    let root = args
        .root
        .clone()
        .or_else(|| env.get("FLOP_FLEET_BASE").map(PathBuf::from))
        .unwrap_or_else(|| {
            if args.staging {
                PathBuf::from("staging-root")
            } else {
                PathBuf::from("/opt")
            }
        });
    // Staging must never point at the live root.
    if args.staging && root == PathBuf::from("/opt") {
        eprintln!("refusing: --staging with live root /opt; pass --root <staging dir>");
        std::process::exit(2);
    }
    let agents: Vec<_> = discover_agents(&root, &env);
    // Guards: agent-01 run-loop exports are the fleet template, env wins.
    let mut guard_env = agents
        .first()
        .map(|a| a.env.clone())
        .unwrap_or_default();
    for (k, v) in &env {
        guard_env.insert(k.clone(), v.clone());
    }
    let mut guards = Guards::from_env_map(&guard_env);
    // Escrow cap is per-agent (each run-loop.sh); the fleet-global
    // value stays the 2.5 default so agent-01's funded 5.0 can
    // never become every agent's cap via guard_env.
    guards.escrow_cap = 2.5;
    // Same anti-leak rule for funded-SDK caps: agent-01's run-loop
    // SDK_FEE_MAX_FLOP=1.25 / SDK_MAX_MULT=100 must never become
    // fleet-wide; per-agent values ride guards_for()/agent_guards().
    guards.sdk_fee_max = 1.0;
    guards.sdk_ceiling_mult_refuse = 85.0;
    let confirm_spend = args.confirm_spend
        && env.get("CONFIRM_SPEND").map(|v| v == "yes").unwrap_or(false);
    FleetConfig {
        root,
        staging: args.staging,
        dry_run: args.dry_run,
        no_spend: args.no_spend,
        confirm_spend,
        dashboard_port: args.port.unwrap_or(if args.staging { 18080 } else { 8080 }),
        dashboard_bind: args.bind.clone().unwrap_or_else(|| "127.0.0.1".into()),
        loop_interval_secs: args.interval.unwrap_or(120),
        rpc_url: env
            .get("FLOP_RPC_URL")
            .cloned()
            .unwrap_or_else(|| "wss://flop-testnet-rpc.publicnode.com".into()),
        rpc_urls: env
            .get("FLOP_RPC_URLS")
            .map(|v| v.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect())
            .unwrap_or_default(),
        guards,
        agents,
    }
}

fn self_test(cfg: &FleetConfig) -> i32 {
    let mut ok = true;
    println!("flop-fleetd self-test");
    println!("  root: {}", cfg.root.display());
    println!(
        "  mode: staging={} dry_run={} no_spend={} confirm_spend={} spend_allowed={}",
        cfg.staging, cfg.dry_run, cfg.no_spend, cfg.confirm_spend, cfg.spend_allowed()
    );
    let g = &cfg.guards;
    println!(
        "  guards: attempts/day={} fleet_default_escrow_cap={} reserve={} (bootstrap {} <{}) fee_max={} sdk_fee_max_default={} ratio<={} ceiling_refuse>={}x sdk_ceiling_default>{}x floor={}/{} max_tokens={} wrapper_timeout={}s fleet_concurrent={}",
        g.max_attempts_per_day, g.escrow_cap, g.reserve, g.bootstrap_reserve,
        g.bootstrap_balance_below, g.fee_max, g.sdk_fee_max, g.fee_ratio_max, g.ceiling_mult_refuse, g.sdk_ceiling_mult_refuse,
        g.funded_floor, g.low_balance_floor, g.max_tokens, g.wrapper_timeout_secs,
        g.fleet_max_concurrent
    );
    for e in g.validate() {
        println!("  GUARD ERROR: {}", e);
        ok = false;
    }
    for a in &cfg.agents {
        let exists = a.base_dir.exists();
        println!(
            "  {} dir={} exists={} address={} keystore_exists={} low_balance={}",
            a.label(),
            a.base_dir.display(),
            exists,
            if a.address.is_empty() { "(unset)" } else { crate::util::truncate_chars(&a.address, 12) },
            a.keystore.exists(),
            a.low_balance_enabled
        );
        println!(
            "    caps: escrow_cli={} escrow_sdk={} fee_cli={} fee_sdk={} ceiling_cli=>={}x ceiling_sdk=>{}x (per-agent own run-loop only; sdk caps effective funded-sdk mode only) funded_sdk_approved={} max_parallel={}",
            guards::effective_escrow_cap(a.escrow_cap, false),
            guards::effective_escrow_cap(a.escrow_cap, true),
            g.fee_max.min(1.0),
            a.sdk_fee_max,
            g.ceiling_mult_refuse,
            a.sdk_ceiling_mult,
            a.funded_sdk_approved,
            a.max_parallel
        );
        for e in cfg.guards_for(a).validate() {
            println!("  GUARD ERROR {}: {}", a.label(), e);
            ok = false;
        }
        let rflag = std::fs::read_to_string(a.state_dir().join("reclaim_native_mode")).ok();
        println!(
            "    reclaim_mode={} (flag file state/reclaim_native_mode, env FLOP_RECLAIM_MODE, default node)",
            reclaim_native::resolve_mode(
                rflag.as_deref(),
                a.env.get("FLOP_RECLAIM_MODE").map(|s| s.as_str())
            )
            .label()
        );
        let esc = std::fs::read_to_string(a.state_dir().join("escalation.json")).ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .map(|v| escalation::Escalation::from_json(&v)).unwrap_or_default();
        println!("    multi_turn_mode={:?} escalation rung={} turns={} target_gn={:.0} ema_latency={:.0}s parallel_unlocked={}",
            escalation::parse_flag(&std::fs::read_to_string(a.state_dir().join("multi_turn_mode")).unwrap_or_default()),
            esc.rung, escalation::rung(esc.rung).turns, escalation::rung(esc.rung).target_gn, esc.ema_latency_secs, esc.parallel_unlocked);
        let flag = std::fs::read_to_string(a.state_dir().join("faucet_native_mode")).ok();
        let sflag = std::fs::read_to_string(a.state_dir().join("session_open_mode")).ok();
        println!(
            "    session_open_mode={} (flag file state/session_open_mode, env FLOP_SESSION_MODE, default cli; sdk = funded-only bridge, per-agent ceiling above)",
            if session::resolve_session_sdk(sflag.as_deref(), a.env.get("FLOP_SESSION_MODE").map(|s| s.as_str())) { "sdk" } else { "cli" }
        );
        println!(
            "    faucet_mode={} (flag file state/faucet_native_mode, env FLOP_FAUCET_MODE, default node)",
            faucet::resolve_mode(
                flag.as_deref(),
                a.env.get("FLOP_FAUCET_MODE").map(|s| s.as_str())
            )
            .label()
        );
    }
    // Migration warn-only report (repo-owner report): per-agent
    // flag/config drift is surfaced, never fails self-test/setup.
    let mut mig_warns = 0usize;
    let mut mig = |msg: String| { mig_warns += 1; println!("  MIGRATION WARN: {}", msg); };
    let env_map: std::collections::BTreeMap<String, String> = std::env::vars().collect();
    if let Some(want) = config::agent_count(&env_map) {
        if want as usize != cfg.agents.len() {
            mig(format!("AGENT_COUNT={} but {} agent dir(s) discovered under {} (existing dirs win; run setup to add)", want, cfg.agents.len(), cfg.root.display()));
        }
    }
    for a in &cfg.agents {
        let label = a.label();
        for (flag, valid) in [("session_open_mode", &["cli", "sdk"][..]),
                              ("faucet_native_mode", &["native", "node", "shadow"][..]),
                              ("reclaim_native_mode", &["native", "node", "shadow"][..])] {
            match std::fs::read_to_string(a.state_dir().join(flag)) {
                Ok(v) if valid.contains(&v.trim()) => {}
                Ok(v) => mig(format!("{} {}='{}' not one of {:?}", label, flag, v.trim(), valid)),
                Err(_) => mig(format!("{} missing state/{} (default applies; set explicitly on migration)", label, flag)),
            }
        }
        let smode = std::fs::read_to_string(a.state_dir().join("session_open_mode")).unwrap_or_default();
        if a.funded_sdk_approved && smode.trim() != "sdk" {
            mig(format!("{} FUNDED_SDK_APPROVED=1 but session_open_mode='{}' (SDK caps inert until sdk)", label, smode.trim()));
        }
        if !a.funded_sdk_approved && (a.max_parallel > 1 || a.escrow_cap > 2.5) {
            mig(format!("{} not funded-sdk approved but max_parallel={} escrow_cap={} configured (effective caps stay 2.5/parallel 1)", label, a.max_parallel, a.escrow_cap));
        }
        if !a.state_dir().join("agent_name").exists() {
            mig(format!("{} no state/agent_name (dashboard shows Agent {:02}; set AGENT_{:02}_NAME)", label, a.num, a.num));
        }
        for f in ["run-settled-session.sh", "reclaim-timeout.mjs", "dashboard.py"] {
            match std::fs::read_to_string(a.base_dir.join(f)) {
                Ok(t) if t.contains("PLACE_YOUR") || t.contains("YOUR_WALLET_ADDRESS") =>
                    mig(format!("{} {} still contains identity placeholders (re-run setup; bridges read keys/.identity)", label, f)),
                Ok(_) => {}
                Err(_) => mig(format!("{} missing {} (re-run setup)", label, f)),
            }
        }
        if let Ok(t) = std::fs::read_to_string(a.state_dir().join("known_channels.json")) {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&t) {
                let missing = v.as_array().map(|arr| arr.iter()
                    .filter(|e| e.get("escrowFlop").is_none() || e.get("deadline_at").is_none())
                    .count()).unwrap_or(0);
                if missing > 0 {
                    mig(format!("{} {} known channel(s) missing escrow/deadline (enriched on next reclaim read; relief budget needs escrow)", label, missing));
                }
            }
        }
    }
    if let Some(first) = cfg.agents.first() {
        if !first.base_dir.join(".dashboard_pw_hash").exists() {
            mig("dashboard password hash missing (.dashboard_pw_hash in first agent dir)".into());
        }
    }
    println!("  migration warnings: {} (warn-only)", mig_warns);
    // guard math spot checks (same values as unit tests)
    assert_eq!(guards::effective_reserve(g, Some(0.85)), 0.05);
    assert!(guards::ceiling_refuse(g, Some(49.0)));
    assert!(guards::ceiling_refuse(g, None), "fail-closed");
    assert!(!guards::ceiling_refuse_path(g, Some(85.0), true));
    assert!(guards::ceiling_refuse_path(g, Some(85.01), true));
    // Funded SDK raise matrix (#118): 110x/1.38 ok, 111x/1.39 refuse, cli unchanged.
    let mut raised = g.clone();
    raised.sdk_ceiling_mult_refuse = 110.0;
    raised.sdk_fee_max = 1.38;
    raised.fee_max = 1.38;
    assert!(!guards::ceiling_refuse_path(&raised, Some(110.0), true));
    assert!(guards::ceiling_refuse_path(&raised, Some(110.01), true));
    assert!(!guards::fee_too_high(&raised, 5.0, Some(1.32396)));
    assert!(guards::fee_too_high(&raised, 5.0, Some(1.39)));
    // #118 fee-loss trap spot check (live 20 Dec agent-01 numbers).
    assert!(!guards::fee_loss_budget_exhausted_above_floor(18.409258, Some(19.597417), Some(10.0), Some(110.0), false));
    assert!(guards::fee_loss_budget_exhausted_above_floor(40.0, Some(100.0), Some(10.0), Some(110.0), false));
    assert!(guards::ceiling_refuse_path(&raised, Some(49.0), false));
    println!(
        "  opt16dec: signed-offer-first catalog<={}x-or-{}/day force<={}x high_mult>{}x budget={}/day breaker={}s probe=1 reclaim_defer bal>={} mult>{}x age<=12h spec_pin={}",
        guards::CATALOG_MAX_MULT, guards::CATALOG_HIGH_MULT_DAILY_BUDGET,
        guards::FORCE_MAX_MULT, guards::HIGH_MULT_THRESHOLD,
        guards::HIGH_MULT_ATTEMPT_BUDGET, g.consec_fail_pause_secs,
        guards::RECLAIM_DEFER_MIN_BALANCE, guards::RECLAIM_DEFER_MULT,
        reclaim_native::SPEC_VERSION
    );
    println!(
        "  opt22dec: cli=0.13.0 sdk=0.18.0 runtime={} text_turn=255s wrapper={}s ip_budget={}/day range={}/day cooldown={}s never_ack_cool={}m pending_ack_stale={}s force<={}x starter=5",
        reclaim_native::SPEC_VERSION, g.wrapper_timeout_secs,
        faucet::IP_GRANTS_PER_DAY, faucet::IP_RANGE_GRANTS_PER_DAY,
        faucet::IP_GRANT_COOLDOWN_SECS, guards::NEVER_ACK_COOLDOWN_MINS,
        guards::PENDING_ACK_STALE_SECS, guards::FORCE_MAX_MULT
    );
    assert!(g.wrapper_timeout_secs >= 300, "outer timeout covers 255s text turn");
    assert!(faucet::is_ip_daily_budget("ip_daily_budget"));
    assert!(!faucet::is_ip_lock("ip_daily_budget"), "budget never rotates egress");
    assert!(guards::is_never_ack_error("ack_timeout"));
    assert!(!guards::counts_toward_blacklist(255, ""), "slow reply not blacklisted");
    assert!(!guards::catalog_allowed(Some(100.0), 2));
    assert!(!guards::force_allowed(Some(100.0)));
    assert!(guards::high_mult_budget_exhausted(Some(100.0), 200));
    // Wallet lifecycle modes (17 Dec 2026) spot checks.
    assert_eq!(balance_mode::resolve(None, Some(50.0), 0.0, false, false, true).mode, balance_mode::BalanceMode::FundedCli, "friend bal50 approved=0 never SDK");
    assert_eq!(balance_mode::resolve(Some(balance_mode::BalanceMode::FundedSdk), Some(2.999999), 0.0, false, true, true).mode, balance_mode::BalanceMode::Bootstrap, "sdk hard-off below 3.0");
    assert_eq!(balance_mode::resolve(Some(balance_mode::BalanceMode::DipQueue), Some(1.10), 0.0, false, false, false).mode, balance_mode::BalanceMode::Bootstrap);
    println!("  lifecycle17dec: dip-queue <0.90 enter / >=1.10 exit, bootstrap 0.90-3.0, funded-cli >=3.0 exit <2.60, funded-sdk >=3.0+approved(own run-loop)+session sdk hard-off <3.0; caps sdk-only escrow<=27 ceiling (adaptive sizing) fee<=1.38 ceil<=110x #118 else 2.5/1.0/49x; sniper wakes all dip-queue; starter onboarding bootstrap-sized until first settle; stuck wallets kept (no replacement)");
    println!("  escalation: auto ladder rungs 0:4t/full40k/2400s/7.5MGn 1:5t/full40k/2400s/9.375M 2:8t/full40k/3600s/10M 3:12t/full40k/3600s/15M 4:16t/full40k/3600s/20M 5:24t/36k/3600s/25M 6:30t/36k/3600s/40M; full-context tariff escrow ratio-exempt (see README tariff note); clean +1 settle-fail -2 turn-fail -1; parallel funded<=6 friends<=3 fleet<=16");
    assert_eq!(escalation::parse_flag("garbage"), escalation::FlagMode::Auto);
    assert_eq!(escalation::turns_eff(8, 1024, None, 1200, 103.0), 3, "old canary truncation reproduced");
    assert_eq!(escalation::turns_eff(12, 1024, None, 3600, 103.0), 12);
    println!("  max108/#118: cap110x funded fee<=1.38 (above skip zero-burn), high-mult budget 200/day spacing 0, fee-loss funded max(min(40,80% bal),ledger+80%(bal-10)) cap40/day friends min(40,80% bal), breaker 3/600s, parallel funded<=6 friends<=3, rung floor funded2/friends1, balance floor funded10/friends3");
    println!("  guard math spot checks: ok");
    println!("  reliability98: composite mailbox score settled/(settled+timeout+voided+force-expired+0.25*offer-open-failed) ranks all sorts, recent-paid<30m tier in ladder sort, fraud-upheld hard gate, fleet-shared miner outcomes + 2h turn/settle hard-fail cooldown, reserve covers up to 3 parked reclaims at 125x clamp");
    println!("self-test {}", if ok { "PASS" } else { "FAIL" });
    if ok {
        0
    } else {
        1
    }
}

/// Fixture routes for simulation: mailbox 300 offers, mintfleet, live-pick.
fn fixture_transport() -> Arc<FixtureTransport> {
    let mut offers = Vec::new();
    for i in 0..300 {
        let model = if i % 3 == 0 {
            "qwen/qwen3-14b"
        } else if i % 3 == 1 {
            "qwen/qwen3-8b"
        } else {
            "qwen/qwen3-4b"
        };
        offers.push(json!({
            "offer": {"miner": format!("miner{:03}", i), "modelHash": format!("hash{}", i % 3),
                      "minEscrow": 0.5 + (i % 20) as f64 * 0.1, "maxDuration": 1200},
            "endpoint": format!("https://miner{:03}.example", i),
            "model": model,
            "reliability": {"settledCount": 600, "timeoutCount": 40,
                            "recentPaidSettlementAt": util::now_epoch() - 600}
        }));
    }
    // mailbox pages: offset slices are simulated by returning all 300 once
    // (cache collapses; page loop breaks when page <100 is false... serve
    // 100-row pages keyed by offset substring)
    let page = |off: usize| -> String {
        json!({"data": offers[off..(off + 100).min(offers.len())].to_vec()}).to_string()
    };
    Arc::new(FixtureTransport::new(vec![
        ("offset=200".into(), 200, page(200)),
        ("offset=100".into(), 200, page(100)),
        ("offset=0".into(), 200, page(0)),
        (
            "mintfleet".into(),
            200,
            json!({"freeFlop": 41.91, "agentVoucher": 11.64, "refillUnlocked": true,
                   "feeMultiplier": 7.5, "feePaused": false, "nextAction": "spend"})
            .to_string(),
        ),
        (
            "live.138".into(),
            200,
            json!({"miner":"miner000","endpoint":"https://miner000.example",
                   "model":"qwen/qwen3-14b","network_open_fee_flop_now":0.09,
                   "min_escrow_flop":0.5,"waiting":0,"in_progress":0})
            .to_string(),
        ),
        (
            "flop-catalog.firstset.xyz/v1/pick".into(),
            200,
            json!({"pick":{"account":"miner000","origin":"https://miner000.example",
                   "ready24h":0.9,"modelHash":"hash0","latencyMs":100,
                   "price":{"minEscrow":0.5,"maxDuration":1200}},
                   "fallbacks":[]})
            .to_string(),
        ),
        (
            "flop-catalog.firstset.xyz/v1/miners".into(),
            200,
            json!({"miners":[]}).to_string(),
        ),
        (
            "flopmesh.com/api/miners".into(),
            200,
            json!({"data":[]}).to_string(),
        ),
        (
            "flopmesh.com/api/session-offers".into(),
            200,
            json!({"data":[]}).to_string(),
        ),
        (
            "flopscan.io/api/accounts".into(),
            200,
            json!({"error":"fixture flap"}).to_string(),
        ),
        (
            "flopscan.io/api/miners".into(),
            200,
            json!({"isActive": true, "calibration": {"capGflopsPerSec": 50000},
                   "recentSessions": []})
            .to_string(),
        ),
    ]))
}

fn simulate(args: &Args) -> i32 {
    let root = args
        .root
        .clone()
        .unwrap_or_else(|| std::env::temp_dir().join(format!("flop-sim-{}", util::rand_u64())));
    // build staging agent dirs with fixture state (no keys, no secrets)
    let sim_count = config::agent_count(&std::env::vars().collect()).unwrap_or(10);
    for n in 1..=sim_count as u32 {
        let dir = FleetConfig::agent_dir(&root, n);
        let _ = std::fs::create_dir_all(dir.join("state"));
        let _ = std::fs::create_dir_all(dir.join("keys"));
        let _ = std::fs::create_dir_all(dir.join("dashboard"));
        let _ = std::fs::create_dir_all(dir.join("logs"));
        let addr = format!("simAgent{:02}xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx", n);
        let _ = std::fs::write(dir.join("keys/.identity"), format!("{}\n", addr));
        let bal = if n <= 2 { "41.910000" } else if n <= 6 { "0.850000" } else { "3.790000" };
        let _ = std::fs::write(dir.join("state/balance"), bal);
        if n >= 3 && n <= 6 {
            let _ = std::fs::write(dir.join("state/low_balance_enabled"), "1");
        }
    }
    let mut sim_args = Args {
        cmd: "simulate".into(),
        root: Some(root.clone()),
        staging: true,
        dry_run: false,
        no_spend: true,
        ..Default::default()
    };
    sim_args.cycles = args.cycles;
    let cfg = build_config(&sim_args);
    let transport = fixture_transport();
    let engine = Engine::new(cfg, transport.clone());
    let cycles = args.cycles.unwrap_or(3);
    let cpu0 = ops::cpu_time_ms();
    let rss0 = ops::rss_kb();
    let t0 = Instant::now();
    let mut decisions = Vec::new();
    for cycle in 0..cycles {
        let ct = Instant::now();
        // agent cycles concurrently, shared cache/registry
        let engine_ref = &engine;
        let now = util::now_epoch();
        let results: Vec<String> = std::thread::scope(|scope| {
            let handles: Vec<_> = engine_ref
                .cfg
                .agents
                .iter()
                .map(|agent| scope.spawn(move || engine_ref.agent_cycle(agent, now)))
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        println!(
            "simulate cycle {}: {} agents in {:?} decisions={:?}",
            cycle,
            sim_count,
            ct.elapsed(),
            results.iter().map(|r| r.chars().take(40).collect::<String>()).collect::<Vec<_>>()
        );
        decisions.extend(results);
    }
    let wall = t0.elapsed();
    println!(
        "simulate: cycles={} agents={} wall={:?} per-agent-cycle={:?} cpu_ms={} rss_kb={}->{} http_calls={} (mailbox+fee shared, not Nx)",
        cycles,
        sim_count,
        wall,
        wall / (cycles as u32 * sim_count as u32),
        ops::cpu_time_ms() - cpu0,
        rss0,
        ops::rss_kb(),
        transport.call_count()
    );
    println!("simulate root: {} (staging fixtures only, no spend/claim)", root.display());
    // every decision must be a refusal under no-spend/staging
    let all_refused = decisions.iter().all(|d| d.starts_with("refused"));
    println!("simulate spend-gate: {}", if all_refused { "all refused (correct)" } else { "UNEXPECTED non-refusal" });
    if all_refused {
        0
    } else {
        1
    }
}

fn cpu_bench() -> i32 {
    let g = Guards::default();
    let t0 = Instant::now();
    let mut acc = 0.0f64;
    let n = 2_000_000u64;
    for i in 0..n {
        let bal = 0.5 + (i % 5000) as f64 / 100.0;
        let fee = 0.05 + (i % 90) as f64 / 100.0;
        let reserve = guards::effective_reserve(&g, Some(bal));
        let ratio = guards::ratio_floor(&g, 0.6, fee);
        acc += guards::spend_target(&g, bal, fee, reserve, ratio, bal < 3.0);
        if guards::fee_too_high(&g, 2.5, Some(fee)) {
            acc += 1.0;
        }
    }
    println!(
        "cpu-bench: {} guard evaluations in {:?} ({:.0}/s) acc={:.2} rss_kb={}",
        n,
        t0.elapsed(),
        n as f64 / t0.elapsed().as_secs_f64(),
        acc,
        ops::rss_kb()
    );
    0
}

/// Acquire lifetime single-instance flock(s); a second daemon (Rust or
/// shell, same flock(2) paths) exits instead of overlapping spenders.
fn acquire_locks(paths: &[PathBuf]) -> Result<Vec<util::DaemonLock>, PathBuf> {
    let mut held = Vec::new();
    for path in paths {
        match util::DaemonLock::try_acquire(path) {
            Some(l) => held.push(l),
            None => return Err(path.clone()),
        }
    }
    Ok(held)
}

fn main() {
    let args = parse_args();
    let code = match args.cmd.as_str() {
        "self-test" | "config-check" => self_test(&build_config(&args)),
        "mode-check" => {
            let prev = args.prev_mode.as_deref().and_then(balance_mode::BalanceMode::parse);
            let r = balance_mode::resolve(prev, args.balance, args.locked, args.locked_unknown, args.approved, args.session_sdk);
            let v = balance_mode::resolution_json(&r, args.approved, args.session_sdk, false, "graduated", 5.0, 1.38, 110.0, util::now_epoch());
            println!("{}", serde_json::to_string_pretty(&v).unwrap());
            0
        }
        "simulate" => simulate(&args),
        "cpu-bench" => cpu_bench(),
        "once" => {
            let cfg = build_config(&args);
            let engine = engine::curl_engine(cfg);
            let num = args.agent.unwrap_or(1);
            match engine.cfg.agents.iter().find(|a| a.num == num) {
                Some(agent) => {
                    let d = engine.agent_cycle(agent, util::now_epoch());
                    println!("once agent-{:02}: {}", num, d);
                    0
                }
                None => {
                    eprintln!("agent {} not discovered under root (existing dirs / AGENT_COUNT)", num);
                    2
                }
            }
        }
        "dashboard" => {
            let cfg = build_config(&args);
            let agent01 = cfg.agents.first().cloned();
            let dash = dashboard::DashboardConfig {
                root: cfg.root.clone(),
                agent01_dir: agent01
                    .as_ref()
                    .map(|a| a.base_dir.clone())
                    .unwrap_or_else(|| FleetConfig::agent_dir(&cfg.root, 1)),
                dash_dir: agent01
                    .as_ref()
                    .map(|a| a.dash_dir())
                    .unwrap_or_else(|| FleetConfig::agent_dir(&cfg.root, 1).join("dashboard")),
                hash_file: agent01
                    .as_ref()
                    .map(|a| a.base_dir.join(".dashboard_pw_hash"))
                    .unwrap_or_else(|| cfg.root.join("flop-agent/.dashboard_pw_hash")),
                bind: cfg.dashboard_bind.clone(),
                port: cfg.dashboard_port,
                agent01_address: agent01.map(|a| a.address).unwrap_or_default(),
                staging: cfg.staging,
            };
            match dashboard::serve(dash) {
                Ok(()) => 0,
                Err(e) => {
                    eprintln!("dashboard error: {}", e);
                    1
                }
            }
        }
        "fee-sniper" => {
            let cfg = build_config(&args);
            let _locks = match acquire_locks(&[cfg.root.join("flop-fee-sniper.lock")]) {
                Ok(l) => l,
                Err(path) => {
                    eprintln!("fee-sniper: another instance holds {} — exiting", path.display());
                    std::process::exit(1);
                }
            };
            let engine = engine::curl_engine(cfg);
            let mut state = ops::SniperState::default();
            let write = !args.dry_run;
            loop {
                println!("{}", ops::sniper_poll(&engine, &mut state, write));
                if args.once {
                    break;
                }
                std::thread::sleep(Duration::from_secs(30));
            }
            0
        }
        "watchdog" => {
            let cfg = build_config(&args);
            let _locks = match acquire_locks(&[cfg.root.join("flop-watchdog.lock")]) {
                Ok(l) => l,
                Err(path) => {
                    eprintln!("watchdog: another instance holds {} — exiting", path.display());
                    std::process::exit(1);
                }
            };
            let engine = engine::curl_engine(cfg.clone());
            let mut last_reclaim: i64 = 0;
            loop {
                // Hourly scan+reclaim (master watchdog): immediate first
                // run, then hourly; background thread so revival scan
                // is never blocked. Own flock inside hourly_scan_reclaim.
                let now = util::now_epoch();
                if ops::hourly_due(last_reclaim, now) {
                    last_reclaim = now;
                    let live = engine.cfg.reclaim_allowed();
                    if args.once {
                        for m in engine.hourly_scan_reclaim(live) {
                            println!("watchdog: {}", m);
                        }
                    } else {
                        let e = engine::curl_engine(cfg.clone());
                        std::thread::spawn(move || {
                            for m in e.hourly_scan_reclaim(live) {
                                println!("watchdog: {}", m);
                            }
                        });
                    }
                }
                let checks = ops::watchdog_scan(&cfg, args.execute);
                for c in &checks {
                    if c.action != "ok" {
                        println!(
                            "watchdog: {} alive={} heartbeat_age={:?} action={}",
                            c.name, c.alive, c.heartbeat_age, c.action
                        );
                    }
                }
                println!(
                    "watchdog: {} services checked, {} need action{}",
                    checks.len(),
                    checks.iter().filter(|c| c.action != "ok").count(),
                    if cfg.staging { " (staging: report-only)" } else { "" }
                );
                if args.once {
                    break;
                }
                std::thread::sleep(Duration::from_secs(60));
            }
            0
        }
        "reclaim" => {
            let cfg = build_config(&args);
            let live = args.live && !args.dry_run && !cfg.staging && !cfg.no_spend;
            if args.live && !live {
                eprintln!("reclaim: --live refused under staging/dry-run/no-spend; running dry-run");
            }
            let engine = engine::curl_engine(cfg);
            if args.hourly {
                for m in engine.hourly_scan_reclaim(live) {
                    println!("{}", m);
                }
                0
            } else {
                let num = args.agent.unwrap_or(1);
                match engine.cfg.agents.iter().find(|a| a.num == num) {
                    Some(agent) => {
                        println!("{}", engine.run_reclaim(agent, live));
                        0
                    }
                    None => 2,
                }
            }
        }
        "run" => {
            let cfg = build_config(&args);
            if cfg.spend_allowed() {
                println!("run: LIVE spend enabled (confirm-spend + CONFIRM_SPEND=yes, non-staging)");
            } else {
                println!(
                    "run: spend/claim execution gated OFF (staging={} dry_run={} no_spend={} confirm={})",
                    cfg.staging, cfg.dry_run, cfg.no_spend, cfg.confirm_spend
                );
            }
            // Single-instance flock for the daemon lifetime: fleet +
            // sniper + per-agent shell loop/faucet locks. A second
            // Rust daemon, or a still-running shell daemon for any
            // agent, makes this exit instead of double-spending.
            let _locks = match acquire_locks(&cfg.daemon_lock_paths()) {
                Ok(l) => {
                    println!("run: daemon flock held ({} locks)", l.len());
                    // #131 pidfile for watchdog stale-alive restart
                    ops::write_pidfile(
                        &FleetConfig::agent_dir(&cfg.root, 1).join("state/flop-rust.pid"),
                        std::process::id());
                    l
                }
                Err(path) => {
                    eprintln!(
                        "run: another daemon already holds {} — exiting (single spender/claim owner)",
                        path.display()
                    );
                    std::process::exit(1);
                }
            };
            crate::rpc_pool::spawn(cfg.rpc_urls.clone()); // 30-min re-benchmark, fastest-healthy
            let interval = cfg.loop_interval_secs;
            let engine = Arc::new(engine::curl_engine(cfg));
            let swept = engine.sweep_registry(util::now_epoch());
            if swept > 0 { println!("run: registry startup sweep cleared {} stale miner claim(s) (#103)", swept); }
            // hourly stranded-escrow scan+reclaim thread (master
            // watchdog schedule: immediate, then hourly)
            {
                let e = engine.clone();
                std::thread::spawn(move || {
                    let mut last: i64 = 0;
                    loop {
                        let now = util::now_epoch();
                        if ops::hourly_due(last, now) {
                            last = now;
                            for m in e.hourly_scan_reclaim(e.cfg.reclaim_allowed()) {
                                println!("{}", m);
                            }
                        }
                        std::thread::sleep(Duration::from_secs(60));
                    }
                });
            }
            // fee-sniper thread (30s)
            {
                let e = engine.clone();
                std::thread::spawn(move || {
                    let mut state = ops::SniperState::default();
                    loop {
                        println!("{}", ops::sniper_poll(&e, &mut state, true));
                        std::thread::sleep(Duration::from_secs(30));
                    }
                });
            }
            // per-agent faucet threads (~30s pace floor inside decide/post)
            for agent in engine.cfg.agents.clone() {
                let e = engine.clone();
                std::thread::spawn(move || {
                    // deterministic stagger 0-29s by address checksum
                    let stagger = agent
                        .address
                        .bytes()
                        .fold(0u64, |a, b| a.wrapping_add(b as u64))
                        % 30;
                    std::thread::sleep(Duration::from_secs(stagger));
                    loop {
                        let (msg, wait) = e.faucet_shot(&agent, util::now_epoch());
                        println!("{} {}", agent.label(), msg);
                        // Honour faucet backoff (was fixed 30s: Node
                        // claim bridge spawned far above server pacing).
                        // Long backoff sleeps wake early if refill flips
                        // unlocked (a settle just landed -> grant due).
                        let refill_at_start = std::fs::read_to_string(
                            agent.state_dir().join("mintfleet_refill_unlocked"),
                        )
                        .map(|v| v.trim() == "true")
                        .unwrap_or(false);
                        let total = faucet::sleep_secs(wait);
                        let mut slept = 0u64;
                        while slept < total {
                            let chunk = (total - slept).min(5);
                            std::thread::sleep(Duration::from_secs(chunk));
                            slept += chunk;
                            if total > 60 && !refill_at_start {
                                let now_unlocked = std::fs::read_to_string(
                                    agent.state_dir().join("mintfleet_refill_unlocked"),
                                )
                                .map(|v| v.trim() == "true")
                                .unwrap_or(false);
                                if now_unlocked {
                                    println!(
                                        "{} faucet: refill unlocked — waking from backoff",
                                        agent.label()
                                    );
                                    break;
                                }
                            }
                        }
                    }
                });
            }
            // Agent cycles: one thread per agent. Previously all 10
            // cycled concurrently then joined, so curl/merge/dashboard
            // bursts hit the 1.3 vCPU cap together and one long
            // session stalled every other agent. Per-agent threads
            // keep the same start-to-start cadence (interval+jitter
            // after own cycle), stay de-synchronised via the startup
            // stagger, and a fee-dip trigger wakes only its agent.
            let max_cycles = args.cycles;
            let mut handles = Vec::new();
            for agent in engine.cfg.agents.clone() {
                let e = engine.clone();
                handles.push(std::thread::spawn(move || {
                    let stagger = agent
                        .address
                        .bytes()
                        .fold(0u64, |a, b| a.wrapping_add(b as u64))
                        % 120;
                    std::thread::sleep(Duration::from_secs(stagger));
                    let mut cycle = 0u64;
                    loop {
                        cycle += 1;
                        let result = e.agent_cycle(&agent, util::now_epoch());
                        println!("run cycle {} {}: {}", cycle, agent.label(), result);
                        if let Some(max) = max_cycles {
                            if cycle >= max {
                                break;
                            }
                        }
                        // After a real session batch, cycle again
                        // immediately: the fixed 120s+jitter idle
                        // after a 35-45min batch directly cut
                        // sessions/day toward the 50+ target (#96).
                        // Refusal/idle cycles keep interval cadence.
                        let wait = if result.contains("attempt outcome=") {
                            5
                        } else {
                            interval + util::rand_below(16) as u64
                        };
                        let mut waited = 0;
                        while waited < wait {
                            let trigger = agent.state_dir().join("fee_dip_trigger");
                            if trigger.exists() {
                                let _ = std::fs::remove_file(&trigger);
                                println!(
                                    "run: fee-dip trigger consumed for {} — starting cycle now",
                                    agent.label()
                                );
                                break;
                            }
                            std::thread::sleep(Duration::from_secs(5));
                            waited += 5;
                        }
                    }
                }));
            }
            for h in handles {
                let _ = h.join();
            }
            0
        }
        "" => {
            print!("{}", usage());
            2
        }
        other => {
            eprintln!("unknown command: {}\n{}", other, usage());
            2
        }
    };
    std::process::exit(code);
}
