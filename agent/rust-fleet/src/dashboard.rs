//! Dashboard HTTP server (std TCP, threaded): in-page login
//! (form, show/hide, inline error, httpOnly SameSite session
//! cookie, logout, per-IP rate limit) with HTTP Basic Auth as
//! fallback, using the existing salt$sha256(salt+password)
//! hash format. /, /api/live, /api/fleet, /api/logs. Tabs:
//! fleet overview + one per discovered agent (names from
//! state/agent_name, real total). Unauthenticated responses
//! contain NO dashboard data (login page / 401 JSON only).
//! Password/hash are never printed.
use crate::http::{CurlTransport, Transport};
use crate::util::{base64_decode, ct_eq, now_epoch, read_trim, sha256_hex};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct DashboardConfig {
    pub root: PathBuf,       // fleet root (flop-agent[-NN] under it)
    pub agent01_dir: PathBuf,
    pub dash_dir: PathBuf,   // static index.html dir
    pub hash_file: PathBuf,  // .dashboard_pw_hash
    pub bind: String,
    pub port: u16,
    pub agent01_address: String,
    pub staging: bool, // staging: /api/live reads state files only, no external calls
}

pub fn load_hash(path: &Path) -> Option<(String, String)> {
    let text = std::fs::read_to_string(path).ok()?;
    let (salt, digest) = text.trim().split_once('$')?;
    if salt.is_empty() || digest.len() != 64 {
        return None;
    }
    Some((salt.to_string(), digest.to_string()))
}
pub fn check_auth(header: Option<&str>, salt: &str, digest: &str) -> bool {
    let auth = match header {
        Some(a) if a.starts_with("Basic ") => &a[6..],
        _ => return false,
    };
    let decoded = match base64_decode(auth.trim()).and_then(|b| String::from_utf8(b).ok()) {
        Some(d) => d,
        None => return false,
    };
    let (user, pw) = match decoded.split_once(':') {
        Some(x) => x,
        None => return false,
    };
    if user != "flop" {
        return false;
    }
    ct_eq(&sha256_hex(format!("{}{}", salt, pw).as_bytes()), digest)
}


/// Next faucet claim estimate (17 Dec 2026 redesign): earliest epoch
/// the agent may next receive a grant, from persisted state only.
/// blocked_until (ip-budget park / cooldown) wins; else last_grant
/// + 86400s per-agent cooldown; else eligible now. Treasury-empty
/// (last result low_balance) does not move the epoch — grant waits
/// on treasury flip + priority stagger, reason says so. Never invents.
pub fn next_claim(last_grant: i64, blocked_until: i64, treasury_empty: bool, now: i64) -> (i64, &'static str) {
    if blocked_until > now {
        (blocked_until, "parked: ip-budget/cooldown until")
    } else if last_grant > 0 && last_grant + 86400 > now {
        (last_grant + 86400, "per-agent 24h cooldown ends")
    } else if treasury_empty {
        (now, "eligible now — waiting treasury refill, priority stagger on flip")
    } else {
        (now, "eligible now — claim loop shooting")
    }
}
fn state_i64(base: &Path, name: &str) -> i64 {
    read_trim(&base.join("state").join(name)).parse().unwrap_or(0)
}

