//! Per-agent state files: same names/formats as the shell master so the
//! Rust daemon and shell master can read each other's state during
//! migration (documented in README). Atomic writes + lock files.
use crate::config::AgentConfig;
use crate::guards::{Attempts, FailTracker, MinerOutcome};
use crate::util::{
    atomic_write_fast, atomic_write_str, atomic_write_str_fast_if_changed, date_utc, iso_utc,
    read_trim, FileLock,
};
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
        // Fsync only state whose loss could double-spend/double-claim:
        // faucet nonce persisted before POST, attempt counter/date,
        // egress/blocked bookkeeping. Telemetry (balance, decisions,
        // mintfleet mirrors) is write-if-changed without fsync.
        const CRITICAL: [&str; 14] = [
            "last_faucet_nonce",
            "spend_count_today",
            "last_spend_date",
            "catalog_attempts_today",
            "catalog_attempts_date",
            "spend_probe_pending",
            "last_spend_started_at",
            "last_counted_attempt_at",
            "nonsettled_fee_today",
            "nonsettled_fee_date",
            "faucet_egress_key",
            "faucet_direct_blocked_until",
            "faucet_blocked_until",
            "last_grant",
        ];
        if CRITICAL.contains(&name) {
            let _ = atomic_write_str(&self.p(name), value);
        } else {
            let _ = atomic_write_str_fast_if_changed(&self.p(name), value);
        }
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
        // spend_snapshot is the attempt record (fsync); shared offer
        // snapshots / cheapest / mirrors are telemetry (fast, and
        // skipped entirely when byte-identical to the last cycle).
        if name == "spend_snapshot.json" {
            let _ = atomic_write_str(&self.p(name), &v.to_string());
        } else {
            let _ = atomic_write_str_fast_if_changed(&self.p(name), &v.to_string());
        }
    }
    pub fn balance(&self) -> Option<f64> {
        let b = self.get("balance");
        if b.is_empty() || b == "unknown" {
            None
        } else {
            // Negative/NaN reads clamp to unknown, -0.0 to 0.0.
            b.parse::<f64>().ok().and_then(crate::util::nonnegative_amount)
        }
    }
    /// Last counted attempt start (high-mult spacing), 0 = none.
    pub fn last_counted_attempt_at(&self) -> i64 {
        self.get("last_counted_attempt_at").parse().unwrap_or(0)
    }
    /// Today's summed fees of non-settled counted attempts
    /// (fee-loss budget ledger, UTC rollover).
    pub fn nonsettled_fee_today(&self, now: i64) -> f64 {
        if self.get("nonsettled_fee_date") == date_utc(now) {
            self.get("nonsettled_fee_today")
                .parse::<f64>()
                .ok()
                .and_then(crate::util::nonnegative_amount)
                .unwrap_or(0.0)
        } else {
            0.0
        }
    }
    pub fn add_nonsettled_fee(&self, now: i64, fee: f64) {
        if !(fee.is_finite() && fee > 0.0) {
            return;
        }
        // Parallel batch siblings finish concurrently; unlocked
        // read-modify-write lost fees and under-enforced the
        // fee-loss budget exactly on all-fail batches (#96).
        let _lock = FileLock::acquire(&self.p("nonsettled_fee.lock"), Duration::from_secs(30), 120);
        let total = self.nonsettled_fee_today(now) + fee;
        self.put("nonsettled_fee_date", &date_utc(now));
        self.put("nonsettled_fee_today", &crate::util::esc6(total));
    }
    /// #131 separate probe ledger (same bounds 6 / 3.54): normal
    /// activity must not exhaust probe bounds and vice versa.
    pub fn probe_attempts_today(&self, now: i64) -> u32 {
        if self.get("probe_attempts_date") == date_utc(now) {
            self.get("probe_attempts_today").trim().parse().unwrap_or(0)
        } else { 0 }
    }
    pub fn probe_nonsettled_fee_today(&self, now: i64) -> f64 {
        if self.get("probe_nonsettled_fee_date") == date_utc(now) {
            self.get("probe_nonsettled_fee_today").parse::<f64>().ok()
                .and_then(crate::util::nonnegative_amount).unwrap_or(0.0)
        } else { 0.0 }
    }
    pub fn add_nonsettled_fee_probe(&self, now: i64, fee: f64, probe: bool) {
        self.add_nonsettled_fee(now, fee);
        if probe && fee.is_finite() && fee > 0.0 {
            let _lock = FileLock::acquire(&self.p("probe_fee.lock"), Duration::from_secs(30), 120);
            let total = self.probe_nonsettled_fee_today(now) + fee;
            self.put("probe_nonsettled_fee_date", &date_utc(now));
            self.put("probe_nonsettled_fee_today", &crate::util::esc6(total));
        }
    }
    pub fn attempts(&self, now: i64) -> Attempts {
        Attempts::today(
            &self.get("last_spend_date"),
            &self.get("spend_count_today"),
            &date_utc(now),
        )
    }
    /// Catalog attempts today (UTC rollover), for the >60x
    /// 2/day catalog budget (16 Dec opt).
    pub fn catalog_attempts_today(&self, now: i64) -> u32 {
        if self.get("catalog_attempts_date") == date_utc(now) {
            self.get("catalog_attempts_today").trim().parse().unwrap_or(0)
        } else {
            0
        }
    }
    pub fn begin_attempt(&self, now: i64, label: &str, miner: &str, escrow: f64) -> (u32, String) {
        self.begin_attempt_probe(now, label, miner, escrow, false)
    }
    pub fn begin_attempt_probe(&self, now: i64, label: &str, miner: &str, escrow: f64, probe: bool) -> (u32, String) {
        let _lock = FileLock::acquire(&self.p("attempts.lock"), Duration::from_secs(30), 120);
        let a = self.attempts(now);
        self.put("last_spend_date", &a.date);
        self.put("spend_count_today", &(a.count + 1).to_string());
        if label == "catalog-14b" {
            let c = self.catalog_attempts_today(now);
            self.put("catalog_attempts_date", &date_utc(now));
            self.put("catalog_attempts_today", &(c + 1).to_string());
        }
        if probe {
            let c = self.probe_attempts_today(now);
            self.put("probe_attempts_date", &date_utc(now));
            self.put("probe_attempts_today", &(c + 1).to_string());
        }
        self.put("last_spend_started_at", &now.to_string());
        self.put("last_counted_attempt_at", &now.to_string());
        // Same-source delta proof needs a FRESH MintFleet before
        // read: a stale mintfleet_vouchers mirror (>300s, fetch
        // failing) would attribute an earlier mint to this attempt.
        let mf_updated: i64 = self.get("mintfleet_vouchers_updated").parse()
            .unwrap_or_else(|_| self.get("mintfleet_updated").parse().unwrap_or(0));
        let mf_before = if mf_updated > 0 && now - mf_updated <= 300 {
            self.get("mintfleet_vouchers")
        } else {
            String::new()
        };
        let id = format!("{}-{}-{}", now, crate::util::truncate_chars(miner, 8), crate::util::rand_u64() % 1_000_000);
        let snap = json!({
            "label": label, "miner": miner, "escrow": format!("{:.6}", escrow),
            "voucher_units_before": self.get("voucher_units"),
            "mintfleet_vouchers_before": mf_before,
            "mintfleet_updated_before": mf_updated,
            "refill_before": self.get("mintfleet_refill_unlocked"),
            "balance_before": self.get("balance"),
            "started_at": now, "attempt_id": id, "probe": probe,
        });
        self.put_json(&format!("spend_snapshot-{}.json", id), &snap);
        self.put_json("spend_snapshot.json", &snap);
        (a.count + 1, id)
    }
    /// Refund one counted attempt proven pre-open (fee-ceiling refusal,
    /// no channel, no tx submitted — wrapper/bridge guarantee). The
    /// attempt is counted before the wrapper runs so a crash mid-
    /// session can never exceed 24/day; this only reverses the count
    /// when the refusal is proven to have spent nothing. Same UTC day
    /// as the attempt start only; never below zero; no double refund
    /// (caller classifies once per executed session).
    pub fn refund_attempt(&self, started_at: i64) -> bool { self.refund_attempt_id(started_at, None) }
    pub fn refund_attempt_id(&self, started_at: i64, attempt_id: Option<&str>) -> bool {
        self.refund_attempt_id_spacing(started_at, attempt_id, true)
    }
    /// Refund; `clear_spacing=false` for parallel batches, where
    /// siblings share started_at and one preopen refund must not
    /// erase the counted siblings' high-mult spacing (#96).
    pub fn refund_attempt_id_spacing(&self, started_at: i64, attempt_id: Option<&str>, clear_spacing: bool) -> bool {
        let _lock = FileLock::acquire(&self.p("attempts.lock"), Duration::from_secs(30), 120);
        if self.get("last_spend_date") != date_utc(started_at) {
            return false;
        }
        let count: u32 = self.get("spend_count_today").trim().parse().unwrap_or(0);
        if count == 0 {
            return false;
        }
        self.put("spend_count_today", &(count - 1).to_string());
        // A refunded attempt was never counted: it must not impose
        // high-mult spacing on the next attempt.
        if clear_spacing && self.last_counted_attempt_at() == started_at {
            self.put("last_counted_attempt_at", "0");
        }
        // A proven pre-open catalog refusal also refunds the
        // catalog budget slot (nothing was spent).
        let snap_name = attempt_id.map(|i| format!("spend_snapshot-{}.json", i)).unwrap_or_else(|| "spend_snapshot.json".into());
        let label = self
            .get_json(&snap_name)
            .and_then(|v| v.get("label").and_then(|x| x.as_str()).map(String::from))
            .unwrap_or_default();
        if label == "catalog-14b" {
            let c = self.catalog_attempts_today(started_at);
            if c > 0 {
                self.put("catalog_attempts_today", &(c - 1).to_string());
            }
        }
        let was_probe = self.get_json(&snap_name)
            .and_then(|v| v.get("probe").and_then(|x| x.as_bool())).unwrap_or(false);
        if was_probe {
            let c = self.probe_attempts_today(started_at);
            if c > 0 { self.put("probe_attempts_today", &(c - 1).to_string()); }
        }
        true
    }
    pub fn fail_tracker(&self) -> FailTracker {
        FailTracker {
            consec: self.get("consec_failures").parse().unwrap_or(0),
            consec_costly: self.get("consec_costly_failures").parse().unwrap_or(0),
            paused_until: self.get("spend_paused_until").parse().unwrap_or(0),
            probe_pending: self.get("spend_probe_pending") == "1",
        }
    }
    pub fn note_outcome(&self, g: &crate::config::Guards, outcome: crate::guards::Outcome, now: i64, settled: bool) {
        self.note_outcome_costly(g, outcome, now, settled, false)
    }
    pub fn note_outcome_costly(&self, g: &crate::config::Guards, outcome: crate::guards::Outcome, now: i64, settled: bool, costly: bool) {
        let _lock = FileLock::acquire(&self.p("fail_tracker.lock"), Duration::from_secs(10), 120);
        let mut t = self.fail_tracker();
        t.note_costly(g, outcome, costly, now);
        self.save_fail_tracker(&t, settled);
    }
    pub fn save_fail_tracker(&self, t: &FailTracker, settled: bool) {
        self.put("consec_failures", &t.consec.to_string());
        self.put("consec_costly_failures", &t.consec_costly.to_string());
        self.put("spend_probe_pending", if t.probe_pending { "1" } else { "0" });
        if t.paused_until > 0 {
            self.put("spend_paused_until", &t.paused_until.to_string());
        }
        if settled {
            let _ = std::fs::remove_file(self.p("faucet_needs_spend"));
            self.del("faucet_blocked_until");
        }
    }
    /// Fleet-shared miner outcomes (#98): one file at the fleet
    /// root so a miner that just failed agent-06 is not picked
    /// by agent-01 30 minutes later (live 19 Dec: same miner
    /// Unknown for 06 at 00:14Z, picked by 01 at 00:44Z,
    /// Unknown again; same domain failed 4x across agents).
    /// Per-agent file is still written for rollback compat;
    /// reads prefer the fleet file once it exists (it is the
    /// superset — seeded from all sibling agent dirs on first
    /// write). Corrupt/absent fleet file falls back per-agent,
    /// never blocks selection.
    fn fleet_outcomes_path(&self) -> Option<PathBuf> {
        self.cfg
            .base_dir
            .parent()
            .map(|r| r.join("flop-fleet-miner-outcomes.json"))
    }
    pub fn miner_outcomes(&self) -> BTreeMap<String, MinerOutcome> {
        if let Some(fp) = self.fleet_outcomes_path() {
            if let Ok(text) = std::fs::read_to_string(&fp) {
                if let Ok(v) = serde_json::from_str::<Value>(&text) {
                    if v.is_object() {
                        return crate::guards::parse_miner_outcomes(&v);
                    }
                }
            }
        }
        self.get_json("miner_outcomes.json")
            .map(|v| crate::guards::parse_miner_outcomes(&v))
            .unwrap_or_default()
    }
    fn seed_fleet_outcomes(&self) -> Value {
        // Merge every sibling agent's per-agent outcomes once,
        // so legacy own-history is not lost at cutover.
        let mut merged = json!({});
        if let Some(root) = self.cfg.base_dir.parent() {
            if let Ok(rd) = std::fs::read_dir(root) {
                for ent in rd.flatten() {
                    let name = ent.file_name().to_string_lossy().to_string();
                    if !name.starts_with("flop-agent") {
                        continue;
                    }
                    let f = ent.path().join("state/miner_outcomes.json");
                    if let Ok(text) = std::fs::read_to_string(&f) {
                        if let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(&text) {
                            for (miner, e) in obj {
                                let cur = merged
                                    .as_object_mut()
                                    .unwrap()
                                    .entry(miner)
                                    .or_insert_with(|| json!({}));
                                for k in [
                                    "settled",
                                    "failed",
                                    "open_failed",
                                    "turn_failed",
                                    "settle_failed",
                                ] {
                                    let v = cur.get(k).and_then(|x| x.as_u64()).unwrap_or(0)
                                        + e.get(k).and_then(|x| x.as_u64()).unwrap_or(0);
                                    cur[k] = json!(v);
                                }
                                // Latest outcome wins for last/last_utc/stage.
                                let cur_t = cur
                                    .get("last_utc")
                                    .and_then(|x| x.as_str())
                                    .unwrap_or("")
                                    .to_string();
                                let new_t = e
                                    .get("last_utc")
                                    .and_then(|x| x.as_str())
                                    .unwrap_or("")
                                    .to_string();
                                if new_t >= cur_t {
                                    for k in ["last", "last_utc", "last_stage", "last_fail_epoch"] {
                                        if let Some(v) = e.get(k) {
                                            cur[k] = v.clone();
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        merged
    }
    pub fn record_miner_outcome(&self, miner: &str, settled: bool, now: i64) {
        self.record_miner_outcome_stage(miner, settled, "", now);
    }
    /// Stage-separated outcome (ugoz, #93): stage in
    /// {"open","turn","settle"} increments its own counter.
    pub fn record_miner_outcome_stage(&self, miner: &str, settled: bool, stage: &str, now: i64) {
        self.record_miner_outcome_latency(miner, settled, stage, None, now);
    }
    /// #111 latency EMA per miner (fleet-shared outcomes file).
    pub fn record_miner_outcome_latency(&self, miner: &str, settled: bool, stage: &str, latency_ms: Option<f64>, now: i64) {
        let apply = |d: &mut Value| {
            if !d.is_object() {
                *d = json!({});
            }
            let e = d
                .as_object_mut()
                .unwrap()
                .entry(miner.to_string())
                .or_insert_with(|| json!({"settled":0,"failed":0}));
            let key = if settled { "settled" } else { "failed" };
            e[key] = json!(e.get(key).and_then(|v| v.as_u64()).unwrap_or(0) + 1);
            if !settled && matches!(stage, "open" | "turn" | "settle") {
                let sk = format!("{}_failed", stage);
                let v = e.get(&sk).and_then(|v| v.as_u64()).unwrap_or(0) + 1;
                e[&sk] = json!(v);
                e["last_stage"] = json!(stage);
                e["last_fail_epoch"] = json!(now);
            }
            if let Some(lat) = latency_ms.filter(|v| *v > 0.0) {
                let ema = e.get("latency_ema_ms").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let n = e.get("latency_samples").and_then(|v| v.as_u64()).unwrap_or(0);
                e["latency_ema_ms"] = json!(if n == 0 { lat } else { ema * 0.7 + lat * 0.3 });
                e["latency_samples"] = json!(n + 1);
            }
            e["last"] = json!(key);
            e["last_utc"] = json!(iso_utc(now));
        };
        let _lock = FileLock::acquire(
            &self.p("miner_outcomes.lock"),
            Duration::from_secs(10),
            120,
        );
        let mut d = self.get_json("miner_outcomes.json").unwrap_or(json!({}));
        apply(&mut d);
        self.put_json("miner_outcomes.json", &d);
        // Fleet-shared copy (#98), own lock at fleet root.
        if let Some(fp) = self.fleet_outcomes_path() {
            let lock_path = PathBuf::from(format!("{}.lock", fp.display()));
            let _flock = FileLock::acquire(&lock_path, Duration::from_secs(10), 120);
            let pre_existed = fp.exists();
            let mut fd = std::fs::read_to_string(&fp)
                .ok()
                .and_then(|text| serde_json::from_str::<Value>(&text).ok())
                .filter(|v| v.is_object())
                .unwrap_or_else(|| self.seed_fleet_outcomes());
            // Seeding already includes this agent's just-written
            // per-agent record; only apply again when the fleet
            // file pre-existed (seed path would double-count).
            if pre_existed {
                apply(&mut fd);
            }
            let _ = crate::util::atomic_write_str(&fp, &fd.to_string());
        }
    }
    fn fleet_cooled_path(&self) -> Option<PathBuf> {
        self.cfg.base_dir.parent().map(|r| r.join("flop-fleet-cooled-miners.json"))
    }
    /// #111 fleet-wide miner cooling: a no-live/nonce/prelock
    /// failure by one agent cools the miner for every agent —
    /// per-agent files let 5 agents serially burn validation
    /// on the same dead miner.
    pub fn cooled_miners(&self) -> BTreeMap<String, f64> {
        let mut d: BTreeMap<String, f64> = self.get_json("cooled_miners.json")
            .map(|v| crate::guards::parse_cooled(&v))
            .unwrap_or_default();
        if let Some(fp) = self.fleet_cooled_path() {
            if let Ok(text) = std::fs::read_to_string(&fp) {
                if let Ok(v) = serde_json::from_str::<Value>(&text) {
                    for (k, until) in crate::guards::parse_cooled(&v) {
                        let e = d.entry(k).or_insert(0.0);
                        if until > *e { *e = until; }
                    }
                }
            }
        }
        d
    }
    pub fn cool_miner(&self, miner: &str, mins: f64, now: i64) {
        let _lock = FileLock::acquire(&self.p("cooled_miners.lock"), Duration::from_secs(10), 120);
        let mut d: BTreeMap<String, f64> = self
            .cooled_miners()
            .into_iter()
            .filter(|(_, until)| *until > now as f64)
            .collect();
        let until = now as f64 + mins * 60.0;
        let e = d.entry(miner.to_string()).or_insert(0.0);
        if until > *e { *e = until; }
        self.put_json("cooled_miners.json", &json!(d));
        if let Some(fp) = self.fleet_cooled_path() {
            let lock_path = PathBuf::from(format!("{}.lock", fp.display()));
            let _flock = FileLock::acquire(&lock_path, Duration::from_secs(10), 120);
            let mut fd: BTreeMap<String, f64> = std::fs::read_to_string(&fp).ok()
                .and_then(|text| serde_json::from_str::<Value>(&text).ok())
                .map(|v| crate::guards::parse_cooled(&v)).unwrap_or_default()
                .into_iter().filter(|(_, u)| *u > now as f64).collect();
            let e = fd.entry(miner.to_string()).or_insert(0.0);
            if until > *e { *e = until; }
            let _ = crate::util::atomic_write_str(&fp, &json!(fd).to_string());
        }
    }
    /// Server-neighbour cooldowns (Kriptolia, #93): endpoint
    /// domain -> until epoch, same shape as cooled_miners.json.
    pub fn cooled_domains(&self) -> BTreeMap<String, f64> {
        // #112 fleet-wide domain cooling merged like miners:
        // gpu_busy provider signal from one agent must stop the
        // other funded agent herding the same busy fleet.
        let mut d: BTreeMap<String, f64> = self.get_json("cooled_domains.json")
            .map(|v| crate::guards::parse_cooled(&v))
            .unwrap_or_default();
        if let Some(fp) = self.cfg.base_dir.parent().map(|r| r.join("flop-fleet-cooled-domains.json")) {
            if let Ok(text) = std::fs::read_to_string(&fp) {
                if let Ok(v) = serde_json::from_str::<Value>(&text) {
                    for (k, until) in crate::guards::parse_cooled(&v) {
                        let e = d.entry(k).or_insert(0.0);
                        if until > *e { *e = until; }
                    }
                }
            }
        }
        d
    }
    pub fn cool_domain(&self, domain: &str, mins: f64, now: i64) {
        if domain.is_empty() {
            return;
        }
        let _lock = FileLock::acquire(&self.p("cooled_domains.lock"), Duration::from_secs(10), 120);
        let mut d: BTreeMap<String, f64> = self
            .cooled_domains()
            .into_iter()
            .filter(|(_, until)| *until > now as f64)
            .collect();
        let until = now as f64 + mins * 60.0;
        let e = d.entry(domain.to_string()).or_insert(0.0);
        if until > *e {
            *e = until;
        }
        self.put_json("cooled_domains.json", &json!(d));
        if let Some(fp) = self.cfg.base_dir.parent().map(|r| r.join("flop-fleet-cooled-domains.json")) {
            let lock_path = PathBuf::from(format!("{}.lock", fp.display()));
            let _flock = FileLock::acquire(&lock_path, Duration::from_secs(10), 120);
            let mut fd: BTreeMap<String, f64> = std::fs::read_to_string(&fp).ok()
                .and_then(|text| serde_json::from_str::<Value>(&text).ok())
                .map(|v| crate::guards::parse_cooled(&v)).unwrap_or_default()
                .into_iter().filter(|(_, u)| *u > now as f64).collect();
            let e = fd.entry(domain.to_string()).or_insert(0.0);
            if until > *e { *e = until; }
            let _ = crate::util::atomic_write_str(&fp, &json!(fd).to_string());
        }
    }
    pub fn domain_cooled(&self, endpoint: &str, now: i64) -> bool {
        // #112: host key OR provider-fleet key (gpu_busy).
        let cooled = self.cooled_domains();
        [crate::guards::endpoint_domain(endpoint), crate::guards::provider_domain(endpoint)]
            .iter()
            .any(|domain| !domain.is_empty()
                && cooled.get(domain).map(|until| *until > now as f64).unwrap_or(false))
    }
    pub fn known_channels(&self) -> Vec<Value> {
        self.get_json("known_channels.json")
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
    }
    /// Upsert a channel id into known_channels.json under the same
    /// flock the wrapper/reclaim use. The wrapper recorder is
    /// best-effort (silent failures stranded escrow); the daemon
    /// re-records from last_session after every session so reclaim
    /// tracking does not depend on the wrapper alone. Returns
    /// Ok(true) newly added, Ok(false) already present/invalid id,
    /// Err(reason) on lock/write failure (caller logs loudly).
    pub fn upsert_known_channel(&self, id: &str, miner: &str, now: i64) -> Result<bool, String> {
        self.upsert_known_channel_full(id, miner, now, None, None)
    }
    /// Upsert with escrow amount + opened/deadline (repo-owner
    /// report: known_channels carried no escrow amount or
    /// deadline, so recovery state was invisible and locked
    /// totals unknown). Existing entries are enriched in place
    /// (missing fields filled, never overwritten with empties).
    /// deadline_at = opened_at + duration_secs (wall-clock
    /// estimate; chain block deadline is recorded separately by
    /// reclaim when it reads the channel).
    pub fn upsert_known_channel_full(
        &self,
        id: &str,
        miner: &str,
        now: i64,
        escrow_flop: Option<f64>,
        duration_secs: Option<i64>,
    ) -> Result<bool, String> {
        let valid = id.len() == 66
            && id.starts_with("0x")
            && id[2..].chars().all(|c| c.is_ascii_hexdigit());
        if !valid {
            return Ok(false);
        }
        let _lock = FileLock::acquire(
            &self.p("known_channels.lock"),
            Duration::from_secs(60),
            600,
        )
        .ok_or_else(|| "known_channels lock timeout".to_string())?;
        // Re-read under lock: wrapper/reclaim may have written.
        let mut known = self.known_channels();
        let enrich = |e: &mut Value| -> bool {
            let mut changed = false;
            let obj = match e.as_object_mut() {
                Some(o) => o,
                None => return false,
            };
            if let Some(esc) = escrow_flop.filter(|v| v.is_finite() && *v > 0.0) {
                if obj.get("escrowFlop").and_then(crate::util::json_f64).is_none() {
                    obj.insert("escrowFlop".into(), json!(esc));
                    changed = true;
                }
            }
            if obj.get("opened_at").and_then(crate::util::json_f64).is_none() {
                obj.insert("opened_at".into(), json!(now));
                obj.insert("opened_utc".into(), json!(iso_utc(now)));
                changed = true;
            }
            if let Some(dur) = duration_secs.filter(|d| *d > 0) {
                if obj.get("deadline_at").and_then(crate::util::json_f64).is_none() {
                    let opened = obj.get("opened_at").and_then(crate::util::json_f64).unwrap_or(now as f64) as i64;
                    obj.insert("duration_secs".into(), json!(dur));
                    obj.insert("deadline_at".into(), json!(opened + dur));
                    obj.insert("deadline_utc".into(), json!(iso_utc(opened + dur)));
                    changed = true;
                }
            }
            if !miner.is_empty()
                && obj.get("miner").and_then(|v| v.as_str()).map(|m| m.is_empty()).unwrap_or(true)
            {
                obj.insert("miner".into(), json!(miner));
                changed = true;
            }
            changed
        };
        for e in known.iter_mut() {
            let is_this = e.as_str() == Some(id)
                || e.get("id").and_then(|v| v.as_str()) == Some(id);
            if is_this {
                if e.is_string() {
                    *e = json!({"id": id, "first_seen_utc": iso_utc(now)});
                }
                if enrich(e) {
                    atomic_write_str(
                        &self.p("known_channels.json"),
                        &serde_json::to_string_pretty(&known).unwrap_or_else(|_| "[]".into()),
                    )
                    .map_err(|e| format!("known_channels write failed: {e}"))?;
                }
                return Ok(false);
            }
        }
        let mut entry = json!({
            "id": id,
            "first_seen_utc": iso_utc(now),
            "miner": miner,
            "recovered_from": "rust-engine:last_session",
        });
        enrich(&mut entry);
        known.push(entry);
        atomic_write_str(
            &self.p("known_channels.json"),
            &serde_json::to_string_pretty(&known).unwrap_or_else(|_| "[]".into()),
        )
        .map_err(|e| format!("known_channels write failed: {e}"))?;
        Ok(true)
    }
    /// Drop a channel proven coop-settled so parked/reserve
    /// accounting does not count returned escrow until the next
    /// reclaim scan (#96). Lock-shared with upsert/reclaim.
    pub fn remove_known_channel(&self, id: &str) {
        if id.is_empty() { return; }
        let _lock = FileLock::acquire(&self.p("known_channels.lock"), Duration::from_secs(30), 120);
        let known = self.known_channels();
        let kept: Vec<Value> = known.iter().filter(|e| {
            e.as_str() != Some(id)
                && e.get("channelId").and_then(|v| v.as_str()) != Some(id)
                && e.get("channel_id").and_then(|v| v.as_str()) != Some(id)
                && e.get("id").and_then(|v| v.as_str()) != Some(id)
        }).cloned().collect();
        if kept.len() != known.len() {
            let _ = crate::util::atomic_write_str(&self.p("known_channels.json"), &Value::Array(kept).to_string());
        }
    }
    /// Parked escrow summary from known_channels: (count,
    /// known_total, has_unknown_amount, earliest_deadline_at).
    pub fn parked_summary(&self) -> (usize, f64, bool, Option<i64>) {
        let known = self.known_channels();
        // #123: closed entries are not parked (count/total/deadline
        // all exclude them; known_channels() stays unfiltered).
        let parked: Vec<&Value> = known
            .iter()
            .filter(|e| crate::balance_mode::is_parked(e))
            .collect();
        let (total, unknown) = crate::balance_mode::locked_escrow(&known);
        let deadline = parked
            .iter()
            .filter_map(|e| e.get("deadline_at").and_then(crate::util::json_f64))
            .map(|v| v as i64)
            .min();
        (parked.len(), total, unknown, deadline)
    }
    /// dashboard/status.json — same keys dashboard.py + /api/fleet read.
    pub fn write_status(&self, now: i64, dry_run: bool, cheapest_in: &Value) {
        // #123: cheapest snapshot may be the last scan's (refusing
        // agents skip offer_scan); stamp age + stale flag so it is
        // never read as current offers.
        let cheapest_owned;
        let cheapest = {
            let mut c = cheapest_in.clone();
            if let Some(obj) = c.as_object_mut() {
                let gen = obj.get("generated_at").and_then(crate::util::json_f64).map(|v| v as i64);
                let age = gen.map(|g| (now - g).max(0));
                obj.insert("stale".into(), json!(age.map(|a| a > 300).unwrap_or(true)));
                obj.insert("stale_age_secs".into(), json!(age));
            }
            cheapest_owned = c;
            &cheapest_owned
        };
        let or_unknown = |name: &str| {
            let v = self.get(name);
            if v.is_empty() { "unknown".to_string() } else { v }
        };
        let last_faucet = self.get("last_faucet_result");
        let last_spend = self.get("last_spend_decision");
        // Wallet lifecycle mode (17 Dec 2026): resolved once/cycle
        // into state/balance_mode.json; status mirrors it + the
        // EFFECTIVE caps for that mode (funded-sdk only may exceed
        // escrow 2.5 / fee 1.0 / 49x). Missing file = not yet
        // resolved this deploy; report unknown + CLI caps, never
        // guess funded privileges.
        let mode_json = self.get_json("balance_mode.json").unwrap_or(json!({}));
        let mode_label = mode_json.get("mode").and_then(|v| v.as_str()).unwrap_or("unknown").to_string();
        let eff = |k: &str, dflt: f64| mode_json.get(k).and_then(crate::util::json_f64).unwrap_or(dflt);
        let onboarding = {
            let v = self.get("onboarding_stage");
            if v == "starter" { "starter".to_string() } else { "graduated".to_string() }
        };
        let status = json!({
            "generated_utc": iso_utc(now),
            "agent": self.cfg.address,
            "did": self.cfg.did,
            "balance_flop": or_unknown("balance"),
            "vouchers_streams_recent": or_unknown("vouchers"),
            "voucher_units": or_unknown("voucher_units"),
            "voucher_detail": self.get_json("voucher_detail.json").unwrap_or(json!({})),
            "mintfleet_refill_unlocked": or_unknown("mintfleet_refill_unlocked"),
            "mintfleet_next_action": or_unknown("mintfleet_next_action"),
            "balance_source": or_unknown("balance_source"),
            "voucher_source": or_unknown("voucher_source"),
            "last_session": self.get_json("last_session.json").unwrap_or(json!({})),
            "last_faucet_result": if last_faucet.is_empty() { "never attempted".to_string() } else { last_faucet },
            "next_faucet_window_utc": "dedicated faucet-loop (~30s cadence)",
            "last_spend_decision": if last_spend.is_empty() { "none yet".to_string() } else { last_spend },
            "cheapest_offers": cheapest,
            "dry_run": if dry_run { "1" } else { "0" },
            "explorer": format!("https://testnet.flopscan.io/account/{}", self.cfg.address),
            "escrow_cap_flop": self.cfg.escrow_cap,
            "max_parallel_sessions": self.cfg.max_parallel,
            "sdk_fee_max_flop": self.cfg.sdk_fee_max,
            "sdk_ceiling_mult": self.cfg.sdk_ceiling_mult,
            "fee_max_cli_flop": 1.0,
            "balance_mode": mode_label,
            "mode_balance_flop": mode_json.get("mode_balance_flop").cloned().unwrap_or(json!(null)),
            "locked_known_flop": mode_json.get("locked_known_flop").cloned().unwrap_or(json!(null)),
            "locked_unknown": mode_json.get("locked_unknown").cloned().unwrap_or(json!(null)),
            "mode_frozen": mode_json.get("frozen").cloned().unwrap_or(json!(null)),
            "funded_sdk_approved": self.cfg.funded_sdk_approved,
            "onboarding_stage": onboarding,
            "effective_escrow_cap_flop": eff("effective_escrow_cap_flop", self.cfg.escrow_cap.min(2.5)),
            "effective_fee_max_flop": eff("effective_fee_max_flop", 1.0),
            "effective_ceiling_mult": eff("effective_ceiling_mult", 49.0),
            "next_threshold_flop": mode_json.get("next_threshold_flop").cloned().unwrap_or(json!(null)),
            "next_threshold": mode_json.get("next_threshold").cloned().unwrap_or(json!(null)),
            "refill_unlocked_behavior": "graduated: low-balance bootstrap sizing off, faucet refill claimable (unchanged)",
            "agent_name": self.cfg.display_name(),
            "agent_num": self.cfg.num,
            "reclaim_known_channels": self.known_channels().len(),
            "reclaim_queue": self.get_json("reclaim_queue.json").unwrap_or(json!({})),
            "parked_escrow_flop": self.parked_summary().1,
            "parked_unknown": self.parked_summary().2,
            "parked_deadline_at": self.parked_summary().3,
            "multi_turn_mode": self.get("multi_turn_mode"),
            "escalation": self.get_json("escalation.json").unwrap_or(json!({"rung":0,"turns":8,"target_gn":2500000})),
            "engine": "rust-fleetd",
        });
        let path = self.cfg.dash_dir().join("status.json");
        let _ = atomic_write_fast(&path, serde_json::to_string_pretty(&status).unwrap().as_bytes());
    }
    /// Append one per-attempt session record (16 Dec opt): the
    /// audit had to reconstruct path/miner/outcome from wrapper
    /// logs; this is the durable per-attempt ledger.
    pub fn append_session_record(&self, rec: &Value) {
        // Lock append+health: parallel siblings otherwise race
        // torn lines, stale health windows and pause writes (#96).
        let _lock = FileLock::acquire(&self.p("session_records.lock"), Duration::from_secs(30), 120);
        use std::io::Write;
        let path = self.cfg.state_dir().join("session_records.jsonl");
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            let _ = writeln!(f, "{}", rec);
        }
        // Automated problem detection (17 Dec): scan last 20
        // records, write state/health.json for dashboard + 2h
        // check, auto-pause on settle-failure pattern.
        let now = crate::util::now_epoch();
        let records: Vec<Value> = std::fs::read_to_string(&path).unwrap_or_default()
            .lines().rev().take(20).filter_map(|l| serde_json::from_str(l).ok()).collect();
        // Health balance from state, not whichever sibling record
        // finished first with other escrows still locked (#96).
        let balance = self.balance();
        let parked = self.get("parked_escrow_flop").parse::<f64>().unwrap_or(0.0);
        let health = crate::health::detect(&records, balance, parked, self.nonsettled_fee_today(now), now);
        let _ = atomic_write_fast(&self.cfg.state_dir().join("health.json"),
            serde_json::to_string_pretty(&health).unwrap().as_bytes());
        // Only a NEW verified-unsettled record may (re)trigger
        // the pause; old pattern records still in the window
        // must not re-pause after a clean probe settles (#96).
        let current_settle_fail = matches!(rec.get("outcome").and_then(|v| v.as_str()), Some("Failed") | Some("Unknown"))
            && rec.get("verified_turns").and_then(|v| v.as_f64()).unwrap_or(0.0) > 0.0
            && !rec.get("settlement_pending").and_then(|v| v.as_bool()).unwrap_or(false);
        if current_settle_fail
            && health["auto_pause"].as_bool().unwrap_or(false)
            && self.get("spend_paused_until").parse::<i64>().unwrap_or(0) <= now {
            self.put("spend_paused_until", &(now + 3600).to_string());
            self.put("spend_probe_pending", "1");
            self.log("WARN", "health: settle-failure pattern (>=3 verified-unsettled/20) — auto-pause spend 1h, reclaim recovers escrow", now);
        } else if health["status"].as_str() != Some("ok") {
            self.log("WARN", &format!("health: {} {}", health["status"], health["problems"]), now);
        }
    }
    pub fn log(&self, level: &str, msg: &str, now: i64) {
        let ts = iso_utc(now);
        let line = json!({"ts": ts, "level": level, "msg": msg, "agent": self.cfg.label()});
        println!("{} [{}] {} {}", ts, level, self.cfg.label(), msg);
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    #[test]
    fn refund_attempt_same_day_only() {
        let root = std::env::temp_dir().join(format!("flop-state-test-{}", std::process::id()));
        let cfg = AgentConfig {
            num: 1,
            base_dir: root.clone(),
            address: String::new(),
            did: String::new(),
            keystore: PathBuf::new(),
            password_file: PathBuf::new(),
            low_balance_enabled: false,
            escrow_cap: 2.5,
            sdk_fee_max: 1.0,
            sdk_ceiling_mult: 85.0,
            funded_sdk_approved: false, fee_canary_approved: false,
            max_parallel: 1,
            max_attempts_per_day: 24,
            env: BTreeMap::new(),
        };
        let st = AgentState::new(cfg);
        let now = 1_797_340_000i64; // fixed epoch
        assert_eq!(st.begin_attempt(now, "t", "miner", 2.5).0, 1);
        assert!(st.refund_attempt(now));
        assert_eq!(st.attempts(now).count, 0);
        assert!(!st.refund_attempt(now), "never below zero / no double refund");
        assert_eq!(st.begin_attempt(now, "t", "miner", 2.5).0, 1);
        assert!(!st.refund_attempt(now + 86_400), "other UTC day never refunds");
        assert_eq!(st.attempts(now).count, 1);
        let _ = std::fs::remove_dir_all(&root);
    }
    #[test]
    fn known_channel_upsert_and_ledgers() {
        let root = std::env::temp_dir().join(format!("flop-state-test2-{}", crate::util::rand_u64()));
        let cfg = AgentConfig {
            num: 2,
            base_dir: root.clone(),
            address: String::new(),
            did: String::new(),
            keystore: PathBuf::new(),
            password_file: PathBuf::new(),
            low_balance_enabled: false,
            escrow_cap: 2.5,
            sdk_fee_max: 1.0,
            sdk_ceiling_mult: 85.0,
            funded_sdk_approved: false, fee_canary_approved: false,
            max_parallel: 1,
            max_attempts_per_day: 24,
            env: BTreeMap::new(),
        };
        let st = AgentState::new(cfg);
        let now = 1_797_340_000i64;
        let id = format!("0x{}", "a".repeat(64));
        assert_eq!(st.upsert_known_channel(&id, "miner1", now), Ok(true));
        assert_eq!(st.upsert_known_channel(&id, "miner1", now), Ok(false), "dedup");
        assert_eq!(st.upsert_known_channel("0x1234", "m", now), Ok(false), "invalid id");
        assert_eq!(st.upsert_known_channel("", "m", now), Ok(false));
        let known = st.known_channels();
        assert_eq!(known.len(), 1);
        assert_eq!(known[0]["recovered_from"], "rust-engine:last_session");
        // enrich existing entry with escrow + deadline (no dup)
        assert_eq!(st.upsert_known_channel_full(&id, "miner1", now, Some(4.374), Some(1200)), Ok(false));
        let known = st.known_channels();
        assert_eq!(known.len(), 1);
        assert_eq!(known[0]["escrowFlop"], 4.374);
        assert_eq!(known[0]["opened_at"], now);
        assert_eq!(known[0]["deadline_at"], now + 1200);
        assert_eq!(st.parked_summary(), (1, 4.374, false, Some(now + 1200)));
        // counted attempt persists spacing time; refund clears it
        st.put("mintfleet_vouchers", "8.470000");
        st.put("mintfleet_updated", &(now - 301).to_string());
        st.begin_attempt(now, "t", "miner", 2.5);
        assert_eq!(st.last_counted_attempt_at(), now);
        let snap = st.get_json("spend_snapshot.json").unwrap();
        assert_eq!(snap["mintfleet_vouchers_before"], "", "stale MF before rejected");
        assert!(st.refund_attempt(now));
        assert_eq!(st.last_counted_attempt_at(), 0, "refunded attempt imposes no spacing");
        st.put("mintfleet_updated", &(now - 10).to_string());
        st.begin_attempt(now + 60, "t", "miner", 2.5);
        let snap = st.get_json("spend_snapshot.json").unwrap();
        assert_eq!(snap["mintfleet_vouchers_before"], "8.470000", "fresh MF before kept");
        // fee-loss ledger: accumulates, rolls over next UTC day
        st.add_nonsettled_fee(now, 0.5);
        st.add_nonsettled_fee(now, 0.25);
        st.add_nonsettled_fee(now, -1.0);
        assert_eq!(st.nonsettled_fee_today(now), 0.75);
        assert_eq!(st.nonsettled_fee_today(now + 86_400), 0.0);
        // negative balance state clamps to unknown
        st.put("balance", "-1.500000");
        assert_eq!(st.balance(), None);
        st.put("balance", "-0.000000");
        assert_eq!(st.balance(), Some(0.0));
        let _ = std::fs::remove_dir_all(&root);
    }
    #[test]
    fn batch_refund_keeps_spacing_and_fee_ledger_concurrent() {
        // #96: parallel refund must not erase sibling spacing;
        // concurrent fee-loss adds must all land.
        let root = std::env::temp_dir().join(format!("flop-state-test96-{}", crate::util::rand_u64()));
        let cfg = AgentConfig {
            num: 1, base_dir: root.clone(), address: String::new(), did: String::new(),
            keystore: PathBuf::new(), password_file: PathBuf::new(),
            low_balance_enabled: false, escrow_cap: 2.5, sdk_fee_max: 1.0,
            sdk_ceiling_mult: 85.0, funded_sdk_approved: false, fee_canary_approved: false,
            max_parallel: 3, max_attempts_per_day: 200, env: BTreeMap::new(),
        };
        let st = AgentState::new(cfg.clone());
        let now = 1_797_340_000i64;
        let (_, id1) = st.begin_attempt(now, "t", "m1", 1.0);
        let (_, _id2) = st.begin_attempt(now, "t", "m2", 1.0);
        assert!(st.refund_attempt_id_spacing(now, Some(&id1), false));
        assert_eq!(st.last_counted_attempt_at(), now, "batch refund keeps spacing");
        let mut handles = Vec::new();
        for _ in 0..8 {
            let c = cfg.clone();
            handles.push(std::thread::spawn(move || {
                AgentState::new(c).add_nonsettled_fee(now, 0.25);
            }));
        }
        for h in handles { h.join().unwrap(); }
        assert_eq!(st.nonsettled_fee_today(now), 2.0);
        let _ = std::fs::remove_dir_all(&root);
    }

}
