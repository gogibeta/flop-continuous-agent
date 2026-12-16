//! Dashboard HTTP server (std TCP, threaded): Basic Auth with the existing
//! salt$sha256(salt+password) hash format, /, /api/live, /api/fleet,
//! /api/logs — payload-compatible with serve-dashboard-auth.py. 11 tabs:
//! fleet overview + one tab per discovered agent (any count) rendered from status.json data.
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
    for n in crate::config::discover_agent_nums(root) {
        let base = crate::config::FleetConfig::agent_dir(root, n);
        if !base.is_dir() {
            continue; // removed agent: no phantom tab/row
        }
        let sp = base.join("dashboard/status.json");
        let mut a = json!({"num": format!("{:02}", n), "up": false});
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
                // Redesign fields: attempts, refill, next claim, fee.
                let today = crate::util::date_utc(now);
                a["attempts_today"] = json!(if read_trim(&base.join("state/last_spend_date")) == today {
                    read_trim(&base.join("state/spend_count_today")).parse::<u32>().unwrap_or(0)
                } else { 0 });
                a["attempts_max"] = json!(24);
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
                a["priority_today"] = json!(crate::faucet::faucet_priority(n, now.div_euclid(86400)));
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
                let is_up = age <= 2400;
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

/// Index: Fleet + one tab per discovered agent (any count), data from /api/fleet + status files.
/// If a generated dashboard/index.html exists it is served instead (static
/// compatibility with dashboard.py output).
pub fn render_index(cfg: &DashboardConfig, now: i64) -> String {
    let fleet = build_fleet_payload(&cfg.root, now);
    let mut tabs = String::from("<button data-tab=\"fleet\">Fleet</button>");
    let mut panels = String::new();
    let agents = fleet["agents"].as_array().cloned().unwrap_or_default();
    let mut rows = String::new();
    for a in &agents {
        let num = a["num"].as_str().unwrap_or("");
        tabs.push_str(&format!("<button data-tab=\"agent-{}\">Agent {}</button>", num, num));
        rows.push_str(&format!(
            "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
            esc(num),
            if a["up"].as_bool().unwrap_or(false) { "up" } else { "down" },
            a["balance"],
            a["vouchers"],
            esc(a["balance_mode"].as_str().unwrap_or("unknown")),
            esc(a["last_spend"].as_str().unwrap_or(""))
        ));
        panels.push_str(&format!(
            "<section id=\"tab-agent-{}\" hidden><h2>Agent {}</h2><p>Address: <code>{}</code></p><p>Balance: {} FLOP · Vouchers: {}</p><p>Mode: {} (mode balance {} FLOP, onboarding {}, funded-sdk approved {}) · effective caps escrow {} / fee {} / ceiling {}x · next threshold: {}</p><p>Faucet: {}</p><p>Last spend: {}</p><p>Next: {}</p></section>",
            num, num,
            esc(a["address"].as_str().unwrap_or("")),
            a["balance"], a["vouchers"],
            esc(a["balance_mode"].as_str().unwrap_or("unknown")),
            a["mode_balance"],
            esc(a["onboarding_stage"].as_str().unwrap_or("graduated")),
            a["funded_sdk_approved"],
            a["effective_escrow_cap"], a["effective_fee_max"], a["effective_ceiling_mult"],
            esc(a["next_threshold"].as_str().unwrap_or("")),
            esc(a["faucet"].as_str().unwrap_or("")),
            esc(a["last_spend"].as_str().unwrap_or("")),
            esc(a["next_action"].as_str().unwrap_or("")),
        ));
    }
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>FLOP fleet</title></head><body>\
<h1>FLOP fleet (rust-fleetd)</h1><nav>{}</nav>\
<section id=\"tab-fleet\"><p>{}/{} up · total balance {} FLOP · total vouchers {}</p>\
<table><tr><th>Agent</th><th>State</th><th>Balance</th><th>Vouchers</th><th>Mode</th><th>Last spend</th></tr>{}</table></section>\
{}<script>document.querySelectorAll('[data-tab]').forEach(b=>b.onclick=()=>{{document.querySelectorAll('section').forEach(s=>s.hidden=true);document.getElementById('tab-'+b.dataset.tab).hidden=false;}});</script></body></html>",
        tabs, fleet["up"], fleet["total"], fleet["total_balance"], fleet["total_vouchers"], rows, panels
    )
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
        "dashboard: http://{}:{}/ (Basic Auth, user flop)",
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
    let mut buf = [0u8; 16384];
    let n = stream.read(&mut buf)?;
    let req = String::from_utf8_lossy(&buf[..n]).to_string();
    let mut lines = req.lines();
    let first = lines.next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("GET");
    let path = parts.next().unwrap_or("/").split('?').next().unwrap_or("/");
    let auth = lines.find_map(|l| {
        let (k, v) = l.split_once(':')?;
        if k.trim().eq_ignore_ascii_case("authorization") {
            Some(v.trim().to_string())
        } else {
            None
        }
    });
    let respond = |stream: &mut std::net::TcpStream,
                   code: u16,
                   ctype: &str,
                   body: &[u8],
                   extra: &str|
     -> std::io::Result<()> {
        let head = format!(
            "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\n{}\r\n",
            code,
            match code {
                200 => "OK",
                401 => "Unauthorized",
                404 => "Not Found",
                _ => "Error",
            },
            ctype,
            body.len(),
            extra
        );
        stream.write_all(head.as_bytes())?;
        if method != "HEAD" {
            stream.write_all(body)?;
        }
        Ok(())
    };
    if !check_auth(auth.as_deref(), salt, digest) {
        return respond(
            stream,
            401,
            "text/plain",
            b"Password required to open the FLOP dashboard.\n",
            "WWW-Authenticate: Basic realm=\"FLOP dashboard\"\r\n",
        );
    }
    let now = now_epoch();
    match path {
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
        for n in [1u32, 6, 7, 8, 10] {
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
        assert_eq!(html.matches("data-tab=").count(), 6); // fleet + 5 agents
    }
}
