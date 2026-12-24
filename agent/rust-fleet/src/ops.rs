//! Watchdog + fee-sniper drivers and the staging simulation.
//! Staging watchdog/sniper never restart live tmux and never touch live
//! agent dirs: restart commands are configurable and default to report-only.
use crate::config::FleetConfig;
use crate::engine::Engine;
use crate::fee;
use crate::util::{atomic_write_str, atomic_write_str_fast_if_changed, iso_utc, now_epoch, read_trim};
use serde_json::{json, Value};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq)]
pub struct ServiceCheck {
    pub name: String,
    pub alive: bool,
    pub heartbeat_age: Option<i64>,
    pub action: String, // ok | revive | restart-stale | report-only
}
pub fn tmux_has_session(name: &str) -> bool {
    tmux_sessions().iter().any(|s| s == name)
}
/// One `tmux list-sessions` spawn per watchdog scan instead of one
/// has-session spawn per service (23/min in shell mode).
pub fn tmux_sessions() -> Vec<String> {
    std::process::Command::new("tmux")
        .args(["list-sessions", "-F", "#{session_name}"])
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect()
        })
        .unwrap_or_default()
}
/// True when something accepts TCP on 127.0.0.1:port (dashboard
/// liveness when tmux cannot be queried).
pub fn port_listening(port: u16) -> bool {
    use std::net::{SocketAddr, TcpStream};
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    TcpStream::connect_timeout(&addr, std::time::Duration::from_millis(300)).is_ok()
}
/// Watchdog decision table (watchdog.sh): faucet heartbeat >600s stale ->
/// restart faucet only; sniper heartbeat >300s -> restart sniper only;
/// missing session -> revive. Missing heartbeat never kills.
/// #129: a FRESH heartbeat also proves liveness without a tmux
/// session — after a container restart the entrypoint revives the
/// daemon/dashboards directly (not via tmux) and tmux list-sessions
/// can fail with "access not allowed" under proot peer-cred checks,
/// so tmux-only liveness revive-looped duplicates every minute
/// (daemon lock / dashboard bind correctly rejected them).
pub fn watchdog_decide(
    name: &str,
    session_alive: bool,
    heartbeat_mtime: i64,
    now: i64,
    stale_after: i64,
) -> ServiceCheck {
    let age = if heartbeat_mtime > 0 {
        Some(now - heartbeat_mtime)
    } else {
        None
    };
    let heartbeat_fresh = age.map(|a| a <= stale_after).unwrap_or(false);
    let alive = session_alive || heartbeat_fresh;
    let action = if !alive {
        "revive"
    } else if session_alive && age.map(|a| a > stale_after).unwrap_or(false) {
        "restart-stale"
    } else {
        "ok"
    };
    ServiceCheck {
        name: name.to_string(),
        alive,
        heartbeat_age: age,
        action: action.to_string(),
    }
}
pub fn watchdog_scan(cfg: &FleetConfig, execute: bool) -> Vec<ServiceCheck> {
    let now = now_epoch();
    let sessions = tmux_sessions();
    let has = |name: &str| sessions.iter().any(|s| s == name);
    let mut checks = Vec::new();
    let root = &cfg.root;
    let hb_age = |p: PathBuf| -> i64 {
        std::fs::metadata(&p)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
    };
    let agent01 = FleetConfig::agent_dir(root, 1);
    // Rust-fleet mode (FLOP_RUST_MODE=1, set only by the migration
    // watchdog session): supervise the Rust daemon + Rust dashboards
    // ONLY. Without it the scan mirrors watchdog.sh shell services.
    // Running shell-mode --execute against a Rust fleet would revive
    // shell daemons against the Rust flocks — never do that.
    if std::env::var("FLOP_RUST_MODE").map(|v| v == "1").unwrap_or(false) {
        checks.push(watchdog_decide(
            "flop-rust",
            has("flop-rust"),
            hb_age(agent01.join("state/fee_sniper_heartbeat")),
            now,
            900,
        ));
        checks.push(watchdog_decide(
            "flop-dash",
            has("flop-dash") || port_listening(dashboard_port_env("DASHBOARD_PORT", 8080)),
            0,
            now,
            i64::MAX,
        ));
        checks.push(watchdog_decide(
            "flop-dash-pub",
            has("flop-dash-pub")
                || port_listening(dashboard_port_env("DASHBOARD_PUBLIC_PORT", 27117)),
            0,
            now,
            i64::MAX,
        ));
        return finish_watchdog(cfg, execute, checks);
    }
    checks.push(watchdog_decide(
        "flop-fee-sniper",
        has("flop-fee-sniper"),
        hb_age(agent01.join("state/fee_sniper_heartbeat")),
        now,
        300,
    ));
    checks.push(watchdog_decide("flop-loop", has("flop-loop"), 0, now, i64::MAX));
    checks.push(watchdog_decide(
        "flop-faucet",
        has("flop-faucet"),
        hb_age(agent01.join("state/faucet_loop_active")),
        now,
        600,
    ));
    checks.push(watchdog_decide("flop-dash", has("flop-dash"), 0, now, i64::MAX));
    checks.push(watchdog_decide(
        "flop-dash-pub",
        has("flop-dash-pub"),
        0,
        now,
        i64::MAX,
    ));
    for n in cfg.agents.iter().map(|a| a.num).filter(|n| *n != 1) {
        let dir = FleetConfig::agent_dir(root, n);
        checks.push(watchdog_decide(
            &format!("flop-loop-{:02}", n),
            has(&format!("flop-loop-{:02}", n)),
            0,
            now,
            i64::MAX,
        ));
        checks.push(watchdog_decide(
            &format!("flop-faucet-{:02}", n),
            has(&format!("flop-faucet-{:02}", n)),
            hb_age(dir.join("state/faucet_loop_active")),
            now,
            600,
        ));
    }
    finish_watchdog(cfg, execute, checks)
}
fn finish_watchdog(cfg: &FleetConfig, execute: bool, mut checks: Vec<ServiceCheck>) -> Vec<ServiceCheck> {
    let root = &cfg.root;
    if execute && !cfg.staging {
        for c in &checks {
            if c.action == "ok" {
                continue;
            }
            // Restart commands mirror watchdog.sh exactly.
            let (dir, cmd) = service_command(root, &c.name);
            if c.action == "restart-stale" {
                let _ = std::process::Command::new("tmux")
                    .args(["kill-session", "-t", &format!("={}", c.name)])
                    .status();
            }
            let _ = std::process::Command::new("tmux")
                .args(["new-session", "-d", "-s", &c.name, &cmd])
                .current_dir(dir)
                .status();
        }
    } else {
        for c in &mut checks {
            if c.action != "ok" {
                c.action = format!("report-only ({})", c.action);
            }
        }
    }
    checks
}
fn dashboard_port_env(key: &str, default: u16) -> u16 {
    std::env::var(key)
        .ok()
        .and_then(|v| v.trim().parse::<u16>().ok())
        .filter(|p| *p > 0)
        .unwrap_or(default)
}
fn service_command(root: &std::path::Path, name: &str) -> (PathBuf, String) {
    let agent01 = FleetConfig::agent_dir(root, 1);
    let bin = std::env::var("FLOP_FLEETD_BIN")
        .unwrap_or_else(|_| "/opt/flop-rust/flop-fleetd".to_string());
    let rust_mode = std::env::var("FLOP_RUST_MODE").map(|v| v == "1").unwrap_or(false);
    if rust_mode {
        // Revive Rust only; same guards/env as the migration start.
        return match name {
            "flop-rust" => (
                agent01.clone(),
                format!(
                    "cd {} && CONFIRM_SPEND=yes {} run --root {} --confirm-spend >> logs/flop-rust-$(date -u +%F).log 2>&1",
                    agent01.display(),
                    bin,
                    root.display()
                ),
            ),
            "flop-dash" => {
                let port = dashboard_port_env("DASHBOARD_PORT", 8080);
                (
                    agent01.clone(),
                    format!(
                        "cd {} && {} dashboard --root {} --port {} --bind 127.0.0.1 >> logs/dashboard-{}.log 2>&1",
                        agent01.display(), bin, root.display(), port, port
                    ),
                )
            }
            "flop-dash-pub" => {
                let port = dashboard_port_env("DASHBOARD_PUBLIC_PORT", 27117);
                (
                    agent01.clone(),
                    format!(
                        "cd {} && {} dashboard --root {} --port {} --bind 0.0.0.0 >> logs/dashboard-{}.log 2>&1",
                        agent01.display(), bin, root.display(), port, port
                    ),
                )
            }
            _ => (agent01.clone(), "true".to_string()),
        };
    }
    match name {
        "flop-fee-sniper" => (
            agent01.clone(),
            format!(
                "cd {} && bash fee-sniper.sh >> logs/fee-sniper-$(date -u +%F).log 2>&1",
                agent01.display()
            ),
        ),
        "flop-loop" => (
            agent01.clone(),
            format!(
                "cd {} && bash run-loop.sh --daemon >> logs/loop-$(date -u +%F).log 2>&1",
                agent01.display()
            ),
        ),
        "flop-faucet" => (
            agent01.clone(),
            format!(
                "cd {} && bash faucet-loop.sh >> logs/faucet-loop-$(date -u +%F).log 2>&1",
                agent01.display()
            ),
        ),
        // Dashboard always the Rust server (in-page login +
        // Basic fallback); the old python serve-dashboard-auth
        // (hardcoded operator SS58) is gone.
        "flop-dash" => {
            let port = dashboard_port_env("DASHBOARD_PORT", 8080);
            (
                agent01.clone(),
                format!(
                    "cd {} && {} dashboard --root {} --port {} --bind 127.0.0.1 >> logs/dashboard-{}.log 2>&1",
                    agent01.display(), bin, root.display(), port, port
                ),
            )
        }
        "flop-dash-pub" => {
            let port = dashboard_port_env("DASHBOARD_PUBLIC_PORT", 27117);
            (
                agent01.clone(),
                format!(
                    "cd {} && {} dashboard --root {} --port {} --bind 0.0.0.0 >> logs/dashboard-{}.log 2>&1",
                    agent01.display(), bin, root.display(), port, port
                ),
            )
        }
        other => {
            // flop-loop-NN / flop-faucet-NN
            let num: u32 = other.rsplit('-').next().and_then(|s| s.parse().ok()).unwrap_or(1);
            let dir = FleetConfig::agent_dir(root, num);
            if other.starts_with("flop-loop") {
                (
                    dir.clone(),
                    format!(
                        "cd {} && bash run-loop.sh --daemon >> logs/loop-$(date -u +%F).log 2>&1",
                        dir.display()
                    ),
                )
            } else {
                (
                    dir.clone(),
                    format!(
                        "cd {} && bash faucet-loop.sh >> logs/faucet-loop-$(date -u +%F).log 2>&1",
                        dir.display()
                    ),
                )
            }
        }
    }
}