pub fn build_fleet_payload(root: &Path, now: i64) -> Value {
    let mut agents = Vec::new();
    let (mut total_bal, mut total_vouch, mut up) = (0.0f64, 0.0f64, 0u32);
    let env: std::collections::BTreeMap<String, String> = std::env::vars().collect();
    let all_nums = crate::config::discover_agent_nums(root, &env);
    let approved_nums: Vec<u32> = all_nums.iter().cloned().filter(|n| {
        let rl = read_trim(&crate::config::FleetConfig::agent_dir(root, *n).join("run-loop.sh"));
        rl.contains("FUNDED_SDK_APPROVED=1")
    }).collect();
    for n in all_nums.iter().cloned() {
        let base = crate::config::FleetConfig::agent_dir(root, n);
        if !base.is_dir() {
            continue; // removed agent: no phantom tab/row
        }
        let sp = base.join("dashboard/status.json");
        let name = crate::config::agent_display_name(&base, n);
        let label = if name == format!("Agent {:02}", n) {
            name.clone()
        } else {
            format!("{} ({:02})", name, n)
        };
        let mut a = json!({"num": format!("{:02}", n), "name": name, "label": label, "up": false});
        match std::fs::read_to_string(&sp)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        {
            Some(st) => {
                a["address"] = json!(st.get("agent").and_then(|v| v.as_str()).unwrap_or(""));
                // Unknown is null, never 0.0: an unread balance
                // rendered as zero looks like a drained wallet.
                // Negative reads clamp to unknown; -0.0 -> 0.0.
                let bal = st
                    .get("balance_flop")
                    .and_then(crate::util::json_f64)
                    .and_then(crate::util::nonnegative_amount);
                let vouch = st
                    .get("voucher_units")
                    .and_then(crate::util::json_f64)
                    .and_then(crate::util::nonnegative_amount);
                a["balance"] = json!(bal);
                a["vouchers"] = json!(vouch);
                a["faucet"] = json!(truncate(st.get("last_faucet_result").and_then(|v| v.as_str()).unwrap_or(""), 120));
                a["next_claim"] = json!(st.get("next_faucet_window_utc").and_then(|v| v.as_str()).unwrap_or(""));
                a["last_spend"] = json!(truncate(st.get("last_spend_decision").and_then(|v| v.as_str()).unwrap_or(""), 140));
                a["next_action"] = json!(st.get("mintfleet_next_action").and_then(|v| v.as_str()).unwrap_or(""));
                // Wallet lifecycle mode + effective caps (17 Dec 2026)
                a["balance_mode"] = json!(st.get("balance_mode").and_then(|v| v.as_str()).unwrap_or("unknown"));
                a["mode_balance"] = st.get("mode_balance_flop").cloned().unwrap_or(json!(null));
                a["funded_sdk_approved"] = st.get("funded_sdk_approved").cloned().unwrap_or(json!(false));
                a["onboarding_stage"] = json!(st.get("onboarding_stage").and_then(|v| v.as_str()).unwrap_or("graduated"));
                a["effective_escrow_cap"] = st.get("effective_escrow_cap_flop").cloned().unwrap_or(json!(null));
                a["effective_fee_max"] = st.get("effective_fee_max_flop").cloned().unwrap_or(json!(null));
                a["effective_ceiling_mult"] = st.get("effective_ceiling_mult").cloned().unwrap_or(json!(null));
                a["next_threshold"] = json!(st.get("next_threshold").and_then(|v| v.as_str()).unwrap_or(""));
                a["next_threshold_flop"] = st.get("next_threshold_flop").cloned().unwrap_or(json!(null));
                a["generated_utc"] = json!(st.get("generated_utc").and_then(|v| v.as_str()).unwrap_or(""));
                // Recovery state (parked escrow/deadline/fee vs
                // balance) from reclaim_queue mirror in status.
                let rq = st.get("reclaim_queue").cloned().unwrap_or(json!({}));
                a["parked_escrow"] = rq.get("parked_escrow_flop").cloned()
                    .or_else(|| st.get("parked_escrow_flop").cloned()).unwrap_or(json!(null));
                a["parked_channels"] = rq.get("known_channels").cloned().unwrap_or(json!(0));
                a["parked_deadline_utc"] = rq.get("earliest_deadline_utc").cloned().unwrap_or(json!(null));
                a["recovery_state"] = json!(rq.get("recovery_state").and_then(|v| v.as_str()).unwrap_or(""));
                a["fee_est"] = rq.get("fee_est_flop").cloned().unwrap_or(json!(null));
                a["mult_needed"] = rq.get("mult_needed").cloned().unwrap_or(json!(null));
                a["refill_unlocked"] = json!(st.get("mintfleet_refill_unlocked").and_then(|v| v.as_str()).unwrap_or("unknown"));
                // Redesign fields: attempts, refill, next claim, fee.
                let today = crate::util::date_utc(now);
                a["attempts_today"] = json!(if read_trim(&base.join("state/last_spend_date")) == today {
                    read_trim(&base.join("state/spend_count_today")).parse::<u32>().unwrap_or(0)
                } else { 0 });
                a["attempts_max"] = json!(crate::config::discover_agent(root, n, &env).max_attempts_per_day);
                // Multi-turn default all agents (17 Dec user order).
                a["multi_turn_mode"] = json!(read_trim(&base.join("state/multi_turn_mode")));
                a["health"] = std::fs::read_to_string(base.join("state/health.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).unwrap_or(json!({"status":"unknown","problems":[]}));
                a["multi_turn_default"] = json!(read_trim(&base.join("state/multi_turn_default")));
                // Auto-escalation ladder (#95): rung/target/EMA
                // straight from state/escalation.json.
                let esc = std::fs::read_to_string(base.join("state/escalation.json")).ok()
                    .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                    .unwrap_or(json!({"rung":0,"turns":8,"target_gn":2500000,"duration_secs":2400}));
                a["escalation"] = esc.clone();
                a["escalation_summary"] = json!(format!(
                    "rung {} · {} turns · ctx {}k · {}s · target {:.1}M Gn (~{:.2} voucher) · EMA {:.0}s · parallel {}",
                    esc.get("rung").and_then(|v| v.as_u64()).unwrap_or(0),
                    esc.get("turns").and_then(|v| v.as_u64()).unwrap_or(8),
                    esc.get("ctx_14b").and_then(|v| v.as_u64()).unwrap_or(16000) / 1000,
                    esc.get("duration_secs").and_then(|v| v.as_i64()).unwrap_or(2400),
                    esc.get("target_gn").and_then(|v| crate::util::json_f64(v)).unwrap_or(2_500_000.0) / 1e6,
                    esc.get("target_voucher").and_then(|v| crate::util::json_f64(v)).unwrap_or(0.05),
                    esc.get("ema_latency_secs").and_then(|v| crate::util::json_f64(v)).unwrap_or(90.0),
                    if esc.get("parallel_unlocked").and_then(|v| v.as_bool()).unwrap_or(false) { "unlocked" } else { "1" },
                ));
                a["regime_b_long"] = json!("auto ladder: clean +1 (2 consec rung>=3), settle-fail -2, turn-fail -1; escrow max(1.0,2fee,live_min,target tariff) cap2.5; passing-32B>14B>unproven-32B; settleable cap-rate sizing; capacity re-read before open");
                a["network_paid_share_2h"] = json!(read_trim(&base.join("state/network_paid_share_2h")));
                a["last_capacity_read"] = json!(read_trim(&base.join("state/last_capacity_read")));
                a["cooled_domains"] = std::fs::read_to_string(base.join("state/cooled_domains.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).unwrap_or(json!({}));
                a["refill_unlocked"] = json!(st.get("mintfleet_refill_unlocked").and_then(|v| v.as_str()).unwrap_or("unknown"));
                a["fee_mult"] = json!(read_trim(&base.join("state/fee_multiplier_normalized")).parse::<f64>().ok());
                a["fee_flop"] = json!(read_trim(&base.join("state/fee_estimate")).parse::<f64>().ok());
                let last_grant = state_i64(&base, "last_grant");
                let blocked = state_i64(&base, "faucet_blocked_until");
                let treasury_empty = a["faucet"].as_str().unwrap_or("").contains("low_balance");
                let (nc_epoch, nc_reason) = next_claim(last_grant, blocked, treasury_empty, now);
                a["last_grant_epoch"] = json!(if last_grant > 0 { json!(last_grant) } else { json!(null) });
                a["next_claim_epoch"] = json!(nc_epoch);
                a["next_claim_iso"] = json!(crate::util::iso_utc(nc_epoch));
                a["next_claim_reason"] = json!(nc_reason);
                a["treasury_empty"] = json!(treasury_empty);
                a["priority_today"] = json!(crate::faucet::faucet_priority(n, now.div_euclid(86400), &approved_nums, &all_nums));
                if n == 1 {
                    // Agent-01 detailed tab payload.
                    a["detail"] = json!({
                        "last_session": st.get("last_session").cloned().unwrap_or(json!({})),
                        "reclaim_queue": st.get("reclaim_queue").cloned().unwrap_or(json!({})),
                        "reclaim_known_channels": st.get("reclaim_known_channels").cloned().unwrap_or(json!(0)),
                        "escrow_sizing_reason": read_trim(&base.join("state/last_escrow_sizing")),
                        "escrow_sizing": std::fs::read_to_string(base.join("state/escrow_sizing.json")).ok()
                            .and_then(|t| serde_json::from_str::<Value>(&t).ok()).unwrap_or(json!({})),
                        "session_records": tail_lines(&base.join("state/session_records.jsonl"), 12).iter()
                            .filter_map(|l| serde_json::from_str::<Value>(l).ok()).collect::<Vec<_>>(),
                        "cheapest_offers": st.get("cheapest_offers").cloned().unwrap_or(json!({})),
                    });
                }
                let age = crate::util::file_age_secs(&sp, now);
                a["age_secs"] = json!(age);
                // 40 min: a 1200s session + wrapper does not rewrite status
                let is_up = age <= 5400; // > max wrapper timeout (4200): a big batch must not show the agent down (#96)
                a["up"] = json!(is_up);
                if is_up {
                    up += 1;
                    // Totals sum KNOWN values only; unknown agents
                    // are excluded, not counted as zero-balance.
                    if let Some(b) = bal { total_bal += b; }
                    if let Some(v) = vouch { total_vouch += v; }
                }
            }
            None => {
                a["error"] = json!("status.json missing or unreadable");
            }
        }
        agents.push(a);
    }
    let fee_state: Value = std::fs::read_to_string(root.join("flop-fee-state.json")).ok()
        .and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}));
    json!({
        "ts": now, "total": agents.len(), "agents": agents, "up": up,
        "fee": {"fee_flop": fee_state.get("fee").cloned().unwrap_or(json!(null)),
                "mult": fee_state.get("mult").cloned().unwrap_or(json!(null)),
                "ts": fee_state.get("ts").cloned().unwrap_or(json!(null))},
        "rpc_pool": crate::rpc_pool::ranking_json(),
        "total_balance": (total_bal * 1e6).round() / 1e6,
        "total_vouchers": (total_vouch * 100.0).round() / 100.0,
    })
}
fn truncate(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// /api/live is polled every ~5s by the browser but each build spawns
/// 2 curl subprocesses (flopscan + MintFleet). Cache 20s single-flight
/// per process: dashboard freshness only, no earning path reads this.
pub fn build_live_payload_cached(cfg: &DashboardConfig, now: i64) -> Value {
    static CACHE: OnceLock<Mutex<Option<(Instant, String, Value)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    let key = format!("{}:{}", cfg.staging, cfg.agent01_address);
    {
        let guard = cache.lock().unwrap();
        if let Some((t, k, v)) = guard.as_ref() {
            if *k == key && t.elapsed() < Duration::from_secs(20) {
                return v.clone();
            }
        }
    }
    let v = build_live_payload(cfg, now);
    *cache.lock().unwrap() = Some((Instant::now(), key, v.clone()));
    v
}

/// /api/fleet parses 10 status.json per hit; cache 5s per process.
pub fn build_fleet_payload_cached(root: &Path, now: i64) -> Value {
    static CACHE: OnceLock<Mutex<Option<(Instant, PathBuf, Value)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    {
        let guard = cache.lock().unwrap();
        if let Some((t, r, v)) = guard.as_ref() {
            if r == root && t.elapsed() < Duration::from_secs(5) {
                return v.clone();
            }
        }
    }
    let v = build_fleet_payload(root, now);
    *cache.lock().unwrap() = Some((Instant::now(), root.to_path_buf(), v.clone()));
    v
}

pub fn build_live_payload(cfg: &DashboardConfig, now: i64) -> Value {
    let mut bal: Option<f64> = None;
    let mut bal_src: Option<&str> = None;
    let mut vouch: Option<f64> = None;
    let mut vouch_src: Option<&str> = None;
    let mut refill: Option<Value> = None;
    let mut next_action: Option<Value> = None;
    if !cfg.staging && !cfg.agent01_address.is_empty() {
        let t = CurlTransport::default();
        if let Some(fs) = t
            .get(
                &format!(
                    "https://testnet.flopscan.io/api/accounts/{}",
                    cfg.agent01_address
                ),
                10,
            )
            .and_then(|r| r.json())
        {
            let raw = fs.get("balance").or_else(|| fs.get("free")).or_else(|| fs.get("total"));
            if let Some(raw) = raw.and_then(crate::util::json_f64)
                .and_then(|r| crate::util::nonnegative_amount(if r > 10000.0 { r / 1e18 } else { r }))
            {
                bal = Some(raw);
                bal_src = Some("flopscan");
            }
        }
        if let Some(mf) = t
            .get(
                &format!(
                    "https://flop.mintfleet.app/api/lookup?address={}",
                    cfg.agent01_address
                ),
                10,
            )
            .and_then(|r| r.json())
        {
            if bal.is_none() {
                if let Some(f) = mf.get("freeFlop").and_then(crate::util::json_f64)
                    .and_then(crate::util::nonnegative_amount)
                {
                    bal = Some(f);
                    bal_src = Some("mintfleet");
                }
            }
            if let Some(v) = mf.get("agentVoucher").and_then(crate::util::json_f64)
                .and_then(crate::util::nonnegative_amount)
            {
                vouch = Some(v);
                vouch_src = Some("mintfleet");
            }
            refill = mf.get("refillUnlocked").cloned();
            next_action = mf.get("nextAction").cloned();
        }
    }
    if bal.is_none() {
        if let Some(b) = read_trim(&cfg.agent01_dir.join("state/balance")).parse::<f64>().ok()
            .and_then(crate::util::nonnegative_amount)
        {
            bal = Some(b);
            bal_src = Some("state-file");
        }
    }
    if vouch.is_none() {
        let t = read_trim(&cfg.agent01_dir.join("state/vouchers"));
        if let Some(last) = t.split_whitespace().last() {
            if let Some(v) = last.parse::<f64>().ok().and_then(crate::util::nonnegative_amount) {
                vouch = Some(v);
                vouch_src = Some("state-file");
            }
        }
    }
    json!({
        "ts": now, "balance": bal, "balance_source": bal_src,
        "vouchers": vouch, "voucher_source": vouch_src,
        "refill_unlocked": refill, "next_action": next_action,
    })
}

pub fn build_logs_payload(agent01_dir: &Path, now: i64) -> Value {
    let day = crate::util::date_utc(now);
    let tail = |p: PathBuf, n: usize| -> Vec<String> { tail_lines(&p, n) };
    json!({
        "ts": now, "date": day,
        "state": {
            "balance": read_trim(&agent01_dir.join("state/balance")),
            "vouchers": read_trim(&agent01_dir.join("state/vouchers")),
            "last_faucet_result": read_trim(&agent01_dir.join("state/last_faucet_result")),
            "last_spend_decision": read_trim(&agent01_dir.join("state/last_spend_decision")),
        },
        "logs": {
            "faucet_loop": tail(agent01_dir.join(format!("logs/faucet-loop-{}.log", day)), 150),
            "loop": tail(agent01_dir.join(format!("logs/loop-{}.log", day)), 150),
            "faucet_raw": tail(agent01_dir.join(format!("logs/faucet-raw-{}.log", day)), 150),
            "reclaim": tail(agent01_dir.join(format!("logs/reclaim-{}.log", day)), 150),
        }
    })
}

/// Last n lines reading only the file tail (day logs grow to MBs;
/// /api/logs previously read 4 whole files per hit).
pub fn tail_lines(path: &Path, n: usize) -> Vec<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(_) => return Vec::new(),
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let start = len.saturating_sub(512 * 1024);
    if f.seek(SeekFrom::Start(start)).is_err() {
        return Vec::new();
    }
    let mut buf = Vec::new();
    if f.read_to_end(&mut buf).is_err() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&buf);
    let mut lines: Vec<&str> = text.lines().collect();
    if start > 0 && !lines.is_empty() {
        lines.remove(0); // partial first line
    }
    lines[lines.len().saturating_sub(n)..]
        .iter()
        .map(|s| s.to_string())
        .collect()
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Fleet index: overview + one tab per discovered agent,
/// names from state/agent_name, real total, recovery warning
/// per agent. If a generated dashboard/index.html exists it
/// is served instead (dashboard.py output, same payload).
pub fn render_index(cfg: &DashboardConfig, now: i64) -> String {
    let fleet = build_fleet_payload(&cfg.root, now);
    let mut tabs = String::from("<button data-tab=\"fleet\">Fleet</button>");
    let mut panels = String::new();
    let agents = fleet["agents"].as_array().cloned().unwrap_or_default();
    let mut rows = String::new();
    for a in &agents {
        let num = a["num"].as_str().unwrap_or("");
        let label = a["label"].as_str().unwrap_or("Agent");
        tabs.push_str(&format!("<button data-tab=\"agent-{}\">{}</button>", num, esc(label)));
        let recovery = a["recovery_state"].as_str().unwrap_or("");
        let parked = a["parked_channels"].as_u64().unwrap_or(0);
        rows.push_str(&format!(
            "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
            esc(label),
            if a["up"].as_bool().unwrap_or(false) { "up" } else { "down" },
            a["balance"],
            a["vouchers"],
            esc(a["balance_mode"].as_str().unwrap_or("unknown")),
            if parked > 0 {
                format!("<strong>parked {} FLOP / {} channel(s)</strong>", a["parked_escrow"], parked)
            } else {
                "—".to_string()
            },
            esc(a["last_spend"].as_str().unwrap_or(""))
        ));
        panels.push_str(&format!(
            "<section id=\"tab-agent-{}\" hidden><h2>{}</h2><p>Address: <code>{}</code></p><p>Balance: {} FLOP · Vouchers: {} · refillUnlocked: {}</p>{}<p>Mode: {} (mode balance {} FLOP, onboarding {}, funded-sdk approved {}) · effective caps escrow {} / fee {} / ceiling {}x · next threshold: {}</p><p>Escalation: {}</p><p>Faucet: {}</p><p>Last spend: {}</p><p>Next: {}</p></section>",
            num, esc(label),
            esc(a["address"].as_str().unwrap_or("")),
            a["balance"], a["vouchers"], esc(a["refill_unlocked"].as_str().unwrap_or("unknown")),
            if parked > 0 {
                format!("<p role=\"alert\" style=\"border:1px solid #b45309;padding:8px;border-radius:8px\"><strong>Recovery:</strong> {}</p>", esc(recovery))
            } else {
                String::new()
            },
            esc(a["balance_mode"].as_str().unwrap_or("unknown")),
            a["mode_balance"],
            esc(a["onboarding_stage"].as_str().unwrap_or("graduated")),
            a["funded_sdk_approved"],
            a["effective_escrow_cap"], a["effective_fee_max"], a["effective_ceiling_mult"],
            esc(a["next_threshold"].as_str().unwrap_or("")),
            esc(a["escalation_summary"].as_str().unwrap_or("rung 0")),
            esc(a["faucet"].as_str().unwrap_or("")),
            esc(a["last_spend"].as_str().unwrap_or("")),
            esc(a["next_action"].as_str().unwrap_or("")),
        ));
    }
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>FLOP fleet</title><style>*{{box-sizing:border-box}}body{{font-family:system-ui,sans-serif;margin:0 auto;max-width:1040px;padding:16px;overflow-x:hidden}}nav{{display:flex;flex-wrap:wrap;gap:6px}}button{{padding:8px 12px}}table{{border-collapse:collapse;width:100%;display:block;overflow-x:auto}}td,th{{border-bottom:1px solid #8884;padding:6px;text-align:left;word-break:break-word}}code{{word-break:break-all}}</style></head><body>\
<h1>FLOP fleet</h1><form method=\"post\" action=\"/logout\" style=\"float:right\"><button type=\"submit\">Log out</button></form><nav>{}</nav>\
<section id=\"tab-fleet\"><p>{}/{} up · total balance {} FLOP · total vouchers {}</p>\
<table><tr><th>Agent</th><th>State</th><th>Balance</th><th>Vouchers</th><th>Mode</th><th>Parked escrow</th><th>Last spend</th></tr>{}</table></section>\
{}<script>document.querySelectorAll('[data-tab]').forEach(b=>b.onclick=()=>{{document.querySelectorAll('section').forEach(s=>s.hidden=true);document.getElementById('tab-'+b.dataset.tab).hidden=false;}});</script></body></html>",
        tabs, fleet["up"], fleet["total"], fleet["total_balance"], fleet["total_vouchers"], rows, panels
    )
}

/// In-page login (repo-owner report §5.1): real form with
/// autocomplete, show/hide password, inline error. Contains
/// NO dashboard data, agent names or balances.
pub fn render_login(error: Option<&str>) -> String {
    let err = error
        .map(|e| format!("<p role=\"alert\" style=\"color:#b91c1c\">{}</p>", esc(e)))
        .unwrap_or_default();
    format!(
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>FLOP dashboard — log in</title><style>*{{box-sizing:border-box}}body{{font-family:system-ui,sans-serif;margin:0;padding:24px 16px;display:flex;justify-content:center}}main{{width:100%;max-width:380px}}label{{display:block;margin:14px 0 6px}}input{{width:100%;padding:12px;font-size:1rem;border:1px solid #888;border-radius:8px}}.row{{display:flex;gap:8px;align-items:stretch}}.row input{{flex:1}}button{{padding:12px 16px;font-size:1rem;border-radius:8px;cursor:pointer}}button[type=submit]{{width:100%;margin-top:18px}}</style></head><body><main><h1>FLOP dashboard</h1>{}<form method=\"post\" action=\"/login\" autocomplete=\"on\"><label for=\"username\">Username</label><input id=\"username\" name=\"username\" type=\"text\" autocomplete=\"username\" required autofocus><label for=\"password\">Password</label><div class=\"row\"><input id=\"password\" name=\"password\" type=\"password\" autocomplete=\"current-password\" required><button type=\"button\" id=\"toggle\" aria-label=\"Show password\">Show</button></div><button type=\"submit\">Log in</button></form><script>const p=document.getElementById('password'),t=document.getElementById('toggle');t.onclick=()=>{{const show=p.type==='password';p.type=show?'text':'password';t.textContent=show?'Hide':'Show';t.setAttribute('aria-label',show?'Hide password':'Show password');p.focus();}};</script></main></body></html>",
        err
    )
}

pub const SESSION_COOKIE: &str = "flop_session";
pub const SESSION_TTL_SECS: i64 = 7 * 86_400;
/// Session token: expiry.hmac where hmac is keyed by the
/// stored salt+digest (never printed, never the password).
pub fn session_token(salt: &str, digest: &str, expiry: i64) -> String {
    let mac = sha256_hex(format!("flop-session:{}:{}:{}", salt, digest, expiry).as_bytes());
    format!("{}.{}", expiry, mac)
}
pub fn check_session(cookie_header: Option<&str>, salt: &str, digest: &str, now: i64) -> bool {
    let header = match cookie_header {
        Some(h) => h,
        None => return false,
    };
    for part in header.split(';') {
        let part = part.trim();
        if let Some(v) = part.strip_prefix(&format!("{}=", SESSION_COOKIE)) {
            if let Some((exp, _mac)) = v.split_once('.') {
                if let Ok(expiry) = exp.parse::<i64>() {
                    if expiry > now && expiry <= now + SESSION_TTL_SECS + 300 {
                        return ct_eq(v, &session_token(salt, digest, expiry));
                    }
                }
            }
            return false;
        }
    }
    false
}
pub fn check_password(user: &str, pw: &str, salt: &str, digest: &str) -> bool {
    user == "flop" && ct_eq(&sha256_hex(format!("{}{}", salt, pw).as_bytes()), digest)
}
/// application/x-www-form-urlencoded field extraction.
pub fn form_field(body: &str, name: &str) -> Option<String> {
    for pair in body.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if url_decode(k) == name {
                return Some(url_decode(v));
            }
        }
    }
    None
}
fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => { out.push(b' '); i += 1; }
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(b) => { out.push(b); i += 3; }
                    Err(_) => { out.push(bytes[i]); i += 1; }
                }
            }
            b => { out.push(b); i += 1; }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

