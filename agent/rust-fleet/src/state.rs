//! Per-agent state files: same names/formats as the shell master so the
//! Rust daemon and shell master can read each other's state during
//! migration (documented in README). Atomic writes + lock files.
use crate::config::AgentConfig;
use crate::guards::{Attempts, FailTracker, MinerOutcome};
use crate::util::{atomic_write_str, date_utc, iso_utc, read_trim, FileLock};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct AgentState {
    pub cfg: AgentConfig,
}
impl AgentState {
    pub fn new(cfg: AgentConfig) -> Self {
        let _ = std::fs::create_dir_all(cfg.state_dir());
        let _ = std::fs::create_dir_all(cfg.log_dir());
        let _ = std::fs::create_dir_all(cfg.dash_dir());
        AgentState { cfg }
    }
    fn p(&self, name: &str) -> PathBuf {
        self.cfg.state_dir().join(name)
    }
    pub fn get(&self, name: &str) -> String {
        read_trim(&self.p(name))
    }
    pub fn put(&self, name: &str, value: &str) {
        let _ = atomic_write_str(&self.p(name), value);
    }
    pub fn del(&self, name: &str) {
        let _ = std::fs::remove_file(self.p(name));
    }
    pub fn get_json(&self, name: &str) -> Option<Value> {
        std::fs::read_to_string(self.p(name))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
    }
    pub fn put_json(&self, name: &str, v: &Value) {
        let _ = atomic_write_str(&self.p(name), &v.to_string());
    }
    pub fn balance(&self) -> Option<f64> {
        let b = self.get("balance");
        if b.is_empty() || b == "unknown" {
            None
        } else {
            b.parse().ok()
        }
    }
    pub fn attempts(&self, now: i64) -> Attempts {
        Attempts::today(
            &self.get("last_spend_date"),
            &self.get("spend_count_today"),
            &date_utc(now),
        )
    }
    pub fn begin_attempt(&self, now: i64, label: &str, miner: &str, escrow: f64) -> u32 {
        let a = self.attempts(now);
        self.put("last_spend_date", &a.date);
        self.put("spend_count_today", &(a.count + 1).to_string());
        self.put("last_spend_started_at", &now.to_string());
        self.put_json(
            "spend_snapshot.json",
            &json!({
                "label": label, "miner": miner, "escrow": format!("{:.6}", escrow),
                "voucher_units_before": self.get("voucher_units"),
                "mintfleet_vouchers_before": self.get("mintfleet_vouchers"),
                "refill_before": self.get("mintfleet_refill_unlocked"),
                "balance_before": self.get("balance"),
                "started_at": now,
            }),
        );
        a.count + 1
    }
    pub fn fail_tracker(&self) -> FailTracker {
        FailTracker {
            consec: self.get("consec_failures").parse().unwrap_or(0),
            paused_until: self.get("spend_paused_until").parse().unwrap_or(0),
        }
    }
    pub fn save_fail_tracker(&self, t: &FailTracker, settled: bool) {
        self.put("consec_failures", &t.consec.to_string());
        if t.paused_until > 0 {
            self.put("spend_paused_until", &t.paused_until.to_string());
        }
        if settled {
            let _ = std::fs::remove_file(self.p("faucet_needs_spend"));
            self.del("faucet_blocked_until");
        }
    }
    pub fn miner_outcomes(&self) -> BTreeMap<String, MinerOutcome> {
        self.get_json("miner_outcomes.json")
            .map(|v| crate::guards::parse_miner_outcomes(&v))
            .unwrap_or_default()
    }
    pub fn record_miner_outcome(&self, miner: &str, settled: bool, now: i64) {
        let _lock = FileLock::acquire(
            &self.p("miner_outcomes.lock"),
            Duration::from_secs(10),
            120,
        );
        let mut d = self.get_json("miner_outcomes.json").unwrap_or(json!({}));
        if !d.is_object() {
            d = json!({});
        }
        let e = d
            .as_object_mut()
            .unwrap()
            .entry(miner.to_string())
            .or_insert_with(|| json!({"settled":0,"failed":0}));
        let key = if settled { "settled" } else { "failed" };
        e[key] = json!(e.get(key).and_then(|v| v.as_u64()).unwrap_or(0) + 1);
        e["last"] = json!(key);
        e["last_utc"] = json!(iso_utc(now));
        self.put_json("miner_outcomes.json", &d);
    }
    pub fn cooled_miners(&self) -> BTreeMap<String, f64> {
        self.get_json("cooled_miners.json")
            .map(|v| crate::guards::parse_cooled(&v))
            .unwrap_or_default()
    }
    pub fn cool_miner(&self, miner: &str, mins: f64, now: i64) {
        let _lock = FileLock::acquire(&self.p("cooled_miners.lock"), Duration::from_secs(10), 120);
        let mut d: BTreeMap<String, f64> = self
            .cooled_miners()
            .into_iter()
            .filter(|(_, until)| *until > now as f64)
            .collect();
        d.insert(miner.to_string(), now as f64 + mins * 60.0);
        self.put_json("cooled_miners.json", &json!(d));
    }
    pub fn known_channels(&self) -> Vec<Value> {
        self.get_json("known_channels.json")
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
    }
    /// dashboard/status.json — same keys dashboard.py + /api/fleet read.
    pub fn write_status(&self, now: i64, dry_run: bool, cheapest: &Value) {
        let status = json!({
            "generated_utc": iso_utc(now),
            "agent": self.cfg.address,
            "did": self.cfg.did,
            "balance_flop": if self.get("balance").is_empty() { "unknown".to_string() } else { self.get("balance") },
            "vouchers_streams_recent": if self.get("vouchers").is_empty() { "unknown".to_string() } else { self.get("vouchers") },
            "voucher_units": if self.get("voucher_units").is_empty() { "unknown".to_string() } else { self.get("voucher_units") },
            "voucher_detail": self.get_json("voucher_detail.json").unwrap_or(json!({})),
            "mintfleet_refill_unlocked": if self.get("mintfleet_refill_unlocked").is_empty() { "unknown".to_string() } else { self.get("mintfleet_refill_unlocked") },
            "mintfleet_next_action": if self.get("mintfleet_next_action").is_empty() { "unknown".to_string() } else { self.get("mintfleet_next_action") },
            "balance_source": if self.get("balance_source").is_empty() { "unknown".to_string() } else { self.get("balance_source") },
            "voucher_source": if self.get("voucher_source").is_empty() { "unknown".to_string() } else { self.get("voucher_source") },
            "last_session": self.get_json("last_session.json").unwrap_or(json!({})),
            "last_faucet_result": if self.get("last_faucet_result").is_empty() { "never attempted".to_string() } else { self.get("last_faucet_result") },
            "next_faucet_window_utc": "dedicated faucet-loop (~30s cadence)",
            "last_spend_decision": if self.get("last_spend_decision").is_empty() { "none yet".to_string() } else { self.get("last_spend_decision") },
            "cheapest_offers": cheapest,
            "dry_run": if dry_run { "1" } else { "0" },
            "explorer": format!("https://testnet.flopscan.io/account/{}", self.cfg.address),
            "engine": "rust-fleetd",
        });
        let path = self.cfg.dash_dir().join("status.json");
        let _ = atomic_write_str(&path, &serde_json::to_string_pretty(&status).unwrap());
    }
    pub fn log(&self, level: &str, msg: &str, now: i64) {
        let line = json!({"ts": iso_utc(now), "level": level, "msg": msg, "agent": self.cfg.label()});
        println!("{} [{}] {} {}", iso_utc(now), level, self.cfg.label(), msg);
        let path = self
            .cfg
            .log_dir()
            .join(format!("flop-loop-{}.jsonl", date_utc(now)));
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(f, "{}", line);
        }
    }
}