/// One fee-sniper poll: evaluate sources, write fee-state atomically,
/// heartbeat, and (only when not staging/dry-run) touch at most one
/// early-wake trigger under spacing/episode/cooldown discipline.
/// Trigger state is kept in flop-fee-sniper-episode.json like the master.
pub struct SniperState {
    pub dip_hist: Vec<Option<f64>>,
    pub reclaim_hist: Vec<Option<f64>>,
    pub live_fee: Option<f64>,
    pub live_ts: i64,
}
impl Default for SniperState {
    fn default() -> Self {
        SniperState {
            dip_hist: Vec::new(),
            reclaim_hist: Vec::new(),
            live_fee: None,
            live_ts: 0,
        }
    }
}
pub fn sniper_poll(engine: &Engine, state: &mut SniperState, write_triggers: bool) -> String {
    let cfg = &engine.cfg;
    let now = now_epoch();
    let agent01 = cfg.agents.first().cloned();
    let address = agent01.as_ref().map(|a| a.address.clone()).unwrap_or_default();
    let mf = engine.mintfleet(&address);
    // live-pick cross-check every 60s (cache TTL handles cadence)
    if now - state.live_ts >= 60 || state.live_fee.is_none() {
        for model in ["qwen/qwen3-14b", "qwen/qwen3-8b", "qwen/qwen3-4b"] {
            let url = format!("https://live.138-201-203-184.sslip.io/pick?model={}&flop=1", model);
            if let Some(d) = engine.transport.get(&url, 10).and_then(|r| r.json()) {
                if let Some(f) = d
                    .get("network_open_fee_flop_now")
                    .and_then(crate::util::json_f64)
                {
                    if f > 0.0 && f <= 5.0 {
                        state.live_fee = Some(f);
                        state.live_ts = now;
                        break;
                    }
                }
            }
        }
    }
    let live_age = if state.live_ts > 0 { now - state.live_ts } else { 999_999 };
    let eval = fee::sniper_evaluate(mf.as_ref(), state.live_fee, live_age);
    let state_json = json!({
        "fee": eval.fee.map(|f| (f * 1e6).round() / 1e6),
        "mult": eval.mult.map(|m| (m * 1e4).round() / 1e4),
        "ts": now, "ok": eval.ok, "reason": eval.reason,
        "sources": {
            "mintfleet": {"fee": eval.mult.map(|m| 0.0118 * m), "mult": eval.mult, "ts": now},
            "livepick": {"fee": state.live_fee, "ts": state.live_ts, "age_secs": live_age},
        }
    });
    if write_triggers || cfg.staging {
        // staging writes only inside the staging root
        let _ = atomic_write_str_fast_if_changed(&cfg.fee_state_path(), &state_json.to_string());
        if let Some(a) = &agent01 {
            // heartbeat: mtime is the signal, always rewrite (fast, no fsync)
            let _ = crate::util::atomic_write_fast(
                &a.state_dir().join("fee_sniper_heartbeat"),
                now.to_string().as_bytes(),
            );
        }
    }
    // #119 surge tier machine: 30s poll, persisted fleet state.
    // Tier entry (<=50x) also satisfies reclaim-defer submit
    // (<=70x) and refill checks run per-cycle after settles;
    // floors/fee-loss/breaker unchanged in spend.
    let surge_path = cfg.root.join("flop-surge-state.json");
    let mut surge = std::fs::read_to_string(&surge_path).ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .map(|v| crate::surge::SurgeState::from_json(&v))
        .unwrap_or_default();
    let surge_changed = surge.poll(eval.mult, now);
    if write_triggers || cfg.staging {
        let _ = atomic_write_str_fast_if_changed(&surge_path, &surge.to_json().to_string());
    }
    state.dip_hist.push(if eval.ok { eval.fee } else { None });
    state.dip_hist = state.dip_hist.iter().rev().take(3).rev().cloned().collect();
    state.reclaim_hist.push(if eval.ok { eval.mult } else { None });
    state.reclaim_hist = state.reclaim_hist.iter().rev().take(3).rev().cloned().collect();
    let dip_count = state
        .dip_hist
        .iter()
        .filter(|f| f.map(|f| f <= fee::DIP_FEE).unwrap_or(false))
        .count();
    let mut msg = format!(
        "{} fee-sniper: fee={} mult={} ok={} reason={} dip_count={}",
        iso_utc(now),
        eval.fee.map(|f| format!("{:.4}", f)).unwrap_or_else(|| "none".into()),
        eval.mult.map(|m| format!("{:.2}", m)).unwrap_or_else(|| "none".into()),
        eval.ok,
        eval.reason,
        dip_count
    );
    let mut msg = format!("{} surge_tier={}{}", msg, surge.tier,
        if surge_changed { " SURGE_TIER_CHANGE" } else { "" });
    if !write_triggers || cfg.staging || cfg.dry_run {
        msg.push_str(" (report-only: no trigger written)");
        return msg;
    }
    if !eval.ok {
        return msg;
    }
    let fee_now = match eval.fee {
        Some(f) => f,
        None => return msg,
    };
    // episode file
    let ep_path = cfg.root.join("flop-fee-sniper-episode.json");
    let mut ep: Value = std::fs::read_to_string(&ep_path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| {
            json!({"dip":{"active":false,"triggered":[]},"reclaim":{"active":false,"triggered":[]},"last_trigger_ts":0})
        });
    if fee_now > fee::EPISODE_END_FEE {
        ep["dip"] = json!({"active": false, "triggered": []});
    }
    let spacing_ok =
        now - ep.get("last_trigger_ts").and_then(crate::util::json_f64).unwrap_or(0.0) as i64
            >= fee::TRIGGER_SPACING;
    let outstanding = any_trigger_outstanding(cfg, now);
    let reg_agents = engine.registry.active_agents(now);
    let mut triggered = false;
    if outstanding.is_empty()
        && spacing_ok
        && reg_agents.as_ref().map(|s| s.len() < 5).unwrap_or(false)
        && dip_count >= 2
    {
        if ep["dip"]["active"].as_bool() != Some(true) {
            ep["dip"] = json!({"active": true, "triggered": []});
        }
        // Wake ALL dip-queue agents over the episode (17 Dec 2026;
        // fixed LOW_ORDER list dropped). One trigger per spacing
        // interval is preserved (CPU/registry guard): every eligible
        // dip-queue wallet gets its wake, in agent-number order,
        // each once per episode.
        for num in cfg.agents.iter().map(|a| a.num) {
            let n = format!("{:02}", num);
            let already = ep["dip"]["triggered"]
                .as_array()
                .map(|a| a.iter().any(|v| v.as_str() == Some(n.as_str())))
                .unwrap_or(false);
            if already {
                continue;
            }
            let dir = FleetConfig::agent_dir(&cfg.root, num);
            if !dip_queue_eligible_dir(&dir, fee_now, now) {
                continue;
            }
            if !cooldown_ok(&dir, "dip", now) {
                continue;
            }
            touch_trigger(&dir, "dip-queue", fee_now, eval.mult.unwrap_or(0.0), now);
            record_cooldown(&dir, "dip", now);
            if let Some(arr) = ep["dip"]["triggered"].as_array_mut() {
                arr.push(json!(n));
            }
            ep["last_trigger_ts"] = json!(now);
            msg.push_str(&format!(" TRIGGER agent-{} dip-queue early-wake", n));
            triggered = true;
            break;
        }
    }
    if !triggered
        && outstanding.is_empty()
        && spacing_ok
        && reg_agents.as_ref().map(|s| s.len() < 5).unwrap_or(false)
    {
        if let Some(mult) = eval.mult {
            for num in reclaim_wake_order(cfg) {
                let n = format!("{:02}", num);
                let dir = FleetConfig::agent_dir(&cfg.root, num);
                let bal: f64 = read_trim(&dir.join("state/balance")).parse().unwrap_or(99.0);
                if bal >= 1.0 {
                    continue; // below-1 dip queue; funded reclaim runs per-cycle/hourly at any mult
                }
                let known = std::fs::read_to_string(dir.join("state/known_channels.json"))
                    .ok()
                    .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                    .and_then(|v| v.as_array().map(|a| !a.is_empty()))
                    .unwrap_or(false);
                if !known || !cooldown_ok(&dir, "reclaim", now) {
                    continue;
                }
                let thr = fee::reclaim_threshold(bal);
                if mult > thr
                    || !fee::sustained_2of3(&state.reclaim_hist, |m| m <= thr)
                {
                    continue;
                }
                touch_trigger(&dir, "reclaim", fee_now, mult, now);
                record_cooldown(&dir, "reclaim", now);
                ep["last_trigger_ts"] = json!(now);
                msg.push_str(&format!(" TRIGGER agent-{} reclaim early-wake", n));
                break;
            }
        }
    }
    let _ = atomic_write_str(&ep_path, &ep.to_string());
    msg
}
/// Dip-queue wake eligibility: resolved balance_mode=dip-queue
/// (state/balance_mode.json). Pre-mode state (no file yet, first
/// cycles after deploy) falls back to the legacy low-balance
/// markers so no wake is lost in the transition.
fn dip_queue_eligible_dir(dir: &std::path::Path, fee_now: f64, now: i64) -> bool {
    let mode = std::fs::read_to_string(dir.join("state/balance_mode.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.get("mode").and_then(|m| m.as_str()).map(String::from));
    match mode.as_deref() {
        Some("dip-queue") => {}
        Some(_) => return false,
        None => {
            if !dir.join("state/low_balance_enabled").exists() {
                return false;
            }
        }
    }
    // refillUnlocked age-gated (<=300s mirror): stale true must
    // not suppress a dip wake forever.
    let refill_updated: i64 = read_trim(&dir.join("state/mintfleet_refill_updated"))
        .parse()
        .unwrap_or_else(|_| read_trim(&dir.join("state/mintfleet_updated")).parse().unwrap_or(0));
    if read_trim(&dir.join("state/mintfleet_refill_unlocked")) == "true"
        && refill_updated > 0
        && now - refill_updated <= 300
    {
        return false;
    }
    let bal: f64 = match read_trim(&dir.join("state/balance")).parse() {
        Ok(b) => b,
        Err(_) => return false,
    };
    if bal < 0.55 + fee_now || bal >= 3.0 {
        return false;
    }
    let paused: i64 = read_trim(&dir.join("state/spend_paused_until")).parse().unwrap_or(0);
    if paused > now && fee_now > fee::DIP_FEE {
        return false; // pause holds, but a fee dip wakes (fee-aware pause)
    }
    let today = crate::util::date_utc(now);
    if read_trim(&dir.join("state/last_spend_date")) == today {
        let count: u32 = read_trim(&dir.join("state/spend_count_today")).parse().unwrap_or(99);
        if count >= 24 {
            return false;
        }
    }
    true
}
fn cooldown_ok(dir: &std::path::Path, kind: &str, now: i64) -> bool {
    let last: i64 = read_trim(&dir.join(format!("state/fee_{}_last_trigger", kind)))
        .parse()
        .unwrap_or(0);
    now - last >= fee::TRIGGER_COOLDOWN
}
fn record_cooldown(dir: &std::path::Path, kind: &str, now: i64) {
    let _ = atomic_write_str(
        &dir.join(format!("state/fee_{}_last_trigger", kind)),
        &now.to_string(),
    );
}
fn touch_trigger(dir: &std::path::Path, kind: &str, fee_now: f64, mult: f64, now: i64) {
    let _ = atomic_write_str(
        &dir.join("state/fee_dip_trigger"),
        &format!("kind={} fee={:.6} mult={:.4} ts={} test=0\n", kind, fee_now, mult, now),
    );
}
/// Generic reclaim-wake order from the discovered fleet:
/// below-1 agents with parked known channels first (lowest
/// free balance first — most deadlocked), then other below-1,
/// then the rest by number. No hardcoded agent list.
pub fn reclaim_wake_order(cfg: &FleetConfig) -> Vec<u32> {
    let mut rows: Vec<(u8, i64, u32)> = cfg
        .agents
        .iter()
        .map(|a| {
            let bal: f64 = read_trim(&a.state_dir().join("balance"))
                .parse()
                .unwrap_or(99.0);
            let known = std::fs::read_to_string(a.state_dir().join("known_channels.json"))
                .ok()
                .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                .and_then(|v| v.as_array().map(|arr| !arr.is_empty()))
                .unwrap_or(false);
            let class = if bal < 1.0 && known {
                0
            } else if bal < 1.0 {
                1
            } else {
                2
            };
            (class, (bal * 1e6) as i64, a.num)
        })
        .collect();
    rows.sort();
    rows.into_iter().map(|(_, _, n)| n).collect()
}
fn any_trigger_outstanding(cfg: &FleetConfig, now: i64) -> String {
    for num in cfg.agents.iter().map(|a| a.num) {
        let n = format!("{:02}", num);
        let path = FleetConfig::agent_dir(&cfg.root, num).join("state/fee_dip_trigger");
        if let Ok(text) = std::fs::read_to_string(&path) {
            let ts = text
                .split_whitespace()
                .find_map(|t| t.strip_prefix("ts=").and_then(|v| v.parse::<i64>().ok()))
                .unwrap_or(now);
            if now - ts > fee::TRIGGER_TTL {
                let _ = std::fs::remove_file(&path);
                continue;
            }
            return n;
        }
    }
    String::new()
}

/// Hourly scan+reclaim schedule (master watchdog): last=0 runs
/// immediately at startup, then every 3600s.
/// Hourly scan+reclaim spawns 20 Node bridges. The old >45x 6h
/// gate assumed reclaim was unaffordable for everyone above 45x;
/// since the 16 Dec funded budget fix a funded agent CAN refund
/// at 100x, so stranded-channel discovery must stay hourly at
/// any multiplier (automatic refund, every discovered agent).
/// Below-1 agents in the scan simply refuse on budget until
/// their dip; that refusal is free (quote only, no tx).
pub fn hourly_scan_due(_mult: Option<f64>, _last_full_scan: i64, _now: i64) -> bool {
    true
}
pub fn hourly_due(last_run: i64, now: i64) -> bool {
    last_run == 0 || now - last_run >= 3600
}

pub fn rss_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|t| {
            t.lines()
                .find(|l| l.starts_with("VmRSS:"))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|v| v.parse::<u64>().ok())
        })
        .unwrap_or(0)
}
pub fn cpu_time_ms() -> u64 {
    // utime+stime from /proc/self/stat (fields 14,15; 100 ticks/sec typical)
    std::fs::read_to_string("/proc/self/stat")
        .ok()
        .and_then(|t| {
            let f: Vec<&str> = t.split_whitespace().collect();
            let u: u64 = f.get(13)?.parse().ok()?;
            let s: u64 = f.get(14)?.parse().ok()?;
            Some((u + s) * 10)
        })
        .unwrap_or(0)
}
pub fn iso_now() -> String {
    iso_utc(now_epoch())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn watchdog_decisions() {
        let now = 1_000_000;
        assert_eq!(watchdog_decide("flop-faucet", false, 0, now, 600).action, "revive");
        assert_eq!(watchdog_decide("flop-faucet", true, now - 601, now, 600).action, "restart-stale");
        assert_eq!(watchdog_decide("flop-faucet", true, now - 60, now, 600).action, "ok");
        assert_eq!(watchdog_decide("flop-faucet", true, 0, now, 600).action, "ok", "missing heartbeat never kills");
        assert_eq!(watchdog_decide("flop-fee-sniper", true, now - 301, now, 300).action, "restart-stale");
        // #129: no tmux session but fresh heartbeat = alive (entrypoint
        // revival / tmux access-not-allowed); stale heartbeat revives.
        let c = watchdog_decide("flop-rust", false, now - 18, now, 900);
        assert!(c.alive);
        assert_eq!(c.action, "ok");
        assert_eq!(watchdog_decide("flop-rust", false, now - 901, now, 900).action, "revive");
        assert_eq!(watchdog_decide("flop-rust", false, 0, now, 900).action, "revive");
    }
    #[test]
    fn hourly_schedule() {
        assert!(hourly_due(0, 1_000_000), "immediate at startup");
        assert!(!hourly_due(1_000_000, 1_000_000 + 3599));
        assert!(hourly_due(1_000_000, 1_000_000 + 3600));
        assert!(hourly_scan_due(Some(90.0), 0, 1_000_000), "first scan runs");
        assert!(hourly_scan_due(Some(90.0), 1_000_000, 1_000_000 + 3600), "funded refund at 100x: hourly discovery stays");
        assert!(hourly_scan_due(Some(90.0), 1_000_000, 1_000_000 + 6 * 3600));
        assert!(hourly_scan_due(Some(30.0), 1_000_000, 1_000_000 + 60));
        assert!(hourly_scan_due(None, 1_000_000, 1_000_000 + 60), "unknown fee: run");
    }
}