/// Per-IP login rate limit: 5 failures / 10 min -> locked
/// until window end. Pure state machine, unit-tested.
#[derive(Debug, Default)]
pub struct LoginLimiter {
    pub failures: std::collections::BTreeMap<String, Vec<i64>>,
}
impl LoginLimiter {
    pub const MAX_FAILURES: usize = 5;
    pub const WINDOW_SECS: i64 = 600;
    pub fn locked(&mut self, ip: &str, now: i64) -> Option<i64> {
        let v = self.failures.entry(ip.to_string()).or_default();
        v.retain(|t| now - *t < Self::WINDOW_SECS);
        if v.len() >= Self::MAX_FAILURES {
            Some(Self::WINDOW_SECS - (now - v[0]))
        } else {
            None
        }
    }
    pub fn record_failure(&mut self, ip: &str, now: i64) {
        let v = self.failures.entry(ip.to_string()).or_default();
        v.retain(|t| now - *t < Self::WINDOW_SECS);
        v.push(now);
    }
    pub fn record_success(&mut self, ip: &str) {
        self.failures.remove(ip);
    }
}
fn login_limiter() -> &'static Mutex<LoginLimiter> {
    static LIMITER: OnceLock<Mutex<LoginLimiter>> = OnceLock::new();
    LIMITER.get_or_init(|| Mutex::new(LoginLimiter::default()))
}

pub fn serve(cfg: DashboardConfig) -> std::io::Result<()> {
    let (salt, digest) = load_hash(&cfg.hash_file).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "no dashboard password hash (set .dashboard_pw_hash first)",
        )
    })?;
    let listener = TcpListener::bind((cfg.bind.as_str(), cfg.port))?;
    println!(
        "dashboard: http://{}:{}/ (login page + Basic fallback, user flop)",
        cfg.bind, cfg.port
    );
    for stream in listener.incoming() {
        if let Ok(mut stream) = stream {
            let cfg = cfg.clone();
            let (salt, digest) = (salt.clone(), digest.clone());
            std::thread::spawn(move || {
                let _ = handle(&mut stream, &cfg, &salt, &digest);
            });
        }
    }
    Ok(())
}

fn handle(
    stream: &mut std::net::TcpStream,
    cfg: &DashboardConfig,
    salt: &str,
    digest: &str,
) -> std::io::Result<()> {
    stream.set_read_timeout(Some(std::time::Duration::from_secs(10))).ok();
    let peer = stream.peer_addr().map(|a| a.ip().to_string()).unwrap_or_else(|_| "unknown".into());
    // Read headers then Content-Length body (login form).
    let mut raw: Vec<u8> = Vec::new();
    let mut buf = [0u8; 8192];
    let header_end;
    loop {
        let n = stream.read(&mut buf)?;
        if n == 0 { return Ok(()); }
        raw.extend_from_slice(&buf[..n]);
        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = pos + 4;
            break;
        }
        if raw.len() > 65536 { return Ok(()); }
    }
    let head = String::from_utf8_lossy(&raw[..header_end]).to_string();
    let mut content_length = 0usize;
    let mut auth: Option<String> = None;
    let mut cookie: Option<String> = None;
    let mut forwarded_proto = String::new();
    for line in head.lines().skip(1) {
        if let Some((k, v)) = line.split_once(':') {
            match k.trim().to_ascii_lowercase().as_str() {
                "content-length" => content_length = v.trim().parse().unwrap_or(0).min(16384),
                "authorization" => auth = Some(v.trim().to_string()),
                "cookie" => cookie = Some(v.trim().to_string()),
                "x-forwarded-proto" => forwarded_proto = v.trim().to_ascii_lowercase(),
                _ => {}
            }
        }
    }
    while raw.len() - header_end < content_length {
        let n = stream.read(&mut buf)?;
        if n == 0 { break; }
        raw.extend_from_slice(&buf[..n]);
    }
    let body = String::from_utf8_lossy(&raw[header_end..(header_end + content_length).min(raw.len())]).to_string();
    let first = head.lines().next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("GET").to_string();
    let path = parts.next().unwrap_or("/").split('?').next().unwrap_or("/").to_string();
    let now = now_epoch();
    let respond = |stream: &mut std::net::TcpStream, code: u16, ctype: &str, body: &[u8], extra: &str| -> std::io::Result<()> {
        let head = format!(
            "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store, no-cache, must-revalidate\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\n{}\r\n",
            code,
            match code { 200=>"OK",303=>"See Other",401=>"Unauthorized",404=>"Not Found",429=>"Too Many Requests",_=>"Error" },
            ctype, body.len(), extra
        );
        stream.write_all(head.as_bytes())?;
        if method != "HEAD" { stream.write_all(body)?; }
        Ok(())
    };
    let basic_ok = check_auth(auth.as_deref(), salt, digest);
    let authed = basic_ok || check_session(cookie.as_deref(), salt, digest, now);
    // Login/logout routes (unauthenticated, no dashboard data).
    if path == "/login" {
        if method == "GET" || method == "HEAD" {
            if authed {
                return respond(stream, 303, "text/plain", b"", "Location: /\r\n");
            }
            let html = render_login(None);
            return respond(stream, 200, "text/html; charset=utf-8", html.as_bytes(),
                "Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; form-action 'self'; base-uri 'none'\r\n");
        }
        if method == "POST" {
            let locked = login_limiter().lock().map(|mut l| l.locked(&peer, now)).unwrap_or(None);
            if let Some(retry) = locked {
                let html = render_login(Some("Too many failed attempts. Try again later."));
                return respond(stream, 429, "text/html; charset=utf-8", html.as_bytes(),
                    &format!("Retry-After: {}\r\n", retry.max(1)));
            }
            let user = form_field(&body, "username").unwrap_or_default();
            let pw = form_field(&body, "password").unwrap_or_default();
            if check_password(&user, &pw, salt, digest) {
                if let Ok(mut l) = login_limiter().lock() { l.record_success(&peer); }
                let token = session_token(salt, digest, now + SESSION_TTL_SECS);
                let secure = if forwarded_proto == "https" { "; Secure" } else { "" };
                return respond(stream, 303, "text/plain", b"",
                    &format!("Location: /\r\nSet-Cookie: {}={}; HttpOnly; SameSite=Lax; Path=/; Max-Age={}{}\r\n", SESSION_COOKIE, token, SESSION_TTL_SECS, secure));
            }
            if let Ok(mut l) = login_limiter().lock() { l.record_failure(&peer, now); }
            let html = render_login(Some("Incorrect username or password."));
            return respond(stream, 401, "text/html; charset=utf-8", html.as_bytes(), "");
        }
    }
    if path == "/logout" && method == "POST" {
        return respond(stream, 303, "text/plain", b"",
            &format!("Location: /login\r\nSet-Cookie: {}=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0\r\n", SESSION_COOKIE));
    }
    if !authed {
        // Wrong Basic credentials count toward the limiter;
        // credential-less probes (health checks) do not.
        if auth.is_some() {
            if let Ok(mut l) = login_limiter().lock() { l.record_failure(&peer, now); }
        }
        if path == "/" || path == "/index.html" {
            // 401 + login page: health checks still see 401,
            // browsers get a real form (no Basic popup), and
            // no dashboard data leaks.
            let html = render_login(None);
            return respond(stream, 401, "text/html; charset=utf-8", html.as_bytes(),
                "Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; form-action 'self'; base-uri 'none'\r\n");
        }
        return respond(stream, 401, "application/json", b"{\"error\":\"login required\"}\n", "");
    }
    match path.as_str() {
        "/api/live" => {
            let body = build_live_payload_cached(cfg, now).to_string();
            respond(stream, 200, "application/json; charset=utf-8", body.as_bytes(), "")
        }
        "/api/fleet" => {
            let body = build_fleet_payload_cached(&cfg.root, now).to_string();
            respond(stream, 200, "application/json; charset=utf-8", body.as_bytes(), "")
        }
        "/api/logs" => {
            let body = build_logs_payload(&cfg.agent01_dir, now).to_string();
            respond(stream, 200, "application/json; charset=utf-8", body.as_bytes(), "")
        }
        "/" | "/index.html" => {
            let generated = cfg.dash_dir.join("index.html");
            if let Ok(html) = std::fs::read(&generated) {
                respond(stream, 200, "text/html; charset=utf-8", &html, "")
            } else {
                let html = render_index(cfg, now);
                respond(stream, 200, "text/html; charset=utf-8", html.as_bytes(), "")
            }
        }
        "/status.json" => {
            let p = cfg.dash_dir.join("status.json");
            match std::fs::read(&p) {
                Ok(b) => respond(stream, 200, "application/json", &b, ""),
                Err(_) => respond(stream, 404, "text/plain", b"not found\n", ""),
            }
        }
        _ => respond(stream, 404, "text/plain", b"not found\n", ""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn auth_hash_format() {
        let salt = "testsalt";
        let digest = sha256_hex(format!("{}hunter2", salt).as_bytes());
        // base64("flop:hunter2")
        assert!(check_auth(Some("Basic ZmxvcDpodW50ZXIy"), salt, &digest));
        assert!(!check_auth(Some("Basic ZmxvcDp3cm9uZw=="), salt, &digest));
        assert!(!check_auth(None, salt, &digest));
        assert!(!check_auth(Some("Basic ZXZpbDpodW50ZXIy"), salt, &digest)); // evil:hunter2
    }
    #[test]
    fn fleet_payload_totals_only_up() {
        let root = std::env::temp_dir().join(format!("flop-dash-test-{}", crate::util::rand_u64()));
        for n in 1..=2u32 {
            let dir = crate::config::FleetConfig::agent_dir(&root, n).join("dashboard");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join("status.json"),
                json!({"agent":"addr","balance_flop":"10.5","voucher_units":"2.5",
                       "last_faucet_result":"ok","last_spend_decision":"settled",
                       "generated_utc":"2026-12-14T00:00:00Z"})
                .to_string(),
            )
            .unwrap();
        }
        let now = now_epoch();
        let p = build_fleet_payload(&root, now);
        assert_eq!(p["up"], 2);
        assert_eq!(p["total"], 2);
        assert_eq!(p["total_balance"], 21.0);
        assert_eq!(p["total_vouchers"], 5.0);
        assert_eq!(p["agents"].as_array().unwrap().len(), 2);
        // unknown balance/vouchers render null, never 0.0, and are
        // excluded from totals (not summed as zero-balance agents)
        let dir = crate::config::FleetConfig::agent_dir(&root, 3).join("dashboard");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("status.json"),
            json!({"agent":"addr3","balance_flop":"unknown","voucher_units":"-2.5",
                   "generated_utc":"2026-12-14T00:00:00Z"})
            .to_string(),
        )
        .unwrap();
        let p = build_fleet_payload(&root, now);
        let a3 = &p["agents"].as_array().unwrap()[2];
        assert_eq!(a3["balance"], json!(null));
        assert_eq!(a3["vouchers"], json!(null), "negative clamps to unknown");
        assert_eq!(p["total_balance"], 21.0);
        assert_eq!(p["total_vouchers"], 5.0);
    }
    #[test]
    fn next_claim_logic() {
        let now = 1_800_000_000i64;
        assert_eq!(next_claim(0, now + 3600, false, now), (now + 3600, "parked: ip-budget/cooldown until"));
        assert_eq!(next_claim(now - 3600, 0, false, now).0, now - 3600 + 86400);
        assert_eq!(next_claim(now - 90000, 0, true, now).0, now);
        assert!(next_claim(0, 0, true, now).1.contains("treasury"));
        assert!(next_claim(0, 0, false, now).1.contains("shooting"));
    }
    #[test]
    fn tail_lines_reads_only_tail() {
        let dir = std::env::temp_dir().join(format!("flop-tail-test-{}", crate::util::rand_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("day.log");
        let mut text = String::new();
        for i in 0..5000 {
            text.push_str(&format!("line-{:05} {}\n", i, "x".repeat(120)));
        }
        std::fs::write(&p, text).unwrap();
        let tail = tail_lines(&p, 3);
        assert_eq!(tail.len(), 3);
        assert!(tail[2].starts_with("line-04999"), "{}", tail[2]);
        assert!(tail_lines(&dir.join("missing.log"), 3).is_empty());
    }
    #[test]
    fn index_tabs_match_existing_agents() {
        let root = std::env::temp_dir().join(format!("flop-tabs-{}", crate::util::rand_u64()));
        for n in [1u32, 3, 7] {
            std::fs::create_dir_all(crate::config::FleetConfig::agent_dir(&root, n)).unwrap();
        }
        let cfg = DashboardConfig {
            root: root.clone(),
            agent01_dir: root.clone(),
            dash_dir: root.clone(),
            hash_file: PathBuf::from("/nonexistent"),
            bind: "127.0.0.1".into(),
            port: 0,
            agent01_address: String::new(),
            staging: true,
        };
        let html = render_index(&cfg, now_epoch());
        assert_eq!(html.matches("data-tab=").count(), 4); // fleet + 3 discovered agents
        assert!(html.contains("viewport"));
        assert!(html.contains("/logout"));
    }
    #[test]
    fn login_session_and_limiter() {
        let salt = "testsalt";
        let digest = sha256_hex(format!("{}hunter2", salt).as_bytes());
        let now = 1_700_000_000i64;
        let token = session_token(salt, &digest, now + 3600);
        assert!(check_session(Some(&format!("flop_session={}", token)), salt, &digest, now));
        assert!(!check_session(Some(&format!("flop_session={}x", token)), salt, &digest, now));
        let expired = session_token(salt, &digest, now - 1);
        assert!(!check_session(Some(&format!("flop_session={}", expired)), salt, &digest, now));
        assert!(check_password("flop", "hunter2", salt, &digest));
        assert!(!check_password("flop", "wrong", salt, &digest));
        assert_eq!(form_field("username=flop&password=a+b%21", "password").unwrap(), "a b!");
        let html = render_login(Some("Incorrect username or password."));
        assert!(html.contains("autocomplete=\"current-password\""));
        assert!(html.contains("Show"));
        assert!(html.contains("Incorrect username or password."));
        assert!(html.contains("viewport"));
        assert!(!html.contains("vouchers"), "login page must carry no dashboard data");
        let mut lim = LoginLimiter::default();
        for i in 0..5 { lim.record_failure("1.2.3.4", now + i); }
        assert!(lim.locked("1.2.3.4", now + 10).is_some());
        assert!(lim.locked("5.6.7.8", now + 10).is_none());
        lim.record_success("1.2.3.4");
        assert!(lim.locked("1.2.3.4", now + 10).is_none());
    }
    #[test]
    fn fleet_names_and_recovery() {
        let root = std::env::temp_dir().join(format!("flop-names-{}", crate::util::rand_u64()));
        let base = crate::config::FleetConfig::agent_dir(&root, 7);
        std::fs::create_dir_all(base.join("dashboard")).unwrap();
        std::fs::create_dir_all(base.join("state")).unwrap();
        std::fs::write(base.join("state/agent_name"), "polibrise\n").unwrap();
        std::fs::write(base.join("dashboard/status.json"), json!({
            "agent":"addr7","balance_flop":"0.0526","voucher_units":"1.0",
            "generated_utc":"2026-12-17T00:00:00Z",
            "reclaim_queue":{"known_channels":2,"parked_escrow_flop":4.374,
              "recovery_state":"reclaim blocked: fee_est > free","mult_needed":3.47}
        }).to_string()).unwrap();
        let p = build_fleet_payload(&root, now_epoch());
        assert_eq!(p["total"], 1);
        assert_eq!(p["agents"][0]["name"], "polibrise");
        assert_eq!(p["agents"][0]["label"], "polibrise (07)");
        assert_eq!(p["agents"][0]["parked_channels"], 2);
    }

}
