//! Fleet engine: shared snapshots, per-agent cycle in master order
//! (identity -> mintfleet/balance/vouchers -> offer scan incl. catalog
//! pick -> spend plan catalog/live-pick-force/offer -> reclaim ->
//! status + dashboard.py), faucet driver (node/shadow/native per agent), hourly
//! scan+reclaim. Spend/claim/reclaim execution is gated: staging /
//! dry-run / no-spend never invoke the wrapper or bridges for real.
use crate::balance_mode::{self, BalanceMode, ModeResolution};
use crate::candidates::*;
use crate::config::{AgentConfig, FleetConfig};
use crate::escalation::{self, FlagMode, LadderOutcome};
use crate::faucet;
use crate::fee;
use crate::guards::*;
use crate::http::{CurlTransport, Semaphore, SharedCache, Transport};
use crate::reclaim_native::{self, ReclaimMode};
use crate::prompt_pool;
use crate::registry::Registry;
use crate::session::{self, SessionRequest};
use crate::state::AgentState;
use crate::util::{date_utc, esc6, file_age_secs, iso_utc, now_epoch, parse_iso};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub struct Engine {
    pub cfg: FleetConfig,
    pub transport: Arc<dyn Transport>,
    pub cache: Arc<SharedCache>,
    pub registry: Registry,
    /// Cap concurrent short Node bridges (faucet/reclaim/CLI reads):
    /// each is a ~300MB Node runtime; 10 agents bursting together
    /// throttles the 1.3 vCPU sandbox. Queueing only — nonce/attempt
    /// decisions happen after a permit is held. Session wrapper is
    /// excluded (long-running, registry already caps it at 5).
    bridge_permits: Semaphore,
    /// Last per-cycle reclaim bridge run per agent (throttle below).
    last_reclaim: Mutex<BTreeMap<u32, i64>>,
    /// Last full (Node-bridge-including) reclaim run per agent: shadow
    /// constructions run every cycle, the Node spawn stays 10-min
    /// throttled at unaffordable fees (Phase 3).
    last_reclaim_node: Mutex<BTreeMap<u32, i64>>,
    /// Agents whose shadow hash comparison mismatched: shadow disabled
    /// in-memory for the process lifetime (Node keeps sending; rollout
    /// must stop and investigate — see faucet_shot).
    shadow_disabled: Mutex<BTreeSet<u32>>,
    /// Agents whose native-reclaim shadow hit a spec-pin mismatch:
    /// shadow construction stops churning every cycle (16 Dec opt);
    /// the Node bridge still submits on its normal throttle.
    reclaim_shadow_disabled: Mutex<BTreeSet<u32>>,
    /// Last observed faucet /limits funded flag + since when, for
    /// flip stagger (funded pair first when treasury refills).
    faucet_funded_state: Mutex<Option<(bool, i64)>>,
    /// #111 live-offer validation cache (miner|hash|turns ->
    /// (epoch, terms)); HTTP validation replaces CLI node.
    live_offer_cache: Mutex<BTreeMap<String, (i64, Option<(f64, i64, i64)>)>>,
    /// #113 onchain capacity cache (miner -> (epoch, capacity));
    /// pre-validation prefetch so fits=false slot saturation is
    /// discovered before live-offer validation, not after.
    capacity_cache: Mutex<BTreeMap<String, (i64, Option<reclaim_native::MinerCapacity>)>>,
}

/// Spend-plan context computed once per cycle (master spend_plan locals).
#[derive(Debug, Clone)]
pub struct SpendCtx {
    pub balance: f64,
    pub fee: f64,
    pub reserve: f64,
    pub floor: f64,
    pub ratio_floor: f64,
    pub target: f64,
    pub low: bool,
    pub starter: bool, // onboarding_stage=starter: bootstrap-sized first session
    pub sdk_path: bool,
    pub escrow_cap: f64, // effective cap for this path (<=27 funded SDK, else <=2.5)
    pub regime_ratio: Option<f64>, // median voucherDelta/escrow, own settles
    pub measured_value: Option<f64>, // median voucher delta when regime B
    pub prompt_tokens: f64,
    pub attempts: u32,
    pub prompt_idx: usize,
    pub mult: Option<f64>,
    pub now: i64,
    pub parallel: usize,
    pub parallel_proven: bool, // funded-sdk approved + ladder parallel_unlocked (#97 fee-loss raise gate)
    pub turns: usize, // wanted turns: auto-ladder rung turns, explicit canaryN/onN, or legacy scaled
    pub auto_rung: Option<usize>, // Some(rung) when this cycle tests the auto ladder
    pub target_gn: f64, // rung Gn target (0 when not auto)
    pub duration_wanted: i64, // rung channel duration (0 = legacy duration rules)
    pub ema_latency_secs: f64, // persisted turn-latency EMA for turns_eff projection
    pub excluded_miners: BTreeSet<String>,
    pub excluded_domains: BTreeSet<String>, // parallel siblings: distinct endpoint domain too (#96)
    pub full_context: bool, // #99 auto rung0/1 dossier shape
    pub surge_tier: u8,     // #119 fee-dip tier 0..=3 (fresh sniper state)
    pub fee_canary: bool,   // #127 one-friend >49x canary (escrow cap still 2.5)
    pub probe: bool,        // #127 bounded below-floor / canary probe mode
    pub funded_sdk_approved: bool, // #146 signed high-min gate
}
impl SpendCtx {
    /// Master per-path escrow target: funded = spend_target; low-balance
    /// = ratio floor, preferring 0.6 only when ratio<0.6 and the
    /// snapshot-min escrow at 0.6 is covered (MISTAKES #58 variable
    /// escrow max(0.5, 2x fee) otherwise).
    pub fn escrow_target(&self, g: &crate::config::Guards, snapshot_min: f64) -> f64 {
        if !self.low {
            return self.target;
        }
        if self.ratio_floor < g.low_balance_prefer
            && spend_covered(
                g,
                Some(self.balance),
                chosen_escrow(g.low_balance_prefer, snapshot_min),
                self.fee,
                self.reserve,
                g.low_balance_floor,
            )
        {
            g.low_balance_prefer
        } else {
            self.ratio_floor
        }
    }
    pub fn escrow_for(&self, g: &crate::config::Guards, snapshot_min: f64, live_min: f64) -> f64 {
        chosen_escrow(self.escrow_target(g, snapshot_min), live_min)
    }
    /// Adaptive funded sizing (16 Dec): identified compute value
    /// from network paid-rate x token Gn, +2.5%, bounded by cap /
    /// affordability / live_min buffer. Low-balance unchanged.
    pub fn escrow_sizing(
        &self,
        g: &crate::config::Guards,
        snapshot_min: f64,
        live_min: f64,
        model_slug: &str,
        paid_per_gn: Option<f64>,
    ) -> EscrowSizing {
        if self.low {
            let escrow = self.escrow_for(g, snapshot_min, live_min);
            return EscrowSizing {
                escrow,
                excessive_live_min: false,
                identified_value: escrow,
                gn: 0.0,
                paid_per_gn: 0.0,
                reason: format!("{}[escrow={:.6} live_min={:.3}]", if self.starter { "starter-bootstrap" } else { "low-balance" }, escrow, live_min),
            };
        }
        // Multi-turn sizing: prompt_tokens already sums all turns
        // + (turns-1)x1536 output (adaptive adds one max_tokens);
        // regime-B measured delta scales with turns (capped 3x:
        // samples may already be multi-turn, never blind-huge).
        let measured = self.measured_value.map(|v| v * (self.turns.min(3) as f64));
        let mut sizing = adaptive_escrow(
            g, self.balance, self.fee, self.reserve, self.ratio_floor,
            live_min, model_slug, self.prompt_tokens, paid_per_gn,
            self.regime_ratio, measured,
        );
        // Escrow toward min (ugoz, #93): short multi-turn
        // (canary8) expected Gn ~2M => voucher ~0.04, tariff
        // payable << escrow; escrow above 1.0 is pure lockup/
        // reclaim risk. Cap at max(1.0, live_min, ratio_floor)
        // — never below live min, floor, or fee ratio. Refill
        // keys on miner-paid (>=0.425), not escrow size, and
        // payable is tariff-capped far below 1.0 at canary Gn.
        if self.auto_rung.is_none() && (2..17).contains(&self.turns) {
            let cap = 1.0f64.max(live_min); // #101 tariff-sized: ratio floor no longer forces escrow up
            if sizing.escrow > cap {
                sizing.reason = format!("{} escrow_capped_canary={:.6} (ugoz toward-min)", sizing.reason, cap);
                sizing.escrow = cap;
            }
        }
        sizing
    }
    pub fn affordable(&self, g: &crate::config::Guards, escrow: f64) -> bool {
        // #101: tariff exemption covers retained multi-turn too
        // (Joey shape escrow 0.5-1.0); floor 0.5 = refill unlock.
        let tariff = if self.full_context {
            Some(escalation::tariff_escrow_floor(self.target_gn, 0.0))
        } else if self.turns >= 2 {
            Some(0.5)
        } else {
            None
        };
        let floor = if self.full_context { self.floor.min(0.5) } else { self.floor };
        // #131 probe: actual escrow cap + hard-min with plan fee
        if self.probe && !crate::guards::probe_escrow_ok(self.balance, self.fee, escrow) {
            return false;
        }
        // #146 high-min: post-free >= max(2.0,reserve) is the
        // binding reserve; escrow cap 27 / fee gate unchanged.
        let reserve = if escrow > crate::guards::SIGNED_HIGH_MIN_THRESHOLD
            && crate::guards::signed_high_min_ok(self.funded_sdk_approved, self.sdk_path, self.probe, self.low, self.balance, self.fee, self.reserve, escrow - 0.01, escrow) {
            crate::guards::SIGNED_HIGH_MIN_POST_FREE_MIN.max(self.reserve)
        } else { self.reserve };
        !fee_too_high_shape(g, escrow, Some(self.fee), tariff)
            && spend_covered(g, Some(self.balance), escrow, self.fee, reserve, floor)
    }
}

/// Everything offer_scan produced for one cycle.
pub struct SpendInputs {
    pub candidates: Vec<Candidate>, // union of top-30 funded/low + top-30 long-sorted (#95)
    pub catalog: Vec<CatalogChoice>,
    pub live_pick: Option<(Value, i64)>, // (json, age_secs)
    pub mailbox: Vec<Value>,
    pub mailbox_age_secs: i64, // 0 = fresh fetch this cycle; >0 = stale file fallback age (#105)
    pub flopmesh: Vec<Value>,
}

/// #105: paid-share collapse block only on a FRESH mailbox snapshot.
/// A stale file fallback (mailbox API down) ages every
/// recentPaidSettlementAt past the 2h window, manufacturing 0%.
pub fn paid_share_blocks(sampled: usize, paid_recent: usize, mailbox_age_secs: i64) -> bool {
    sampled >= 50
        && mailbox_age_secs <= 900
        && (paid_recent as f64 / sampled as f64) < 0.10
}

impl Engine {
    pub fn new(cfg: FleetConfig, transport: Arc<dyn Transport>) -> Engine {
        let registry = Registry::new(
            cfg.registry_path(),
            cfg.guards.fleet_max_concurrent,
            cfg.guards.fleet_claim_ttl_secs,
        );
        Engine {
            cfg,
            transport,
            cache: Arc::new(SharedCache::new()),
            registry,
            bridge_permits: Semaphore::new(3),
            last_reclaim: Mutex::new(BTreeMap::new()),
            last_reclaim_node: Mutex::new(BTreeMap::new()),
            shadow_disabled: Mutex::new(BTreeSet::new()),
            reclaim_shadow_disabled: Mutex::new(BTreeSet::new()),
            faucet_funded_state: Mutex::new(None),
            live_offer_cache: Mutex::new(BTreeMap::new()),
            capacity_cache: Mutex::new(BTreeMap::new()),
        }
    }
    pub fn sweep_registry(&self, now: i64) -> usize { self.registry.sweep_stale(now) }
    fn get_json(&self, url: &str, timeout: u64) -> Option<Value> {
        self.transport.get(url, timeout).and_then(|r| {
            if r.status == 200 || r.status == 0 {
                r.json()
            } else {
                None
            }
        })
    }
    fn cached_json(&self, key: &str, ttl_secs: u64, url: &str, timeout: u64) -> Option<Value> {
        let transport = self.transport.clone();
        let url = url.to_string();
        self.cache.get_or_fetch(key, Duration::from_secs(ttl_secs), || {
            transport.get(&url, timeout).and_then(|r| {
                if r.status == 200 || r.status == 0 {
                    r.json()
                } else {
                    None
                }
            })
        })
    }
    /// One mailbox snapshot fleet-wide: 6 pages x 100 = 600 offers, TTL 30s.
    pub fn mailbox_snapshot(&self) -> Option<Vec<Value>> {
        let transport = self.transport.clone();
        let v = self.cache.get_or_fetch("mailbox", Duration::from_secs(30), || {
            let mut rows = Vec::new();
            for offset in [0, 100, 200, 300, 400, 500] { // #103 deeper snapshot: 3600s 14B offers are ~14% of mailbox
                let url = format!(
                    "https://mailbox.testnet.flop.network/api/session-offers?limit=100&offset={}",
                    offset
                );
                match transport.get(&url, 30).and_then(|r| r.json()) {
                    Some(d) => {
                        let page = rows_of(&d);
                        let n = page.len();
                        rows.extend(page);
                        if n < 100 {
                            break;
                        }
                    }
                    None => break,
                }
            }
            if rows.is_empty() {
                None
            } else {
                Some(json!(rows))
            }
        });
        v.and_then(|v| v.as_array().cloned())
    }
    pub fn mintfleet(&self, address: &str) -> Option<Value> {
        if address.is_empty() {
            return None;
        }
        self.cached_json(
            &format!("mintfleet:{}", address),
            30,
            &format!("https://flop.mintfleet.app/api/lookup?address={}", address),
            15,
        )
    }
    /// Post-action MintFleet read: never the pre-action cache.
    pub fn mintfleet_fresh(&self, address: &str) -> Option<Value> {
        self.cache.invalidate(&format!("mintfleet:{}", address));
        self.mintfleet(address)
    }
    /// Shared live-pick snapshot (14b -> 8b -> 4b until miner+endpoint+
    /// model present, master offer_scan order), TTL 30s single-flight.
    pub fn live_pick_snapshot(&self) -> Option<(Value, i64)> {
        let transport = self.transport.clone();
        let v = self.cache.get_or_fetch("live-pick", Duration::from_secs(30), || {
            for model in ["qwen/qwen3-14b", "qwen/qwen3-8b", "qwen/qwen3-4b"] {
                let url = format!(
                    "https://live.138-201-203-184.sslip.io/pick?model={}&flop=1",
                    model
                );
                if let Some(d) = transport.get(&url, 20).and_then(|r| r.json()) {
                    let ok = ["miner", "endpoint", "model"].iter().all(|k| {
                        d.get(k).and_then(|v| v.as_str()).map(|s| !s.is_empty()).unwrap_or(false)
                    });
                    if ok {
                        return Some(d);
                    }
                }
            }
            None
        })?;
        let age = self.cache.age_secs("live-pick").unwrap_or(999_999);
        Some((v, age))
    }
    fn fee_state_file(&self) -> Option<Value> {
        std::fs::read_to_string(self.cfg.fee_state_path())
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
    }
    /// Last-good per-agent snapshot fallback for fee sources (master
    /// reads state/live-pick.json + state/mintfleet-lookup.json by age).
    /// Last-good fee-source snapshot fallback: freshest
    /// state/<name> across ALL discovered agents (fee sources
    /// were keyed to agent-01 only — if that wallet's lookup
    /// timed out, every agent refused cycles despite fresh
    /// mirrors on other agents; repo-owner report §4.5/§4.16).
    fn fleet_state_json(&self, name: &str, now: i64) -> Option<(Value, i64)> {
        let mut best: Option<(Value, i64)> = None;
        for a in &self.cfg.agents {
            let path = a.state_dir().join(name);
            if let Ok(text) = std::fs::read_to_string(&path) {
                if let Ok(v) = serde_json::from_str::<Value>(&text) {
                    let age = file_age_secs(&path, now);
                    if best.as_ref().map(|(_, ba)| age < *ba).unwrap_or(true) {
                        best = Some((v, age));
                    }
                }
            }
        }
        best
    }
    /// MintFleet fee source: try discovered agents in order
    /// until one lookup carries a feeMultiplier (global field;
    /// per-address lookup timeouts must not stale the fleet).
    fn fleet_mintfleet_fee(&self, now: i64) -> Option<(Value, i64)> {
        for a in &self.cfg.agents {
            if a.address.is_empty() {
                continue;
            }
            if let Some(v) = self.mintfleet(&a.address) {
                if v.get("feeMultiplier").is_some() {
                    let age = self
                        .cache
                        .age_secs(&format!("mintfleet:{}", a.address))
                        .unwrap_or(999_999);
                    return Some((v, age));
                }
            }
        }
        self.fleet_state_json("mintfleet-lookup.json", now)
    }
    /// Planning fee snapshot (master live_fee_estimate ages, with the
    /// fresher fee-sniper state preferred when ok).
    pub fn fee_snapshot(&self, now: i64) -> Option<fee::FeeSnapshot> {
        self.fee_snapshot_for(now, self.cfg.guards.fee_max)
    }
    /// Planning fee under a path-specific fee cap: funded SDK agents
    /// pass 1.25 (16 Dec raise) so a 1.18 live quote / 1.2036
    /// planning fee at 100x is not filtered out before the SDK
    /// gates; CLI/friends/low-balance pass 1.0 unchanged.
    pub fn fee_snapshot_for(&self, now: i64, fee_max: f64) -> Option<fee::FeeSnapshot> {
        self.fee_snapshot_inner(now, false, fee_max).ok()
    }
    /// Diagnosed planning fee: refusal is AboveCap{fee,mult} (fresh
    /// quote over cap) vs Stale (no fresh source) for exact logs.
    pub fn fee_snapshot_diagnosed(
        &self,
        now: i64,
        fee_max: f64,
    ) -> Result<fee::FeeSnapshot, fee::FeeRefusal> {
        self.fee_snapshot_inner(now, false, fee_max)
    }
    pub fn fee_recheck_diagnosed(
        &self,
        now: i64,
        fee_max: f64,
    ) -> Result<fee::FeeSnapshot, fee::FeeRefusal> {
        self.fee_snapshot_inner(now, true, fee_max)
    }
    /// Pre-attempt recheck fee: ONLY master fresh_fee_recheck sources
    /// (sniper state <=60s, else tight live estimate 60/60). Using the
    /// planning fee here would let a low-balance spend open on a
    /// 180s-old quote after a dip ended.
    pub fn fee_recheck_snapshot(&self, now: i64) -> Option<fee::FeeSnapshot> {
        self.fee_recheck_for(now, self.cfg.guards.fee_max)
    }
    pub fn fee_recheck_for(&self, now: i64, fee_max: f64) -> Option<fee::FeeSnapshot> {
        self.fee_snapshot_inner(now, true, fee_max).ok()
    }
    fn fee_snapshot_inner(
        &self,
        now: i64,
        recheck_only: bool,
        fee_max: f64,
    ) -> Result<fee::FeeSnapshot, fee::FeeRefusal> {
        let live = self
            .live_pick_snapshot()
            .or_else(|| self.fleet_state_json("live-pick.json", now));
        let mf = self.fleet_mintfleet_fee(now);
        let fee_state = self.fee_state_file();
        let fresh = fee::fresh_fee_recheck_diagnosed(
            fee_state.as_ref(),
            live.as_ref().map(|(v, age)| (v, *age)),
            mf.as_ref().map(|(v, age)| (v, *age)),
            fee_max,
            now,
        );
        if recheck_only {
            return fresh;
        }
        match fresh {
            Ok(s) => Ok(s),
            Err(recheck_refusal) => fee::live_fee_estimate_diagnosed(
                live.as_ref().map(|(v, age)| (v, *age)),
                mf.as_ref().map(|(v, age)| (v, *age)),
                fee_max,
                180,
                300,
                now,
            )
            .map_err(|planning_refusal| {
                // Prefer an AboveCap diagnosis (exact fee/mult)
                // over Stale from either window.
                match (&recheck_refusal, &planning_refusal) {
                    (fee::FeeRefusal::AboveCap { .. }, _) => recheck_refusal,
                    _ => planning_refusal,
                }
            }),
        }
    }
    pub fn fee_multiplier(&self, now: i64) -> Option<f64> {
        let fee_state = self.fee_state_file();
        let mf = self.fleet_mintfleet_fee(now);
        fee::fresh_fee_multiplier(
            fee_state.as_ref(),
            mf.as_ref().map(|(v, age)| (v, *age)),
            now,
        )
    }
    pub fn cli_path(&self, st: &AgentState) -> String {
        st.cfg
            .env
            .get("CLI")
            .cloned()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                st.cfg
                    .base_dir
                    .join("cli/node_modules/.bin/flop")
                    .display()
                    .to_string()
            })
    }

    /// Identity verification (master verify_identities): keystore
    /// presence every cycle; CLI --version + keys inspect cached 6h on
    /// confirmed address match only (mismatch warns every cycle, never
    /// blocks the cycle — master continues read-only steps and spend
    /// guards still bind). Rust adds hard timeouts the shell lacked so
    /// a wedged CLI cannot stall the daemon (MISTAKES #52 cost).
    /// Identity warning backoff: log a given identity warning
    /// at most once per 6h per agent (872 repeat warnings in
    /// the audit window buried real signal). State file holds
    /// last-logged epoch per warning kind.
    fn identity_warn_due(&self, st: &AgentState, kind: &str, now: i64) -> bool {
        let key = format!("identity_warn_last_{}", kind);
        let last: i64 = st.get(&key).parse().unwrap_or(0);
        if now - last >= 21_600 {
            st.put(&key, &now.to_string());
            true
        } else {
            false
        }
    }
    pub fn verify_identity(&self, st: &AgentState, now: i64) {
        if !st.cfg.keystore.exists() {
            if !self.cfg.staging && self.identity_warn_due(st, "keystore_missing", now) {
                st.log(
                    "ERROR",
                    &format!(
                        "identity: keystore MISSING at {} — refusing to proceed with claims/spends",
                        st.cfg.keystore.display()
                    ),
                    now,
                );
            }
            return;
        }
        let ttl = st
            .cfg
            .env
            .get("IDENTITY_CACHE_TTL_SECS")
            .and_then(|v| v.trim().parse::<i64>().ok())
            .unwrap_or(self.cfg.guards.identity_cache_ttl_secs);
        let verified_at: i64 = st.get("identity_verified_at").parse().unwrap_or(0);
        if identity_cache_fresh(verified_at, now, ttl) {
            // cached verification: silent (was per-cycle log spam)
        } else if self.cfg.staging {
            st.log("INFO", "identity: staging — CLI keys inspect skipped", now);
        } else {
            let cli = self.cli_path(st);
            if std::path::Path::new(&cli).exists() {
                let _permit = self.bridge_permits.acquire();
                let ver = session::run_with_timeout(
                    &cli,
                    &["--version".into()],
                    &BTreeMap::new(),
                    None,
                    Duration::from_secs(60),
                );
                let ver_line = ver.stdout.lines().next().unwrap_or("unknown").trim();
                st.log(
                    "INFO",
                    &format!("identity: CLI version={} (want 0.13.0, SDK 0.18.0, runtime 1014058)", ver_line),
                    now,
                );
                let insp = session::run_with_timeout(
                    &cli,
                    &[
                        "keys".into(),
                        "inspect".into(),
                        st.cfg.keystore.display().to_string(),
                    ],
                    &BTreeMap::new(),
                    None,
                    Duration::from_secs(120),
                );
                let head: String = insp.stdout.lines().take(5).collect::<Vec<_>>().join("\n");
                if !st.cfg.address.is_empty() && head.contains(&st.cfg.address) {
                    st.log("INFO", "identity: keys inspect matches agent address", now);
                    st.put("identity_verified_at", &now.to_string());
                } else if self.identity_warn_due(st, "keys_inspect", now) {
                    let snippet: String = head.replace('\n', " ").chars().take(200).collect();
                    st.log(
                        "WARN",
                        &format!(
                            "identity: keys inspect did not confirm address (output: {}) — check manually, balance unknown != wrong",
                            snippet
                        ),
                        now,
                    );
                }
            } else if self.identity_warn_due(st, "cli_missing", now) {
                st.log("WARN", &format!("identity: CLI not found at {}", cli), now);
            }
        }
        // Spending wallet on-chain check (read-only, once until verified).
        if st.get("spending_wallet_verified") != "yes" && !self.cfg.staging && !st.cfg.address.is_empty() {
            let url = format!(
                "https://testnet.flopscan.io/api/accounts/{}/transactions",
                st.cfg.address
            );
            if let Some(r) = self.transport.get(&url, 30) {
                if r.body.contains("createWallet") {
                    st.put("spending_wallet_verified", "yes");
                    st.log(
                        "INFO",
                        "identity: spending wallet verified on-chain (createWallet in tx history)",
                        now,
                    );
                } else if self.identity_warn_due(st, "spending_wallet", now) {
                    st.log(
                        "WARN",
                        "identity: spending wallet NOT confirmed via flopscan tx list (explorer may be flaky) — NOT recreating (warning repeats at most every 6h)",
                        now,
                    );
                }
            }
        }
    }

    /// MintFleet check + balance + vouchers in master order: MintFleet
    /// is the second source, flopscan authoritative, CLI confirms
    /// unknown/zero balance, unknown is never zero and a failed read
    /// keeps last-good state.
    pub fn refresh_balance(&self, st: &AgentState, now: i64) {
        // mintfleet_check
        if let Some(mf) = self.mintfleet(&st.cfg.address) {
            st.put_json("mintfleet-lookup.json", &mf);
            if let Some(free) = mf.get("freeFlop").and_then(crate::util::json_f64)
                .and_then(crate::util::nonnegative_amount)
            {
                st.put("mintfleet_balance", &esc6(free));
                st.put("mintfleet_balance_updated", &now.to_string());
            }
            if let Some(v) = mf.get("agentVoucher").and_then(crate::util::json_f64)
                .and_then(crate::util::nonnegative_amount)
            {
                st.put("mintfleet_vouchers", &esc6(v));
                st.put("mintfleet_vouchers_updated", &now.to_string());
            }
            if let Some(r) = mf.get("refillUnlocked") {
                st.put(
                    "mintfleet_refill_unlocked",
                    if r.as_bool() == Some(true) { "true" } else { "false" },
                );
                st.put("mintfleet_refill_updated", &now.to_string());
            }
            if let Some(n) = mf.get("nextAction").and_then(|v| v.as_str()) {
                st.put("mintfleet_next_action", n);
            }
            st.put("mintfleet_updated", &now.to_string());
        }
        // balance_check
        let mut bal: Option<f64> = None;
        let mut source = "flopscan";
        if !st.cfg.address.is_empty() {
            let fs = self.cached_json(
                &format!("flopscan-acct:{}", st.cfg.address),
                20,
                &format!("https://testnet.flopscan.io/api/accounts/{}", st.cfg.address),
                30,
            );
            bal = fs.as_ref().and_then(parse_flopscan_balance);
        }
        if bal.is_none() {
            if let Some(cli_bal) = self.cli_balance(st) {
                bal = Some(cli_bal);
                source = "cli";
            }
        } else if bal == Some(0.0) {
            // Zero is only trusted if the CLI agrees (Era-T flap guard).
            match self.cli_balance(st) {
                Some(0.0) => {}
                Some(x) => {
                    bal = Some(x);
                    source = "cli";
                }
                None => bal = None,
            }
        }
        // MintFleet fallback is age-gated <=300s: an older mirror
        // is unknown, not a balance (fetch failing for minutes
        // must not keep spending against a stale read).
        let mf_updated: i64 = st.get("mintfleet_updated").parse().unwrap_or(0);
        // Per-field mirror age (a lookup missing/negative in one
        // field must not refresh that field's stale mirror).
        let mf_bal_updated: i64 = st.get("mintfleet_balance_updated").parse()
            .unwrap_or(mf_updated);
        let mf_vouch_updated: i64 = st.get("mintfleet_vouchers_updated").parse()
            .unwrap_or(mf_updated);
        let mf_bal: Option<f64> = mintfleet_fallback(
            st.get("mintfleet_balance").parse().ok(), mf_bal_updated, now);
        match (bal, mf_bal) {
            (Some(b), Some(m)) if (b - m).abs() > 0.001 => {
                st.log(
                    "WARN",
                    &format!("balance: flopscan ({}) vs mintfleet ({}) mismatch — trusting {}", esc6(b), esc6(m), source),
                    now,
                );
            }
            (None, Some(m)) => {
                bal = Some(m);
                source = "mintfleet";
                st.log(
                    "INFO",
                    &format!("balance: flopscan + CLI failed — using mintfleet fallback {} FLOP", esc6(m)),
                    now,
                );
            }
            _ => {}
        }
        match bal {
            Some(b) => st.put("balance", &esc6(b)),
            None => st.put("balance", "unknown"),
        }
        st.put("balance_source", source);
        // voucher_check
        let mut units: Option<f64> = None;
        if !st.cfg.address.is_empty() {
            if let Some(raw) = self.cached_json(
                &format!("flopscan-vouch:{}", st.cfg.address),
                20,
                &format!("https://testnet.flopscan.io/api/accounts/{}/vouchers", st.cfg.address),
                30,
            ) {
                if let Some((ns, nr, u)) = parse_vouchers(&raw)
                    .and_then(|(ns, nr, u)| crate::util::nonnegative_amount(u).map(|u| (ns, nr, u)))
                {
                    st.put("vouchers", &format!("{} {} {}", ns, nr, u));
                    units = Some(u);
                    st.put_json("voucher_detail.json", &voucher_detail(&raw));
                }
            }
        }
        let mf_v: Option<f64> = mintfleet_fallback(
            st.get("mintfleet_vouchers").parse().ok(), mf_vouch_updated, now);
        match (units, mf_v) {
            (Some(u), Some(m)) => {
                if (u - m).abs() > 0.01 {
                    st.log(
                        "WARN",
                        &format!("vouchers: flopscan ({}) vs mintfleet ({}) mismatch — trusting flopscan", u, m),
                        now,
                    );
                }
                st.put("voucher_units", &esc6(u));
                st.put("voucher_source", "flopscan");
            }
            (Some(u), None) => {
                st.put("voucher_units", &esc6(u));
                st.put("voucher_source", "flopscan");
            }
            (None, Some(m)) => {
                st.put("voucher_units", &esc6(m));
                st.put("voucher_source", "mintfleet");
            }
            (None, None) => {
                st.put("voucher_units", "unknown");
                st.put("voucher_source", "unknown");
            }
        }
    }
    fn cli_balance(&self, st: &AgentState) -> Option<f64> {
        if self.cfg.staging || st.cfg.address.is_empty() {
            return None;
        }
        let cli = self.cli_path(st);
        if !std::path::Path::new(&cli).exists() {
            return None;
        }
        let _permit = self.bridge_permits.acquire();
        let res = session::run_with_timeout(
            &cli,
            &[
                "--network".into(),
                "testnet".into(),
                "--rpc".into(),
                crate::rpc_pool::current(&self.cfg.rpc_url),
                "balance".into(),
                st.cfg.address.clone(),
            ],
            &BTreeMap::new(),
            None,
            Duration::from_secs(120),
        );
        parse_cli_balance(&res.stdout)
    }

    /// Offer scan (master offer_scan + catalog_pick): shared snapshots,
    /// last-good state files on fetch failure (catalog choices are the
    /// exception — cleared on fetch failure, master behaviour), merge,
    /// sort, top-30 truncation, cheapest.json in master shape.
    pub fn offer_scan(&self, st: &AgentState, low_scan: bool, now: i64) -> (SpendInputs, Value) {
        // Per-agent effective cap: funded SDK agents scan to 5.0,
        // everyone else (incl. low-balance) to <=2.5.
        // SDK scan cap only in resolved funded-sdk mode (approved +
        // session flag + mode-balance>=3); balance alone never does.
        let sdk_scan = self.current_mode(st).map(|m| m.is_sdk()).unwrap_or(false)
            && !low_scan;
        let cap = effective_escrow_cap(st.cfg.escrow_cap, sdk_scan);
        // flopmesh offers / miners
        let fm = self.cached_json("flopmesh-offers", 30, "https://flopmesh.com/api/session-offers", 30);
        let flopmesh: Vec<Value> = match &fm {
            Some(v) => {
                st.put_json("flopmesh-offers.json", v);
                rows_of(v)
            }
            None => st
                .get_json("flopmesh-offers.json")
                .map(|v| rows_of(&v))
                .unwrap_or_default(),
        };
        let fm_miners = self.cached_json("flopmesh-miners", 30, "https://flopmesh.com/api/miners", 30);
        if let Some(v) = &fm_miners {
            if v.get("data").map(|d| d.is_array()).unwrap_or(false) {
                st.put_json("flopmesh-miners.json", v);
            }
        }
        let fm_miners = fm_miners.or_else(|| st.get_json("flopmesh-miners.json"));
        // catalog miners (30-min cache, master)
        let cat_miners = self.cached_json(
            "catalog-miners",
            300, // #109 supply freshness
            "https://flop-catalog.firstset.xyz/v1/miners",
            30,
        );
        if let Some(v) = &cat_miners {
            if v.get("miners").map(|d| d.is_array()).unwrap_or(false) {
                st.put_json("catalog-miners.json", v);
            }
        }
        let cat_miners = cat_miners.or_else(|| st.get_json("catalog-miners.json"));
        // mailbox 300
        let (mailbox, mailbox_age_secs): (Vec<Value>, i64) = match self.mailbox_snapshot() {
            Some(rows) => {
                st.put_json("mailbox-offers.json", &json!({"data": rows}));
                (rows, 0)
            }
            None => (
                st.get_json("mailbox-offers.json")
                    .map(|v| rows_of(&v))
                    .unwrap_or_default(),
                file_age_secs(&st.cfg.state_dir().join("mailbox-offers.json"), now),
            ),
        };
        // live-pick (force candidate + fee source); last-good file kept
        let mut live_pick = match self.live_pick_snapshot() {
            Some((v, age)) => {
                st.put_json("live-pick.json", &v);
                Some((v, age))
            }
            None => st
                .get_json("live-pick.json")
                .map(|v| {
                    let age = file_age_secs(&st.cfg.state_dir().join("live-pick.json"), now);
                    (v, age)
                }),
        };
        // catalog 14B pick; fetch failure clears choices this cycle
        let cap_planck = format!("{}", (cap * 1e18) as u128);
        let catalog_key = format!("catalog-pick:{}", cap);
        let cat_pick = self.cached_json(
            &catalog_key,
            30,
            &format!(
                "https://flop-catalog.firstset.xyz/v1/pick?model=Qwen/Qwen3-14B&max_escrow={}&n=10",
                cap_planck
            ),
            20,
        );
        let mut catalog = match &cat_pick {
            Some(v) => {
                st.put_json("catalog-pick.json", v);
                let choices: Vec<_> = catalog_choices(v, cap)
                    .into_iter()
                    .filter(|c| !self.cfg.is_fleet_address(&c.account))
                    .collect();
                if choices.is_empty() {
                    st.del("catalog-choice.json");
                    st.del("catalog-choices.json");
                    st.log(
                        "INFO",
                        "catalog: no 14B choice qualified this cycle (ready>=0.55, escrow<=cap, duration>=600) — falling through",
                        now,
                    );
                } else {
                    st.put_json("catalog-choices.json", &json!(choices.iter().map(|c| json!({
                        "account": c.account, "origin": c.origin, "model": c.model,
                        "modelHash": c.model_hash, "minEscrow": c.min_escrow,
                        "ready24h": c.ready24h, "latencyMs": c.latency_ms,
                        "maxDuration": c.max_duration,
                    })).collect::<Vec<_>>()));
                    let c = &choices[0];
                    st.put_json("catalog-choice.json", &json!({
                        "account": c.account, "origin": c.origin, "model": c.model,
                        "modelHash": c.model_hash, "minEscrow": c.min_escrow,
                        "ready24h": c.ready24h, "latencyMs": c.latency_ms,
                        "maxDuration": c.max_duration,
                    }));
                    st.log(
                        "INFO",
                        &format!(
                            "catalog: 14B choices usable — choices={} first={} escrow={:.3} ready24h={:.3} (live mailbox terms still binding)",
                            choices.len(),
                            crate::util::truncate_chars(&c.account, 12),
                            c.min_escrow,
                            c.ready24h
                        ),
                        now,
                    );
                }
                choices
            }
            None => {
                st.del("catalog-choice.json");
                st.del("catalog-choices.json");
                st.log("WARN", "catalog: pick request failed — catalog choices cleared this cycle", now);
                Vec::new()
            }
        };
        // #126 kiyocrypt flop-index: 6h network-wide miner
        // score (success x Gn x speed), top-20 14B, recomputed
        // 10min. Soft ranking input only. Cache 600s fleet-wide
        // (their cadence; no point reading >1/min), generatedAt
        // older than 30min or fetch failure = fail-open neutral.
        // No state-file fallback: stale ranking must not persist.
        let kiyo: std::collections::BTreeMap<String, f64> = self
            .cached_json("kiyo-best-14b", 600, "https://flop.kiyo-tech.com/v1/route/best/qwen/qwen3-14b", 15)
            .filter(|v| {
                v.get("generatedAt").and_then(|g| g.as_str()).and_then(parse_iso)
                    .map(|ts| now - ts <= 1800 && ts - now <= 600).unwrap_or(false)
            })
            .map(|v| {
                v.get("candidates").and_then(|c| c.as_array()).map(|rows| {
                    rows.iter().filter_map(|r| {
                        let acct = r.get("account")?.as_str()?.to_string();
                        let vs = r.get("vs_model").and_then(crate::util::json_f64)
                            .filter(|x| x.is_finite() && *x > 0.0)?;
                        // sanity: only rows with real 6h volume
                        let n = r.get("n_open").and_then(crate::util::json_f64).unwrap_or(0.0);
                        if n >= 5.0 { Some((acct, vs)) } else { None }
                    }).collect()
                }).unwrap_or_default()
            })
            .unwrap_or_default();
        // merge + sort + truncate
        let mut all: Vec<_> = crate::candidates::merge_candidates_ex(
            &mailbox,
            &flopmesh,
            fm_miners.as_ref(),
            cat_miners.as_ref(),
            cap,
            low_scan,
            mailbox_age_secs > 900,
        )
        .into_iter()
        .filter(|c| !self.cfg.is_fleet_address(&c.miner))
        .collect();
        if !kiyo.is_empty() {
            // #131 annotate catalog + live-pick paths too (was merged-only)
            for ch in catalog.iter_mut() {
                ch.kiyo_vs_model = kiyo.get(&ch.account).copied();
            }
            catalog.sort_by(|a, b| crate::candidates::kiyo_factor_vs(b.kiyo_vs_model)
                .partial_cmp(&crate::candidates::kiyo_factor_vs(a.kiyo_vs_model))
                .unwrap_or(std::cmp::Ordering::Equal));
            if let Some((v, _)) = live_pick.as_mut() {
                if let Some(miner) = v.get("miner").and_then(|x| x.as_str()).map(|x| x.to_string()) {
                    if let Some(vs) = kiyo.get(&miner) {
                        if let Some(obj) = v.as_object_mut() {
                            obj.insert("kiyo_vs_model".into(), json!(vs));
                        }
                    }
                }
            }
            let mut hit = 0usize;
            for c in all.iter_mut() {
                if let Some(vs) = kiyo.get(&c.miner) {
                    c.kiyo_vs_model = Some(*vs);
                    hit += 1;
                }
            }
            st.log("INFO", &format!("kiyo flop-index: {} top miners, {} candidates annotated (soft rank only)", kiyo.len(), hit), now);
        }
        let n_routable = all.len();
        let mut funded_sorted = all.clone();
        sort_funded(&mut funded_sorted, now);
        // #127 cheapest_overall must actually be cheapest: funded
        // sort buried 0.5-escrow proven miners behind 6.4-escrow
        // high-settle-rate newcomers, making the fleet look
        // unaffordable when cheap supply existed.
        let mut cheap_sorted_all = all.clone();
        cheap_sorted_all.sort_by(|a, b| a.min_escrow.partial_cmp(&b.min_escrow).unwrap_or(std::cmp::Ordering::Equal));
        let cheapest_overall: Vec<Value> = cheap_sorted_all.iter().take(5).map(candidate_json).collect();
        let mut sorted = all.clone();
        if low_scan {
            sort_low(&mut sorted, now);
        } else {
            sort_funded(&mut sorted, now);
        }
        let top: Vec<Candidate> = sorted.into_iter().take(30).collect();
        // Long/auto candidates must survive truncation (#95): the
        // old top-30 was funded/low-sorted only, so long-shaped
        // miners (3600s, cap>=4000, 14B/32B) could be truncated
        // away before sort_long_offer ever saw them. Union both
        // top-30s, dedup by miner+model hash.
        let mut long_sorted = all.clone();
        crate::candidates::sort_long_offer_fc(&mut long_sorted, now, true);
        let mut candidates = top.clone();
        for c in long_sorted.into_iter().take(60) {
            if !candidates.iter().any(|x| x.miner == c.miner && x.model_hash == c.model_hash) {
                candidates.push(c);
            }
        }
        // #107 mailbox outage: flopmesh signed offers are the only
        // fresh supply, but mailbox_present-first long sort truncates
        // them out of the union behind 600 stale mailbox rows.
        // Always union flopmesh-source candidates too.
        let mut fm_sorted: Vec<_> = all.iter().filter(|c| c.source == "flopmesh").cloned().collect();
        crate::candidates::sort_long_offer_fc(&mut fm_sorted, now, true);
        for c in fm_sorted.into_iter().take(60) {
            if !candidates.iter().any(|x| x.miner == c.miner && x.model_hash == c.model_hash) {
                candidates.push(c);
            }
        }
        // #109 catalog-source candidates union (ready 14B pool)
        let mut cat_sorted: Vec<_> = all.iter().filter(|c| c.source == "catalog").cloned().collect();
        crate::candidates::sort_long_offer_fc(&mut cat_sorted, now, true);
        for c in cat_sorted.into_iter().take(80) {
            if !candidates.iter().any(|x| x.miner == c.miner && x.model_hash == c.model_hash) {
                candidates.push(c);
            }
        }
        // #116 bare supply union: hard-gated 14B miners (incl.
        // offers=0 / minEscrow>cap rows the offer sorts bury)
        // must survive truncation for the bare path.
        let mut bare_sorted: Vec<_> = all.iter()
            .filter(|c| crate::candidates::bare_gate_ok(c)).cloned().collect();
        bare_sorted.sort_by(|a, b| b.reliability_score().unwrap_or(0.0)
            .partial_cmp(&a.reliability_score().unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal));
        for c in bare_sorted.into_iter().take(80) {
            if !candidates.iter().any(|x| x.miner == c.miner && x.model_hash == c.model_hash) {
                candidates.push(c);
            }
        }
        // #127 cheap-supply union: proven 14B min<=1.6 miners must
        // survive truncation (silent pre-filter stall).
        let mut cheap_sorted: Vec<_> = all.iter()
            .filter(|c| c.is_14b() && c.min_escrow <= 1.6 && c.settled_count >= 500.0).cloned().collect();
        crate::candidates::sort_long_offer_fc(&mut cheap_sorted, now, true);
        let n_cheap_proven = cheap_sorted.len();
        for c in cheap_sorted.into_iter().take(80) {
            if !candidates.iter().any(|x| x.miner == c.miner && x.model_hash == c.model_hash) {
                candidates.push(c);
            }
        }
        // #146 high-min union: cheapest proven repriced 14B
        // (min>1.6, settled>=500) must survive truncation.
        let mut hm_sorted: Vec<_> = all.iter()
            .filter(|c| c.is_14b() && c.min_escrow > 1.6 && c.settled_count >= 500.0 && c.offer_count > 0.0).cloned().collect();
        hm_sorted.sort_by(|a, b| a.min_escrow.partial_cmp(&b.min_escrow).unwrap_or(std::cmp::Ordering::Equal));
        let n_highmin = hm_sorted.len();
        let hm_cheapest = hm_sorted.first().map(|c| c.min_escrow).unwrap_or(0.0);
        for c in hm_sorted.into_iter().take(40) {
            if !candidates.iter().any(|x| x.miner == c.miner && x.model_hash == c.model_hash) {
                candidates.push(c);
            }
        }
        st.log("INFO", &format!(
            "offers funnel146: highmin_proven_14b={} cheapest_min={:.2}", n_highmin, hm_cheapest), now);
        st.log("INFO", &format!(
            "offers funnel127: merged={} candidates_union={} cheap_proven_14b_min<=1.6={} bare_gate={}",
            n_routable, candidates.len(), n_cheap_proven,
            all.iter().filter(|c| crate::candidates::bare_gate_ok(c)).count()), now);
        let mut force: Vec<Candidate> = all
            .iter()
            .filter(|c| c.min_escrow <= 0.8)
            .cloned()
            .collect();
        force.sort_by(|a, b| {
            b.is_14b()
                .cmp(&a.is_14b())
                .then(a.min_escrow.partial_cmp(&b.min_escrow).unwrap_or(std::cmp::Ordering::Equal))
                .then(b.max_duration.cmp(&a.max_duration))
        });
        let cheapest = json!({
            "cheapest_le_cap": top.iter().map(candidate_json).collect::<Vec<_>>(),
            "cheapest_overall": cheapest_overall,
            "force_candidates": force.iter().take(30).map(candidate_json).collect::<Vec<_>>(),
            "n_offers": flopmesh.len() + mailbox.len(),
            "n_flopmesh": flopmesh.len(),
            "n_mailbox": mailbox.len(),
            "n_routable": n_routable,
            "generated_at": now,
        });
        st.put_json("cheapest.json", &cheapest);
        st.log(
            "INFO",
            &format!(
                "offers: {} merged candidates; top={} | live-pick fee={}",
                n_routable,
                top.iter()
                    .take(5)
                    .map(|c| format!(
                        "{}:{:.2}/{}s",
                        c.model_slug.rsplit('/').next().unwrap_or(&c.model_slug),
                        c.min_escrow,
                        c.max_duration
                    ))
                    .collect::<Vec<_>>()
                    .join(","),
                live_pick
                    .as_ref()
                    .and_then(|(v, _)| v.get("network_open_fee_flop_now"))
                    .and_then(crate::util::json_f64)
                    .map(|f| format!("{:.6}", f))
                    .unwrap_or_else(|| "?".into())
            ),
            now,
        );
        (
            SpendInputs {
                candidates,
                catalog,
                live_pick,
                mailbox,
                mailbox_age_secs,
                flopmesh,
            },
            cheapest,
        )
    }

    /// One agent cycle, master order. Returns a decision summary line.
    /// Live-mode spend impossibility precheck: a strict subset of
    /// spend_plan's own gates (paused / attempts exhausted / balance
    /// unread / no fresh fee / CLI ceiling / fee+floor unaffordable).
    /// When it fires, spend_plan would refuse identically, so the
    /// offer scan (shared fetches + 10x merge/sort/snapshot writes)
    /// is skipped this cycle. Staging/dry-run always scan (simulate
    /// must exercise the full path). Fee-dip wake cycles have a low
    /// fresh fee by construction, so they never skip.
    /// Per-agent session-open mode: state/session_open_mode flag wins
    /// over env FLOP_SESSION_MODE, default cli. Read every cycle so
    /// rollout/rollback are flag flips (faucet_native_mode pattern).
    pub fn session_sdk_mode(&self, agent: &AgentConfig) -> bool {
        let flag = std::fs::read_to_string(agent.state_dir().join("session_open_mode")).ok();
        session::resolve_session_sdk(
            flag.as_deref(),
            agent.env.get("FLOP_SESSION_MODE").map(|s| s.as_str()),
        )
    }
    /// Resolve + persist the wallet lifecycle BalanceMode ONCE per
    /// cycle (17 Dec 2026): state/balance_mode.json is the single
    /// source every later decision this cycle reads. Mode balance =
    /// free + known locked escrow; unknown locked amounts freeze
    /// downgrades (funded-sdk hard-off below 3.0 always fires).
    /// refillUnlocked age-gated at 300s: a stale mirror (lookup
    /// failing) is unknown, never a permanent true/false that
    /// disables bootstrap sizing or suppresses wakes.
    pub fn refill_unlocked_fresh(&self, st: &AgentState, now: i64) -> bool {
        if st.get("mintfleet_refill_unlocked") != "true" {
            return false;
        }
        let updated: i64 = st
            .get("mintfleet_refill_updated")
            .parse()
            .unwrap_or_else(|_| st.get("mintfleet_updated").parse().unwrap_or(0));
        updated > 0 && now - updated <= 300
    }
    pub fn resolve_balance_mode(&self, st: &AgentState, now: i64) -> ModeResolution {
        let prev = st.get_json("balance_mode.json")
            .and_then(|v| v.get("mode").and_then(|m| m.as_str()).and_then(BalanceMode::parse));
        let (locked_known, locked_unknown) = balance_mode::locked_escrow(&st.known_channels());
        let refill = self.refill_unlocked_fresh(st, now);
        let r = balance_mode::resolve(
            prev,
            st.balance(),
            locked_known,
            locked_unknown,
            st.cfg.funded_sdk_approved,
            self.session_sdk_mode(&st.cfg),
        );
        let stage = self.onboarding_stage(st);
        st.put_json("balance_mode.json", &balance_mode::resolution_json(
            &r, st.cfg.funded_sdk_approved, self.session_sdk_mode(&st.cfg),
            refill, &stage, st.cfg.escrow_cap, st.cfg.sdk_fee_max,
            st.cfg.sdk_ceiling_mult, now,
        ));
        st.put("balance_mode", r.mode.label());
        if prev != Some(r.mode) || r.frozen {
            st.log("INFO", &format!(
                "balance-mode: {} -> {} ({}) refill_unlocked={} onboarding={}",
                prev.map(|p| p.label()).unwrap_or("none"), r.mode.label(), r.reason,
                refill, stage
            ), now);
        }
        r
    }
    pub fn current_mode(&self, st: &AgentState) -> Option<BalanceMode> {
        st.get_json("balance_mode.json")
            .and_then(|v| v.get("mode").and_then(|m| m.as_str()).and_then(BalanceMode::parse))
    }
    /// Onboarding stage: fresh generated wallets start "starter"
    /// (setup.sh writes state/onboarding_stage); existing/imported
    /// wallets have no file and are "graduated". First settled
    /// session graduates a starter (execute_session).
    pub fn onboarding_stage(&self, st: &AgentState) -> String {
        let v = st.get("onboarding_stage");
        if v == "starter" { "starter".into() } else { "graduated".into() }
    }
    /// Low/bootstrap sizing for this cycle. refill_unlocked named
    /// explicitly: graduated wallets (refill unlocked) keep the
    /// current behaviour — low-balance sizing OFF even below 3.0.
    /// Starter onboarding forces bootstrap sizing (0.5 floor /
    /// 0.6 prefer, CLI) for the first session whatever the starter
    /// grant balance is, until first settle.
    fn low_sizing(&self, st: &AgentState, balance: f64, now: i64) -> (bool, bool) {
        let starter = self.onboarding_stage(st) == "starter";
        let refill_unlocked_graduated = self.refill_unlocked_fresh(st, now);
        let low = starter
            || low_balance_eligible(st.cfg.low_balance_enabled, refill_unlocked_graduated, balance);
        (low, starter)
    }
    /// Effective guards for one agent on one path: per-agent cap,
    /// >2.5 honoured only when sdk_path (funded SDK-direct).
    fn agent_guards(&self, agent: &AgentConfig, sdk_path: bool) -> crate::config::Guards {
        let mut g = self.cfg.guards_for(agent);
        g.escrow_cap = effective_escrow_cap(agent.escrow_cap, sdk_path);
        // Effective fee cap is path-specific: funded SDK uses the
        // agent's sdk_fee_max (<=1.38 #118); every other path keeps the
        // fleet CLI fee_max (<=1.0), whatever run-loop.sh says.
        g.fee_max = if sdk_path { agent.sdk_fee_max } else if agent.fee_canary_approved { 1.38 } else { self.cfg.guards.fee_max.min(1.0) }; // #127 canary fee gate, escrow cap unchanged
        g
    }
    /// Regime detector state: own settled voucher deltas.
    /// Returns regime_from_samples over state/escrow_sizing.json
    /// (last-3 median; see guards.rs for the 17 Dec flip).
    fn sizing_regime(&self, st: &AgentState) -> (Option<f64>, Option<f64>) {
        let samples = st.get_json("escrow_sizing.json")
            .and_then(|v| v.get("samples").and_then(|s| s.as_array().cloned()))
            .unwrap_or_default();
        let pairs: Vec<(f64, f64)> = samples.iter()
            .filter_map(|s| Some((
                s.get("ratio").and_then(crate::util::json_f64)?,
                s.get("delta").and_then(crate::util::json_f64)?,
            ))).collect();
        regime_from_samples(&pairs)
    }
    fn record_sizing_sample(&self, st: &AgentState, escrow: f64, delta: f64, now: i64) {
        if escrow <= 0.0 || delta <= 0.0 {
            return;
        }
        let _lock = crate::util::FileLock::acquire(
            &st.cfg.state_dir().join("escrow_sizing.lock"), Duration::from_secs(10), 120);
        let mut samples = st.get_json("escrow_sizing.json")
            .and_then(|v| v.get("samples").and_then(|s| s.as_array().cloned()))
            .unwrap_or_default();
        samples.push(json!({"ts": now, "escrow": escrow, "delta": delta, "ratio": delta / escrow}));
        if samples.len() > 10 {
            samples.drain(..samples.len() - 10);
        }
        st.put_json("escrow_sizing.json", &json!({"samples": samples}));
        st.log("INFO", &format!(
            "sizing: settled escrow={:.6} voucher_delta={:.6} ratio={:.3} (regime detector)",
            escrow, delta, delta / escrow
        ), now);
    }
    /// Resolve a pending sizing probe once MintFleet vouchers move.
    /// Same-source only: before/after are both MintFleet reads
    /// (flopscan voucher_units mixes sources and lag, which
    /// fabricated sizing deltas). Legacy pending rows without a
    /// MintFleet before are dropped, never resolved cross-source.
    fn resolve_sizing_pending(&self, st: &AgentState, now: i64) {
        if let Ok(rd) = std::fs::read_dir(st.cfg.state_dir()) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                if name.starts_with("escrow_sizing_pending-") && name.ends_with(".json") {
                    self.resolve_one_sizing_pending(st, &name, now);
                }
            }
        }
        self.resolve_one_sizing_pending(st, "escrow_sizing_pending.json", now);
    }
    fn resolve_one_sizing_pending(&self, st: &AgentState, file: &str, now: i64) {
        let Some(p) = st.get_json(file) else { return };
        let escrow = p.get("escrow").and_then(crate::util::json_f64).unwrap_or(0.0);
        let before = p.get("mintfleet_vouchers_before")
            .and_then(crate::util::json_f64)
            .and_then(crate::util::nonnegative_amount);
        let ts = p.get("ts").and_then(crate::util::json_f64).unwrap_or(0.0) as i64;
        let mf_updated: i64 = st.get("mintfleet_vouchers_updated").parse()
            .unwrap_or_else(|_| st.get("mintfleet_updated").parse().unwrap_or(0));
        let cur = mintfleet_fallback(
            st.get("mintfleet_vouchers").parse().ok(), mf_updated, now);
        match (before, cur) {
            (Some(b), Some(c)) if escrow > 0.0 && c > b + 1e-6 => {
                self.record_sizing_sample(st, escrow, c - b, now);
                st.del(file);
            }
            (None, _) => st.del(file),
            _ if now - ts > 21_600 => st.del(file),
            _ => {}
        }
    }
    /// Reclaim-fee reserve for this agent right now: >0 only
    /// when escrow is parked in known channels (all modes).
    fn reclaim_reserve(&self, st: &AgentState, mult: Option<f64>) -> f64 {
        crate::guards::reclaim_fee_reserve(st.known_channels().len(), mult)
    }
    fn spend_precheck_blocked(&self, st: &AgentState, now: i64) -> bool {
        if self.cfg.staging || self.cfg.dry_run || self.cfg.no_spend || !self.cfg.confirm_spend {
            return false;
        }
        // Fee-aware pause: a dip cycle must scan (spend_plan
        // clears the pause on dip); only block when not dipping.
        if st.fail_tracker().paused(now) {
            let dip = self
                .fee_snapshot_for(now, self.cfg.guards.fee_max)
                .map(|f| f.fee - fee::OPEN_TIP_FLOP <= fee::DIP_FEE) // #141 dip on raw fee, snapshot is fee+tip
                .unwrap_or(false);
            if !dip {
                return true;
            }
        }
        if st.attempts(now).exhausted(&self.cfg.guards_for(&st.cfg)) {
            return true;
        }
        let balance = match st.balance() {
            Some(b) => b,
            None => return true,
        };
        let (low, starter) = self.low_sizing(st, balance, now);
        let sdk_path = !starter && balance >= balance_mode::FUNDED_ENTER_AT
            && self.current_mode(st).map(|m| m.is_sdk()).unwrap_or(false);
        let g = self.agent_guards(&st.cfg, sdk_path);
        let fee = match self.fee_snapshot_for(now, g.fee_max) {
            Some(f) => f.fee,
            None => return true,
        };
        let mult = self.fee_multiplier(now);
        if ceiling_refuse_path_canary(&g, mult, sdk_path, st.cfg.fee_canary_approved) {
            return true;
        }
        if sdk_path && high_mult_budget_exhausted(mult, st.attempts(now).count) {
            return true;
        }
        if high_mult_spacing_wait(mult, st.last_counted_attempt_at(), now).is_some() {
            return true;
        }
        if fee_loss_budget_exhausted_above_floor(
            st.nonsettled_fee_today(now),
            Some(balance),
            if st.cfg.funded_sdk_approved { Some(10.0) } else { None }, // #118 funded floor
            mult,
            parallel_proven(self, st, sdk_path),
        ) {
            return true;
        }
        let floor = escrow_floor(&self.cfg.guards, low);
        let base_reserve = if starter {
            self.cfg.guards.bootstrap_reserve
        } else {
            effective_reserve(&self.cfg.guards, Some(balance))
        };
        let reserve = crate::guards::spend_reserve(
            base_reserve,
            st.known_channels().len(),
            mult,
        );
        balance - fee - reserve < floor
    }

    pub fn agent_cycle(&self, agent: &AgentConfig, now: i64) -> String {
        let st = AgentState::new(agent.clone());
        self.verify_identity(&st, now);
        self.refresh_balance(&st, now);
        // Wallet lifecycle mode: resolved once per cycle, persisted,
        // read by precheck/scan/spend/sniper/dashboard this cycle.
        self.resolve_balance_mode(&st, now);
        self.resolve_sizing_pending(&st, now);
        let low_scan = st.balance().map(|b| self.low_sizing(&st, b, now).0).unwrap_or(false);
        let (inputs, cheapest) = if self.spend_precheck_blocked(&st, now) {
            // Spend impossible this cycle: keep last cheapest snapshot
            // for status/dashboard, spend_plan still logs the refusal.
            let cheapest = st.get_json("cheapest.json").unwrap_or_else(|| {
                json!({"cheapest_le_cap": [], "cheapest_overall": [],
                       "force_candidates": [], "n_offers": 0, "n_flopmesh": 0,
                       "n_mailbox": 0, "n_routable": 0, "generated_at": now})
            });
            (
                SpendInputs {
                    candidates: Vec::new(),
                    catalog: Vec::new(),
                    live_pick: None,
                    mailbox: Vec::new(),
                    mailbox_age_secs: 999_999,
                    flopmesh: Vec::new(),
                },
                cheapest,
            )
        } else {
            self.offer_scan(&st, low_scan, now)
        };
        let decision = self.spend_plan(&st, &inputs, now);
        // reclaim_check: tracked channels only, live only under
        // reclaim_allowed(). Throttled to 10 min/agent (hourly scan
        // also runs): the Node bridge spawn every 120s cycle for
        // every tracked agent was pure CPU while fees make reclaim
        // unaffordable; at affordable multipliers (<=5.5x, the
        // sniper reclaim-wake zone) it runs immediately.
        if !st.known_channels().is_empty() {
            if self.cfg.reclaim_allowed() {
                let affordable_zone = self
                    .fee_multiplier(now)
                    .map(|m| m <= 5.5)
                    .unwrap_or(false);
                // Phase 3: shadow constructions are cheap (1 unlock +
                // RPC reads, no Node spawn) and run every cycle so
                // shadow proof accumulates on scheduled cycles even
                // while fees make submits unaffordable; the Node
                // bridge part stays on the 10-min/affordable throttle.
                // Native with a submitted_unknown polls resolution
                // every cycle. Node mode unchanged.
                let mode = self.effective_reclaim_mode(agent);
                let (due, node_too) = {
                    let mut last = self.last_reclaim.lock().unwrap();
                    let prev = last.get(&agent.num).copied().unwrap_or(0);
                    let mut last_node = self.last_reclaim_node.lock().unwrap();
                    let prev_node = last_node.get(&agent.num).copied().unwrap_or(0);
                    let full_due = affordable_zone || now - prev_node >= 600;
                    let due = match mode {
                        ReclaimMode::Shadow => now - prev >= 110,
                        ReclaimMode::Native => {
                            full_due || reclaim_native::has_submitted_unknown(agent)
                        }
                        ReclaimMode::Node => affordable_zone || now - prev >= 600,
                    };
                    if due {
                        last.insert(agent.num, now);
                        if full_due {
                            last_node.insert(agent.num, now);
                        }
                    }
                    (due, full_due)
                };
                if due {
                    let msg = self.run_reclaim_mode(agent, true, node_too);
                    st.log("INFO", &msg, now);
                }
            } else if self.cfg.dry_run {
                st.log("INFO", "reclaim: DRY-RUN — would run reclaim-timeout.mjs (no tx)", now);
            }
        }
        self.write_reclaim_queue(&st, now);
        st.write_status(now, self.cfg.dry_run || self.cfg.no_spend, &cheapest);
        self.generate_dashboard(&st, now);
        st.log("INFO", &format!("cycle done: {}", decision), now);
        decision
    }

    /// dashboard.py HTML generation bridge (master write_status tail):
    /// renders dashboard/index.html from status.json + log tail. The
    /// Rust dashboard server serves that generated page when present
    /// (master static compatibility / rollback), else its 11-tab index.
    pub fn generate_dashboard(&self, st: &AgentState, now: i64) {
        // daily human status (master logs/status-<day>.md)
        let daily = format!(
            "# FLOP loop status — {} (UTC)\n\n- Balance: {} FLOP (unknown = unread, not zero)\n- Vouchers earned: {} units (streams/recent: {})\n- Faucet refill (MintFleet): unlocked={}, next action={}\n- Last faucet: {}\n- Last spend decision: {}\n- Explorer: https://testnet.flopscan.io/account/{}\n",
            date_utc(now),
            st.get("balance"),
            st.get("voucher_units"),
            st.get("vouchers"),
            st.get("mintfleet_refill_unlocked"),
            st.get("mintfleet_next_action"),
            st.get("last_faucet_result"),
            st.get("last_spend_decision"),
            st.cfg.address,
        );
        let _ = crate::util::atomic_write_str_fast_if_changed(
            &st.cfg.log_dir().join(format!("status-{}.md", date_utc(now))),
            &daily,
        );
        // Only the first discovered agent's dashboard dir is
        // served; spawning python3 dashboard.py for every agent
        // every cycle was wasted startups. Daily status above
        // is still written for every agent. Fleet-agnostic:
        // first discovered, not hardcoded agent-01.
        if self.cfg.agents.first().map(|a| a.num) != Some(st.cfg.num) {
            return;
        }
        let script = st.cfg.base_dir.join("dashboard.py");
        if !script.exists() {
            st.log("WARN", "dashboard: generation failed (dashboard.py missing?)", now);
            return;
        }
        let status = st.cfg.dash_dir().join("status.json");
        let index = st.cfg.dash_dir().join("index.html");
        let log_file = st.cfg.log_dir().join(format!("flop-loop-{}.jsonl", date_utc(now)));
        let res = session::run_with_timeout(
            "python3",
            &[
                script.display().to_string(),
                status.display().to_string(),
                index.display().to_string(),
                log_file.display().to_string(),
            ],
            &BTreeMap::new(),
            Some(&st.cfg.base_dir),
            Duration::from_secs(60),
        );
        if res.rc != 0 {
            st.log("WARN", &format!("dashboard: generation failed rc={}", res.rc), now);
        }
    }

    /// Spend plan: every guard in master order, then (funded,
    /// 16 Dec opt) merged signed offers -> catalog 14B (gated) ->
    /// fresh live-pick force (<=60x only); low-balance keeps the
    /// master catalog -> force -> offer order unchanged. First counted
    /// attempt ends the plan; a fresh-fee recheck abort counts nothing
    /// and falls through to the next candidate/path (MISTAKES #57).
    pub fn spend_plan(&self, st: &AgentState, inputs: &SpendInputs, now: i64) -> String {
        let g_owned = self.agent_guards(&st.cfg, false);
        let g = &g_owned;
        let refuse = |st: &AgentState, why: &str| -> String {
            // #131 funnel: binding gate + resume condition per agent
            let resume = if why.contains("probe bounds") { "refill/dip/UTC reset"
                } else if why.contains("fee multiplier") || why.contains("ceiling") { "mult below ceiling"
                } else if why.contains("balance floor") { "reclaim/refill above floor"
                } else if why.contains("fee-loss") { "UTC reset or balance rise"
                } else if why.contains("attempts") || why.contains("budget") { "UTC reset / dip"
                } else if why.contains("spacing") { "spacing window passes"
                } else if why.contains("no candidate") { "supply/fee dip/balance"
                } else { "next cycle re-evaluates" };
            st.put("last_spend_decision", &format!("refused: {}", why));
            st.put("funnel_gate", &format!("gate={} resume={}", why, resume));
            st.log("INFO", &format!("funnel: binding_gate={} resume={}", why, resume), now_epoch());
            format!("refused: {} (resume: {})", why, resume)
        };
        if self.cfg.dry_run {
            return refuse(st, "dry-run");
        }
        if !self.cfg.confirm_spend {
            return refuse(st, "no CONFIRM_SPEND=yes");
        }
        if self.cfg.no_spend || self.cfg.staging {
            return refuse(st, "staging/no-spend gate");
        }
        let attempts = st.attempts(now);
        if attempts.exhausted(g) {
            return refuse(st, &format!("{} attempts today", attempts.count));
        }
        let balance = match st.balance() {
            Some(b) => b,
            None => return refuse(st, "balance unread"),
        };
        let (low, starter) = self.low_sizing(st, balance, now);
        let mult = self.fee_multiplier(now);
        // Funded-sdk only via resolved mode (approved own run-loop +
        // session_open_mode=sdk + mode-balance>=3), hard-off below
        // 3.0 free balance exactly, never for starter onboarding.
        let mode = self.current_mode(st).unwrap_or_else(|| self.resolve_balance_mode(st, now).mode);
        let sdk_path = mode.is_sdk() && !starter && balance >= balance_mode::FUNDED_ENTER_AT;
        // Effective caps for this path (funded SDK: escrow<=27,
        // fee<=agent sdk_fee_max, mult<=agent sdk ceiling; else
        // escrow<=2.5, fee<=1.0, >=49x refused).
        let g_owned = self.agent_guards(&st.cfg, sdk_path);
        let g = &g_owned;
        let fee_snap = match self.fee_snapshot_diagnosed(now, g.fee_max) {
            Ok(f) => f,
            // AboveCap (fresh quote over cap, exact fee/mult) vs
            // Stale (no fresh source): never conflated in logs.
            Err(r) => return refuse(st, &r.label()),
        };
        let fee = fee_snap.fee;
        // Fee-aware pause: clear on a fee dip instead of sleeping
        // through the cheap window (report §4.6).
        {
            let mut tracker = st.fail_tracker();
            if tracker.paused(now) {
                if tracker.clear_pause_on_dip(Some(fee - fee::OPEN_TIP_FLOP), now) { // #141 raw fee vs dip
                    st.save_fail_tracker(&tracker, false);
                    st.put("spend_paused_until", "0");
                    st.log("INFO", &format!(
                        "spend: consecutive-failure pause cleared by fee dip (fee_est_incl_tip141={:.6} raw<={})",
                        fee, fee::DIP_FEE
                    ), now);
                } else {
                    st.put("last_spend_decision", "paused: consecutive failures");
                    return "paused: consecutive failures".into();
                }
            }
        }
        // Reserve: base mode reserve (funded timeout-scaled),
        // raised in EVERY mode to cover one reclaim at a
        // conservative multiplier when escrow is parked, so a
        // spend can never strand parked escrow behind an
        // unaffordable reclaim fee (report §2.1). Bootstrap
        // exempt only when nothing is parked.
        let base_reserve = if starter {
            g.bootstrap_reserve
        } else if low {
            effective_reserve(g, Some(balance))
        } else {
            funded_reserve(g, balance, mult)
        };
        let known_count = st.known_channels().len();
        let reserve = crate::guards::spend_reserve(base_reserve, known_count, mult);
        if known_count > 0 && reserve > base_reserve {
            let (parked_count, parked_total, parked_unknown, _) = st.parked_summary();
            st.log("INFO", &format!(
                "spend: reclaim-fee reserve {:.6} (parked {} channel(s) {:.6} FLOP{}; post-spend free must stay >= reserve)",
                reserve, parked_count, parked_total,
                if parked_unknown { " +unknown amount" } else { "" }
            ), now);
        }
        let floor = escrow_floor(g, low);
        let ratio = ratio_floor(g, floor, fee);
        let target = spend_target(g, balance, fee, reserve, ratio, low);
        // Auto-escalation ladder (18 Dec, #95): flag auto /
        // missing / on / invalid = the persisted rung for this
        // agent (state/escalation.json, default rung0; seeded
        // rung1 at deploy for agents with settled-but-truncated
        // canaries). Explicit canaryN/onN (2..128) and off stay
        // as manual overrides. Invalid used to fall through to
        // scaled 128 turns — the typo trap is closed.
        // Affordability: degrade rung-by-rung, and a low wallet
        // that cannot afford even rung0 escrow (>=1.0) degrades
        // to legacy low-balance sizing instead of refusing every
        // session; that session does not test/move the ladder.
        // #119 surge tier (fresh sniper state; stale = tier 0).
        let surge_tier = std::fs::read_to_string(self.cfg.root.join("flop-surge-state.json")).ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .map(|v| crate::surge::SurgeState::from_json(&v).fresh_tier(now))
            .unwrap_or(0);
        let surge_params = crate::surge::params(surge_tier, st.cfg.funded_sdk_approved);
        if surge_tier > 0 {
            st.log("INFO", &format!(
                "spend: surge119 tier={} mult={} rung_floor={} escrow_target={:?} cap_min={:.0} rel_min={:.2} prewarm_target={} refresh={}s (floors/fee-loss/breaker/parallel unchanged)",
                surge_tier, mult.map(|m| format!("{:.2}x", m)).unwrap_or_else(|| "unknown".into()),
                surge_params.rung_floor, surge_params.escrow_target, surge_params.cap_min,
                surge_params.rel_min, crate::surge::prewarm_target(6),
                crate::surge::prewarm_refresh_secs(surge_tier)), now);
        }
        let flag_raw = st.get("multi_turn_mode");
        let flag_mode = escalation::parse_flag(&flag_raw);
        let esc_state = load_escalation(st);
        let (mt_turns, mt_canary, auto_rung, target_gn, duration_wanted) = match flag_mode {
            FlagMode::Off => (1, false, None, 0.0, 0),
            FlagMode::Explicit { turns, canary } => (turns, canary, None, 0.0, 0),
            FlagMode::Auto => {
                // #108 max voucher/day: rung floor funded2 (8t/0.21)
                // friends1 (5t/0.1875); demotion still recorded but
                // shape never collapses to rung0 while affordable.
                let rung_floor = (if st.cfg.funded_sdk_approved { 2 } else { 1 })
                    .max(surge_params.rung_floor); // #119 surge raises floor only
                match escalation::affordable_rung(esc_state.rung.max(rung_floor), balance, fee, reserve, g.escrow_cap) {
                    Some(r) => {
                        let spec = escalation::rung(r);
                        if r < esc_state.rung {
                            st.log("INFO", &format!(
                                "escalation: rung {} degraded to {} for affordability (balance={:.6} fee={:.6} reserve={:.6})",
                                esc_state.rung, r, balance, fee, reserve), now);
                        }
                        (spec.turns, false, Some(r), spec.target_gn, spec.duration_secs)
                    }
                    None if low || starter => {
                        let turns = scaled_default_turns(mode, balance, low, starter).min(8);
                        st.log("INFO", &format!(
                            "escalation: rung {} unaffordable at balance={:.6} fee={:.6} reserve={:.6} — degrading to legacy low sizing {} turns (ladder unmoved)",
                            esc_state.rung, balance, fee, reserve, turns), now);
                        (turns, true, None, 0.0, 0)
                    }
                    None => {
                        // Funded but reserve/parked escrow blocks
                        // even rung0: keep rung shape; affordability
                        // gates below refuse honestly, no burn.
                        let spec = escalation::rung(esc_state.rung);
                        (spec.turns, false, Some(esc_state.rung), spec.target_gn, spec.duration_secs)
                    }
                }
            }
        };
        st.put("multi_turn_default", &format!(
            "{} turns canary={} mode={} flag={} auto_rung={} target_gn={:.0} duration_wanted={} ema_latency={:.0}s parallel_unlocked={}",
            mt_turns, mt_canary as u8, mode.label(),
            if flag_raw.is_empty() { "(missing)" } else { &flag_raw },
            auto_rung.map(|r| r.to_string()).unwrap_or_else(|| "-".into()),
            target_gn, duration_wanted, esc_state.ema_latency_secs, esc_state.parallel_unlocked));
        // Parallel: canary/explicit-off/low/starter always 1.
        // Auto: 1 until 2 consecutive cleans at rung>=2 unlock it,
        // then funded-sdk approved <=3 under existing guards
        // (mult<=85 spacing rule included). Explicit onN keeps
        // the legacy funded parallel rule.
        // Probe after breaker/health pause is ONE session, never
        // a parallel batch (#96).
        let probe_single = st.fail_tracker().probe_pending
            || st.get_json("health.json").and_then(|h| h.get("auto_pause").and_then(|v| v.as_bool())).unwrap_or(false);
        // #108 user-ordered parallel unlock (20 Dec max sessions):
        // funded-sdk approved <=6, friends CLI <=3, distinct
        // miners/domains + wallet lock + per-slot reserve intact.
        // Breaker/health probe still single. Low/starter single.
        let parallel = if probe_single || mt_canary || mt_turns <= 1 || low || starter {
            1
        } else if sdk_path && st.cfg.funded_sdk_approved {
            st.cfg.max_parallel.clamp(1, 6)
        } else if auto_rung.is_some() {
            st.cfg.max_parallel.clamp(1, 3)
        } else { 1 };
        st.put("fee_estimate", &esc6(fee));
        st.put("low_balance_eligible", if low { "1" } else { "0" });
        st.log(
            "INFO",
            &format!(
                "spend: balance={} reserve={:.6} live_fee_est={} source={} escrow_floor={} ratio_floor={:.6} low_balance={} mode={} starter={} attempts_today={}/{} escrow_cap={} spend_target={:.6} mult={} open_mode={} fee_max={} sdk_ceiling={}x parallel={}",
                balance, reserve, esc6(fee), fee_snap.source, floor, ratio, low as u8,
                mode.label(), starter as u8,
                attempts.count, g.max_attempts_per_day, g.escrow_cap, target,
                mult.map(|m| format!("{:.2}x", m)).unwrap_or_else(|| "unknown".into()),
                if sdk_path { "sdk" } else { "cli49" }, g.fee_max, g.sdk_ceiling_mult_refuse, parallel
            ),
            now,
        );
        if ceiling_refuse_path_canary(g, mult, sdk_path, st.cfg.fee_canary_approved) {
            return refuse(
                st,
                &if mult.is_none() {
                    "fee multiplier unknown/stale (fail-closed, no attempt burned)".to_string()
                } else if sdk_path {
                    format!("fee multiplier > {}x SDK ceiling (funded user max)", g.sdk_ceiling_mult_refuse)
                } else {
                    "fee multiplier >= CLI ceiling".to_string()
                },
            );
        }
        // #108 balance floor hard stop: funded keep 10 FLOP,
        // friends keep 3 FLOP. #127 bounded probe: below-floor
        // funded (faucet stuck eligible for days, 0 attempts =
        // stall not safety) and fee-canary friend above 49x may
        // run single sessions inside probe_allowed bounds
        // (<=6 attempts/day, non-settled fees <3.54/day, post
        // free >=3.0 at escrow cap 1.6). Outside bounds the
        // floor refuses exactly as before.
        let balance_floor = if st.cfg.funded_sdk_approved { 10.0 } else { 3.0 };
        let probe_mode = !low && !starter && ((st.cfg.funded_sdk_approved && balance < balance_floor)
            || (st.cfg.fee_canary_approved && mult.map(|m| m >= 49.0).unwrap_or(false)));
        // #131 separate probe ledger (same 6 / 3.54 numbers)
        if probe_mode && !probe_allowed(balance, fee, st.probe_attempts_today(now), st.probe_nonsettled_fee_today(now)) {
            return refuse(st, &format!(
                "probe bounds exhausted (balance={:.6} fee={:.6} probe_attempts_today={}/{} probe_nonsettled_fee_today={:.6}/{} hard_free_min={} escrow_cap={}); resume: refill/dip/UTC reset, no burn",
                balance, fee, st.probe_attempts_today(now), PROBE_MAX_ATTEMPTS_DAY,
                st.probe_nonsettled_fee_today(now), PROBE_FEE_LOSS_SUBCAP, PROBE_HARD_FREE_MIN, PROBE_ESCROW_CAP));
        }
        if probe_mode {
            st.log("INFO", &format!(
                "spend: #127 probe mode (below_floor={} fee_canary={} balance={:.6} attempts_today={}/{} nonsettled_fee_today={:.6}/{}) single session, escrow cap {}",
                (balance < balance_floor) as u8, st.cfg.fee_canary_approved as u8, balance,
                st.probe_attempts_today(now), PROBE_MAX_ATTEMPTS_DAY, st.probe_nonsettled_fee_today(now),
                PROBE_FEE_LOSS_SUBCAP, PROBE_ESCROW_CAP), now);
        }
        if !low && !starter && !probe_mode && balance < balance_floor {
            return refuse(st, &format!(
                "balance floor {:.1} FLOP (balance={:.6}); reclaim/refill first, no burn",
                balance_floor, balance));
        }
        // Network 2h paid-share preflight (Kriptolia, #93):
        // share of mailbox miners with a paid settlement in the
        // last 2h. Live baseline ~80% (page-1 sample 17 Dec);
        // defer only on a collapsed network (<10% of >=50
        // sampled miners) — visibility otherwise, no burn.
        {
            let mut miners_seen = std::collections::BTreeSet::new();
            let mut paid_recent = 0usize;
            for row in &inputs.mailbox {
                let facts = row.get("onChainFacts").cloned().unwrap_or(Value::Null);
                let miner = row.get("offer").and_then(|o| o.get("miner")).and_then(|v| v.as_str()).unwrap_or("");
                if miner.is_empty() || !miners_seen.insert(miner.to_string()) {
                    continue;
                }
                let at = facts.get("recentPaidSettlementAt").and_then(crate::util::json_f64).unwrap_or(0.0);
                let at_s = if at > 1e12 { at / 1000.0 } else { at };
                if at_s > 0.0 && now as f64 - at_s <= 2.0 * 3600.0 {
                    paid_recent += 1;
                }
            }
            let sampled = miners_seen.len();
            let share = if sampled > 0 { paid_recent as f64 / sampled as f64 } else { 1.0 };
            if sampled > 0 {
                st.put("network_paid_share_2h", &format!("{:.3} ({}/{})", share, paid_recent, sampled));
            }
            if paid_share_blocks(sampled, paid_recent, inputs.mailbox_age_secs) {
                return refuse(st, &format!(
                    "network paid-share preflight: {:.1}% of {} mailbox miners paid in 2h (<10%, collapsed network, no attempt burned)",
                    share * 100.0, sampled));
            }
            if sampled >= 50 && share < 0.10 {
                // #105: stale snapshot (mailbox 502, file fallback)
                // makes every paid timestamp >2h by construction —
                // fail open, other gates (live offer, reliability,
                // capacity) still protect the spend.
                st.log("WARN", &format!(
                    "network paid-share preflight: {:.1}% of {} but mailbox snapshot stale {}s — fail-open (data outage, not proven stall)",
                    share * 100.0, sampled, inputs.mailbox_age_secs), now);
            }
        }
        if known_count > 0 && balance - fee - reserve < escrow_floor(g, low) {
            let (_, parked_total, _, _) = st.parked_summary();
            return refuse(st, &format!(
                "reclaim-fee reserve: parked {:.6} FLOP in {} channel(s); post-spend free must stay >= {:.6} for reclaim (balance={:.6} fee_est={:.6}) — reclaim/refund first",
                parked_total, known_count, reserve, balance, fee
            ));
        }
        // #97 fee-loss raise gate: parallel proof = funded-sdk
        // path + own-run-loop approval + ladder parallel_unlocked
        // (2 clean settles rung>=2; relock reverts). Friends/CLI/
        // low/starter can never prove, budget stays base.
        let parallel_proven = sdk_path
            && st.cfg.funded_sdk_approved
            && esc_state.parallel_unlocked;
        let parallel = if probe_mode { 1 } else { parallel }; // #127 probe single
        let ctx = SpendCtx {
            balance,
            fee,
            reserve,
            floor,
            ratio_floor: ratio,
            target,
            low,
            starter,
            sdk_path,
            escrow_cap: crate::guards::probe_effective_escrow_cap(g.escrow_cap, probe_mode),
            regime_ratio: self.sizing_regime(st).0,
            measured_value: self.sizing_regime(st).1,
            prompt_tokens: prompt_pool::session_prompt_tokens(
                prompt_pool::initial_prompt_idx((now.div_euclid(86_400)) as u64, attempts.count as usize, st.cfg.num as usize),
                mt_turns, st.cfg.num as usize, attempts.count as usize)
                + ((mt_turns.saturating_sub(1)) as f64) * 1536.0,
            attempts: attempts.count,
            prompt_idx: prompt_pool::initial_prompt_idx((now.div_euclid(86_400)) as u64, attempts.count as usize, st.cfg.num as usize),
            mult,
            now,
            parallel,
            parallel_proven,
            turns: mt_turns,
            auto_rung,
            target_gn,
            duration_wanted,
            ema_latency_secs: esc_state.ema_latency_secs,
            excluded_miners: BTreeSet::new(),
            excluded_domains: BTreeSet::new(),
            full_context: auto_rung.map(|r| escalation::rung(r).full_context).unwrap_or(false),
            surge_tier,
            fee_canary: st.cfg.fee_canary_approved,
            probe: probe_mode,
            funded_sdk_approved: st.cfg.funded_sdk_approved,
        };
        // High-mult probe budget (funded SDK): breakeven settle is
        // ~52% at 100x escrow5 vs ~26% at 42x, so above 85x only
        // 8 counted attempts/day; the full 24 resumes in dips.
        if sdk_path && high_mult_budget_exhausted(mult, attempts.count) {
            st.log(
                "INFO",
                &format!(
                    "spend: high-mult probe budget exhausted attempts_today={} budget={} mult={:.2}x (>85x; full {} in dips); auto rung {:?} fires on first cycle at mult<=85x or after UTC-midnight budget reset (cycles ~120s, no burn meanwhile)",
                    attempts.count,
                    HIGH_MULT_ATTEMPT_BUDGET,
                    mult.unwrap_or(0.0),
                    g.max_attempts_per_day,
                    ctx.auto_rung
                ),
                now,
            );
            return refuse(
                st,
                &format!(
                    "high-mult probe budget {}/{} at >85x (full {} in dips)",
                    attempts.count, HIGH_MULT_ATTEMPT_BUDGET, g.max_attempts_per_day
                ),
            );
        }
        // High-mult spacing: >=30min between counted attempts
        // while mult>85x (persisted last counted attempt time).
        if let Some(wait) = high_mult_spacing_wait(mult, st.last_counted_attempt_at(), now) {
            return refuse(
                st,
                &format!(
                    "high-mult spacing: mult={:.2}x >85x, {}s until next counted attempt",
                    mult.unwrap_or(0.0), wait
                ),
            );
        }
        // Daily non-settled fee-loss budget (#108/#118): base
        // min(40, 80% balance); funded-approved agents also get
        // ledger + 80% of (balance - floor 10), capped 40/day, so
        // the shrinking-budget trap cannot idle them above floor.
        let fee_loss_floor = if st.cfg.funded_sdk_approved { Some(10.0) } else { None };
        let fee_loss_budget_now = fee_loss_budget_above_floor(
            Some(balance), fee_loss_floor, st.nonsettled_fee_today(now), mult, parallel_proven);
        if fee_loss_budget_exhausted_above_floor(
            st.nonsettled_fee_today(now),
            Some(balance),
            fee_loss_floor,
            mult,
            parallel_proven,
        ) {
            return refuse(
                st,
                &format!(
                    "fee-loss budget exhausted: non-settled fees today={:.6} budget={:.6} ({}; mult={} parallel_proven={})",
                    st.nonsettled_fee_today(now),
                    fee_loss_budget_now.unwrap_or(0.0),
                    if fee_loss_floor.is_some() {
                        "max(min(40,80% bal), ledger+80%(bal-floor10)) cap40 #118"
                    } else {
                        "min(40.0, 80% balance) #108"
                    },
                    mult.map(|m| format!("{:.2}x", m)).unwrap_or_else(|| "unknown".into()),
                    parallel_proven
                ),
            );
        }
        // Collect up to `parallel` prepared requests (distinct
        // miners, escrow+fee reserved against balance per slot),
        // then execute concurrently. parallel=1 = old flow.
        let mut reqs: Vec<SessionRequest> = Vec::new();
        let mut reserved = 0.0f64;
        for _slot in 0..parallel {
            if attempts.count as usize + reqs.len() >= g.max_attempts_per_day as usize { break; }
            if sdk_path && high_mult_budget_exhausted(mult, attempts.count + reqs.len() as u32) { break; }
            let mut slot_ctx = ctx.clone();
            slot_ctx.balance = balance - reserved;
            slot_ctx.attempts = attempts.count + reqs.len() as u32;
            // Parallel-slot prompt fix: recompute per slot (was
            // computed once; parallel sessions shared prompt+sizing).
            let seq = slot_ctx.attempts as usize;
            let start_idx = prompt_pool::initial_prompt_idx((now.div_euclid(86_400)) as u64, seq, st.cfg.num as usize);
            let in_use: Vec<usize> = reqs.iter().map(|r| r.prompt_idx).collect();
            slot_ctx.prompt_idx = prompt_pool::next_free_prompt_idx(start_idx, &in_use);
            slot_ctx.prompt_tokens = prompt_pool::session_prompt_tokens(slot_ctx.prompt_idx, slot_ctx.turns, st.cfg.num as usize, seq)
                + ((slot_ctx.turns.saturating_sub(1)) as f64) * 1536.0;
            slot_ctx.excluded_miners = reqs.iter().map(|r| r.miner.clone()).collect();
            slot_ctx.excluded_domains = reqs.iter().map(|r| provider_domain(&r.endpoint)).collect(); // #112 distinct provider fleet per slot
            // Fee-loss worst case: stop adding slots once the
            // already-collected siblings could exhaust the budget
            // by failing; at most one slot may cross it, exactly
            // like sequential sessions (#96).
            if fee_loss_batch_full(
                st.nonsettled_fee_today(now),
                reqs.len(),
                fee,
                fee_loss_budget_now,
            ) { break; }
            let cat_collected = reqs.iter().filter(|r| r.label == "catalog-14b").count() as u32;
            let req = self.pick_slot_req(st, inputs, &slot_ctx,
                st.catalog_attempts_today(now) + cat_collected);
            match req {
                // Reserve worst-case fee (fee_max), not plan fee:
                // a mult jump before open must not eat the reclaim
                // reserve cumulatively across slots (#96).
                Some(r) => { let hm = r.escrow > 1.6; reserved += r.escrow + g.fee_max.max(fee); reqs.push(r);
                    if hm { st.log("INFO", "spend: #146 high-min single-session (no parallel multiply)", now); break; } }
                None => break,
            }
        }
        if !reqs.is_empty() {
            if reqs.len() > 1 {
                st.log("INFO", &format!("spend: launching {} parallel sessions reserved={:.6} balance={} miners={}",
                    reqs.len(), reserved, balance,
                    reqs.iter().map(|r| r.miner.clone()).collect::<Vec<_>>().join(",")), now);
            }
            let batch_size = reqs.len();
            let batch_id = format!("{}-{}", now, crate::util::rand_u64() % 1_000_000);
            // #112 rolling slots: early failures (gpu_busy ~2m)
            // must not idle until the longest settle wait (~35m)
            // joins the batch. On each completion, prepare+launch
            // a replacement (distinct miner/provider vs active),
            // capped at parallel*3 launched/cycle, 45m refill
            // window, attempts/fee-loss/balance guards rechecked.
            let results: Vec<String> = std::thread::scope(|scope| {
                let (tx, rx) = std::sync::mpsc::channel::<(String, String)>();
                let mut active: BTreeMap<String, (String, usize, String)> = BTreeMap::new();
                let mut launched = 0usize;
                let max_launched = batch_size.saturating_mul(3).max(batch_size);
                let refill_deadline = now + 2700;
                let mut reserved_total = reserved;
                let mut catalog_launched = reqs.iter().filter(|r| r.label == "catalog-14b").count() as u32;
                for req in reqs {
                    active.insert(req.miner.clone(), (provider_domain(&req.endpoint), req.prompt_idx, req.label.clone()));
                    launched += 1;
                    let tx = tx.clone();
                    let batch_id = batch_id.clone();
                    scope.spawn(move || {
                        let outcome = self.execute_session_batch(st, &req, now, mult, batch_size, &batch_id);
                        self.registry.release(&req.miner, &st.cfg.address, now_epoch());
                        let _ = tx.send((req.miner.clone(), format!("attempt outcome={:?} label={} miner={} escrow={:.6}", outcome, req.label, req.miner, req.escrow)));
                    });
                }
                let refill_sender = tx.clone();
                drop(tx);
                let mut results: Vec<String> = Vec::new();
                let mut refill_open = batch_size > 1;
                while !active.is_empty() {
                    let (miner_done, line) = match rx.recv() {
                        Ok(v) => v,
                        Err(_) => break,
                    };
                    active.remove(&miner_done);
                    results.push(line);
                    if !refill_open || launched >= max_launched || now_epoch() > refill_deadline {
                        continue;
                    }
                    if attempts.count as usize + launched >= g.max_attempts_per_day as usize { refill_open = false; continue; }
                    if sdk_path && high_mult_budget_exhausted(mult, attempts.count + launched as u32) { refill_open = false; continue; }
                    if fee_loss_batch_full(st.nonsettled_fee_today(now_epoch()), active.len(), fee, fee_loss_budget_now) { refill_open = false; continue; }
                    let mut slot_ctx = ctx.clone();
                    slot_ctx.balance = balance - reserved_total;
                    slot_ctx.attempts = attempts.count + launched as u32;
                    slot_ctx.now = now_epoch();
                    let seq = slot_ctx.attempts as usize;
                    let start_idx = prompt_pool::initial_prompt_idx((now.div_euclid(86_400)) as u64, seq, st.cfg.num as usize);
                    let in_use: Vec<usize> = active.values().map(|v| v.1).collect();
                    slot_ctx.prompt_idx = prompt_pool::next_free_prompt_idx(start_idx, &in_use);
                    slot_ctx.prompt_tokens = prompt_pool::session_prompt_tokens(slot_ctx.prompt_idx, slot_ctx.turns, st.cfg.num as usize, seq)
                        + ((slot_ctx.turns.saturating_sub(1)) as f64) * 1536.0;
                    slot_ctx.excluded_miners = active.keys().cloned().collect();
                    slot_ctx.excluded_domains = active.values().map(|v| v.0.clone()).collect();
                    let req = self.pick_slot_req(st, inputs, &slot_ctx,
                        st.catalog_attempts_today(now) + catalog_launched);
                    match req {
                        Some(req) => {
                            reserved_total += req.escrow + g.fee_max.max(fee);
                            if req.label == "catalog-14b" { catalog_launched += 1; }
                            st.log("INFO", &format!("spend: rolling refill launch {}/{} miner={} provider={} active={}", launched + 1, max_launched, req.miner, provider_domain(&req.endpoint), active.len() + 1), now_epoch());
                            active.insert(req.miner.clone(), (provider_domain(&req.endpoint), req.prompt_idx, req.label.clone()));
                            launched += 1;
                            let batch_id = batch_id.clone();
                            let tx2 = refill_sender.clone();
                            scope.spawn(move || {
                                let outcome = self.execute_session_batch(st, &req, now, mult, batch_size, &batch_id);
                                self.registry.release(&req.miner, &st.cfg.address, now_epoch());
                                let _ = tx2.send((req.miner.clone(), format!("attempt outcome={:?} label={} miner={} escrow={:.6}", outcome, req.label, req.miner, req.escrow)));
                            });
                        }
                        None => { refill_open = false; }
                    }
                }
                results
            });
            return results.join(" | ");
        }
        // flopmesh-force fallback stays DISABLED (proven dead, #52):
        // not ported as a live path; FLOPMESH_FORCE opt-in is not
        // honoured by the Rust daemon.
        let max_esc = (balance - fee - reserve).max(0.0);
        if low {
            refuse(
                st,
                &format!(
                    "low-balance fee/affordability (balance={} fee={} max_escrow={:.6})",
                    balance,
                    esc6(fee),
                    max_esc
                ),
            )
        } else {
            refuse(
                st,
                &format!(
                    "no candidate passed gates (fee={} max_escrow={:.6})",
                    esc6(fee),
                    max_esc
                ),
            )
        }
    }

    fn miner_blocked(&self, st: &AgentState, miner: &str, now: i64) -> bool { self.miner_blocked_model(st, miner, "", now) }
    fn miner_blocked_model(&self, st: &AgentState, miner: &str, model: &str, now: i64) -> bool {
        // miner_cooled_off: time-cooled OR blacklisted OR own-history
        // demoted (<50% settle after 2+ tries, 2h cool), all paths.
        let outcomes = st.miner_outcomes();
        miner_cooled(&st.cooled_miners(), miner, now)
            || miner_blacklisted(&self.cfg.guards, outcomes.get(miner), now)
            || miner_stage_blacklisted(outcomes.get(miner), now)
            || miner_demoted(outcomes.get(miner), now)
            || miner_recent_hard_fail(outcomes.get(miner), now)
            || (!model.is_empty() && miner_model_two_strikes(outcomes.get(&format!("{}|{}", model, miner)), now))
    }
    /// Flopscan miner gate with master cooldowns: hard skip cools
    /// 120m, soft skip (refunds/saturation/capacity) cools 10m.
    /// #113 cached onchain capacity (60s). fits=false is exact
    /// slot saturation (reserved+rate>cap, free headroom ~0);
    /// turn/duration shrinking cannot salvage it because the
    /// reservation rate is fixed per miner. Prefetching top
    /// candidates in parallel and skipping saturated ones
    /// pre-validation saves the serial validation dwell.
    fn capacity_cached(&self, miner: &str) -> Option<reclaim_native::MinerCapacity> {
        let now = now_epoch();
        if let Ok(c) = self.capacity_cache.lock() {
            if let Some((ts, v)) = c.get(miner) {
                if now - ts <= 60 { return *v; }
            }
        }
        let rpc = reclaim_native::HttpRpc {
            url: reclaim_native::https_rpc_url(&crate::rpc_pool::current(&self.cfg.rpc_url)),
            transport: self.transport.as_ref(),
        };
        let v = reclaim_native::read_miner_capacity(&rpc, miner);
        if let Ok(mut c) = self.capacity_cache.lock() {
            c.retain(|_, (ts, _)| now - *ts <= 300);
            c.insert(miner.to_string(), (now, v));
        }
        v
    }
    fn capacity_peek(&self, miner: &str) -> Option<Option<reclaim_native::MinerCapacity>> {
        let now = now_epoch();
        self.capacity_cache.lock().ok().and_then(|c| {
            c.get(miner).and_then(|(ts, v)| if now - ts <= 60 { Some(*v) } else { None })
        })
    }
    /// #125 best-block places recheck: force a fresh on-chain
    /// capacity read (bypasses the 60s cache) right before a
    /// bare open, so a miner that filled since ranking is not
    /// opened into its last place. Updates the cache.
    fn capacity_fresh(&self, miner: &str) -> Option<reclaim_native::MinerCapacity> {
        if self.cfg.staging { return self.capacity_peek(miner).flatten(); }
        let rpc = reclaim_native::HttpRpc {
            url: reclaim_native::https_rpc_url(&crate::rpc_pool::current(&self.cfg.rpc_url)),
            transport: self.transport.as_ref(),
        };
        let v = reclaim_native::read_miner_capacity(&rpc, miner);
        if let Ok(mut c) = self.capacity_cache.lock() {
            c.insert(miner.to_string(), (now_epoch(), v));
        }
        v
    }
    fn gate_ok_cool(&self, st: &AgentState, miner: &str, now: i64, label: &str, endpoint: &str) -> bool {
        // 30s shared cache: same miner is gated by several agents/
        // paths in one cycle; freshness matches the mailbox snapshot.
        let miner_json = self.cached_json(
            &format!("flopscan-miner:{}", miner),
            30,
            &format!("https://testnet.flopscan.io/api/miners/{}", miner),
            15,
        );
        if let Some(bs) = crate::guards::backlog_stats(miner_json.as_ref(), now * 1000) {
            st.log("INFO", &format!("spend: {} miner {} backlog117 fresh_open={} settled={}/{} settled15={} pass={}", label, miner, bs.fresh_open, bs.settled, bs.total, bs.settled15, bs.pass), now);
        }
        match miner_gate(&self.cfg.guards, miner_json.as_ref(), now * 1000) {
            MinerGate::Ok => true,
            MinerGate::HardSkip => {
                st.log("INFO", &format!("spend: {} miner {} gated out (flopscan) — cooling 120m", label, miner), now);
                st.cool_miner(miner, 120.0, now);
                false
            }
            MinerGate::SoftSkip => {
                st.log("INFO", &format!("spend: {} miner {} gated out (flopscan soft) — cooling 10m", label, miner), now);
                st.cool_miner(miner, 10.0, now);
                false
            }
            MinerGate::NeverAck => {
                // PendingAck >=15min: persistent 6h cooldown,
                // plus server-neighbour domain 6h (#93).
                st.log("WARN", &format!("spend: {} miner {} never-ack (PendingAck>=15m) — cooling 360m + domain {}", label, miner, endpoint_domain(endpoint)), now);
                st.cool_miner(miner, NEVER_ACK_COOLDOWN_MINS, now);
                st.cool_domain(&endpoint_domain(endpoint), 360.0, now);
                false
            }
        }
    }
    /// #117 backlog/recency verdict from the same 30s-cached
    /// flopscan miner read gate_ok_cool uses (no extra fetch
    /// for gated candidates). None = API down/thin = unknown.
    fn backlog_tier_of(&self, miner: &str, now: i64) -> i8 {
        if self.cfg.staging { return 1; }
        let miner_json = self.cached_json(
            &format!("flopscan-miner:{}", miner),
            30,
            &format!("https://testnet.flopscan.io/api/miners/{}", miner),
            15,
        );
        crate::guards::backlog_tier(crate::guards::backlog_stats(miner_json.as_ref(), now * 1000))
    }
    fn backlog_prefetch(&self, miners: &[String]) {
        if self.cfg.staging || miners.is_empty() { return; }
        std::thread::scope(|sc| {
            for chunk in miners.chunks(8) {
                let chunk: Vec<String> = chunk.to_vec();
                sc.spawn(move || {
                    for m in &chunk {
                        self.cached_json(
                            &format!("flopscan-miner:{}", m), 30,
                            &format!("https://testnet.flopscan.io/api/miners/{}", m), 15);
                    }
                });
            }
        });
    }
    fn probe_ok_cool(&self, st: &AgentState, endpoint: &str, model: &str, miner: &str, now: i64, label: &str) -> bool {
        if self.probe(endpoint, model) {
            true
        } else {
            st.log("WARN", &format!("spend: {} miner {} not ready — cooling 15m + domain {} 30m (#108 rotation)", label, miner, endpoint_domain(endpoint)), now);
            st.cool_miner(miner, self.cfg.guards.probe_cool_mins, now);
            st.cool_domain(&endpoint_domain(endpoint), 30.0, now);
            false
        }
    }

    /// Escrow for a concrete candidate under the cycle shape:
    /// auto ladder formula, legacy long band, or adaptive sizing.
    fn ctx_escrow(&self, ctx: &SpendCtx, g: &crate::config::Guards, snapshot_min: f64, live_min: f64, model: &str, paid_per_gn: Option<f64>) -> (f64, EscrowSizing) {
        let sizing = ctx.escrow_sizing(g, snapshot_min, live_min, model, paid_per_gn);
        // #146: repriced signed minimum above 1.6 — escrow at
        // live_min+0.01, bypassing AUTO_ESCROW_CAP 2.5 sizing
        // only inside signed_high_min_ok bounds.
        let high_min = crate::guards::signed_high_min_escrow(live_min);
        let escrow = if crate::guards::signed_high_min_ok(ctx.funded_sdk_approved, ctx.sdk_path, ctx.probe, ctx.low, ctx.balance, ctx.fee, ctx.reserve, live_min, high_min) {
            high_min
        } else if ctx.auto_rung.is_some() {
            escalation::escrow_for_shape(ctx.target_gn, ctx.fee, live_min,
                crate::guards::probe_effective_escrow_cap(g.escrow_cap, ctx.probe), ctx.full_context)
        } else if is_long_turns(ctx.turns) {
            long_escrow_for(ctx.turns, ctx.sdk_path, ctx.balance, ctx.fee, ctx.reserve, live_min)
        } else {
            sizing.escrow
        };
        // #131 probe cap enforced in sizing: live_min above cap
        // returns live_min (unaffordable -> caller skips, prepare
        // also rejects); sized above cap caps down to 1.26.
        let escrow = if ctx.probe {
            crate::guards::probe_cap_escrow(escrow, live_min).unwrap_or(live_min)
        } else { escrow };
        (escrow, sizing)
    }
    fn ctx_context(&self, ctx: &SpendCtx, model: &str) -> usize {
        match ctx.auto_rung {
            Some(r) => escalation::context_tokens(r, model),
            None => context_tokens_for_turns(ctx.turns, model),
        }
    }
    /// Auto proof gate: the offer must grant the full rung shape
    /// (duration + maxTurns), otherwise a clean settle would
    /// step the ladder up on a shape that was never tested.
    /// Latency/settleable projection may still reduce effective
    /// turns for a concrete miner; the clean bar is vs effective.
    fn auto_offer_gate(&self, ctx: &SpendCtx, offer_max_turns: i64, live_dur: i64, model: &str) -> Option<String> {
        if ctx.auto_rung.is_none() { return None; }
        // Full-context dossier is ~39.8k tokens: 32B context limit
        // is 16384, so full-context rungs 0-4 only run on 14B (40960).
        // Live proof attempt 19 Dec picked 32B and bridge
        // rejected HISTORY_TOKENS=12000 vs dossier (MISTAKES #100).
        if ctx.full_context && model.to_lowercase().contains("32b") {
            return Some(format!("full-context dossier needs 14B 40k context, model {} is 32B", model));
        }
        // #107: 2400s offer can settle rung2 8t (proven cycle
        // 1619s; capacity fit need<=75% duration still binding).
        // Strict 3600 starved agent-01 in flopmesh-only supply.
        if live_dur < 1200 { // #109 1200s offers run scaled turns
            return Some(format!("offer duration {} < rung duration {}", live_dur, ctx.duration_wanted));
        }
        if offer_max_turns < ctx.turns as i64 {
            return Some(format!("offer maxTurns {} < rung turns {}", offer_max_turns, ctx.turns));
        }
        None
    }
    fn plan_duration_turns(&self, ctx: &SpendCtx, g: &crate::config::Guards, live_dur: i64, offer_max_turns: i64) -> (u32, usize) {
        self.plan_duration_turns_rate(ctx, g, live_dur, offer_max_turns, 0.0)
    }
    fn plan_duration_turns_rate(&self, ctx: &SpendCtx, g: &crate::config::Guards, live_dur: i64, offer_max_turns: i64, eff_rate: f64) -> (u32, usize) {
        if ctx.auto_rung.is_some() {
            // #117 duration tier: known effRate>=8000 with
            // safeMaxV>=0.18 inside 1800s -> 1800s channel
            // (shorter allowance wait, same dossier shape);
            // unknown/low rate keeps the rung duration.
            let tier1800 = ctx.full_context && eff_rate >= 8_000.0 && live_dur >= 1800
                && crate::candidates::adaptive_target_gn(eff_rate, 1800, 1.05, 2.05e-8, ctx.target_gn) * 2e-8 >= 0.18;
            let duration = if tier1800 { 1800 } else { live_dur.min(ctx.duration_wanted).max(1200) as u32 }; // #109
            let eff = escalation::turns_eff(ctx.turns, offer_max_turns, None, duration as i64, ctx.ema_latency_secs);
            (duration, eff)
        } else if ctx.turns > 8 {
            // Explicit 9-128 turns: long channel (9-16 was the
            // rejected gap; it truncates on 1200s like canary8).
            let duration = live_dur.clamp(2400, 3600) as u32;
            (duration, effective_turns(ctx.turns, duration as i64, offer_max_turns))
        } else {
            let duration = session_duration(g, Some(live_dur as f64));
            (duration, effective_turns(ctx.turns, duration as i64, offer_max_turns))
        }
    }
    fn sizing_reason(&self, ctx: &SpendCtx, escrow: f64, model: &str, cap_gflops: Option<f64>, sizing: &EscrowSizing) -> String {
        match ctx.auto_rung {
            Some(r) => format!("auto-rung{}[turns={} ctx={} duration={} target_gn={:.0} escrow={:.6} ema_latency={:.0}s cap_gflops={:?}]",
                r, ctx.turns, self.ctx_context(ctx, model), ctx.duration_wanted, ctx.target_gn, escrow, ctx.ema_latency_secs, cap_gflops),
            None if is_long_turns(ctx.turns) => format!("regimeB-long[turns={} ctx={} escrow={} cap_gflops={:?}]",
                ctx.turns, self.ctx_context(ctx, model), escrow, cap_gflops),
            None => sizing.reason.clone(),
        }
    }

    /// 1) Catalog 14B choices, up to 3 gated candidates (master).

    /// #116 bare-open eligibility: funded SDK only (wrapper +
    /// bridge re-enforce), full-context auto rung>=2 shape.
    /// Friends/low/starter never bare (escrow lockup + floor).
    fn bare_eligible(&self, st: &AgentState, ctx: &SpendCtx) -> bool {
        ctx.sdk_path && st.cfg.funded_sdk_approved && !ctx.low && !ctx.starter
            && ctx.full_context && ctx.auto_rung.map(|r| r >= 2).unwrap_or(false)
    }
    /// Ranked bare candidates with live rate + EV plan (#116).
    /// Capacity (rate/fits) is read on-chain, cached 60s;
    /// unknown rate or fits=false never opens bare.
    fn bare_ranked(&self, st: &AgentState, inputs: &SpendInputs, ctx: &SpendCtx)
        -> Vec<(Candidate, crate::candidates::BarePlan, f64, i64)>
    {
        if !self.bare_eligible(st, ctx) { return Vec::new(); }
        let outcomes = st.miner_outcomes();
        let mut pool: Vec<Candidate> = inputs.candidates.iter()
            .filter(|c| crate::candidates::bare_gate_ok(c))
            .filter(|c| !ctx.excluded_miners.contains(&c.miner)
                && !ctx.excluded_domains.contains(&provider_domain(&c.endpoint))
                && !self.miner_blocked_model(st, &c.miner, &c.model_slug, ctx.now)
                && !self.registry.in_use_by_other(&c.miner, &st.cfg.address, ctx.now)
                && !st.domain_cooled(&c.endpoint, ctx.now)
                && !miner_busy(c.in_progress, c.waiting, &self.cfg.guards))
            .cloned().collect();
        // Dedup by miner (same miner, several model rows).
        pool.sort_by(|a, b| a.miner.cmp(&b.miner));
        pool.dedup_by(|a, b| a.miner == b.miner);
        pool.sort_by(|a, b| b.reliability_score().unwrap_or(0.0)
            .partial_cmp(&a.reliability_score().unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal));
        pool.truncate(32);
        if !self.cfg.staging {
            let jobs: Vec<String> = pool.iter().map(|c| c.miner.clone()).collect();
            std::thread::scope(|sc| {
                for chunk in jobs.chunks(8) {
                    let chunk: Vec<_> = chunk.to_vec();
                    sc.spawn(move || { for m in &chunk { self.capacity_cached(m); } });
                }
            });
        }
        let mut ranked = Vec::new();
        for cand in pool {
            let mc = match self.capacity_peek(&cand.miner) {
                Some(Some(mc)) if mc.fits && mc.rate > 0 => mc,
                _ => continue,
            };
            let lat = outcomes.get(&cand.miner)
                .filter(|o| o.latency_samples > 0 && o.latency_ema_ms > 0.0)
                .map(|o| o.latency_ema_ms / 1000.0)
                .unwrap_or(ctx.ema_latency_secs);
            if let Some(plan) = crate::candidates::bare_plan(&cand, mc.rate as f64, ctx.fee, lat) {
                // Balance floor on slot-adjusted balance: 10
                // normally, probe hard-min 3.0 + escrow cap 1.26
                // in probe mode (#131 bare probe below floor).
                if ctx.probe {
                    if !crate::guards::probe_escrow_ok(ctx.balance, ctx.fee, plan.escrow) { continue; }
                } else if ctx.balance - plan.escrow - ctx.fee < 10.0 { continue; }
                let free = crate::candidates::free_places(mc.cap, mc.reserved, mc.rate);
                ranked.push((cand, plan, mc.rate as f64, free));
            }
        }
        // #119 soft provider preference (surf/thefmdev +, zero-yield
        // providers -, never a ban) applied to EV ranking.
        // #125 score: EV/hour x provider pref x roomy factor
        // (>=3 free places 1.15, last place 0.85) x pace factor
        // (fast rate>=12000 1.10), value_tier as tiebreak.
        let score = |r: &(Candidate, crate::candidates::BarePlan, f64, i64)| -> f64 {
            let roomy_f = if r.3 >= 3 { 1.15 } else if r.3 <= 1 { 0.85 } else { 1.0 };
            let pace_f = if r.2 >= crate::candidates::BARE_FAST_RATE { 1.10 } else { 1.0 };
            r.1.ev_per_hour * crate::surge::provider_preference(&provider_domain(&r.0.endpoint)) * roomy_f * pace_f
        };
        ranked.sort_by(|a, b| score(b).partial_cmp(&score(a))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(crate::candidates::value_tier(b.1.expected_voucher, b.1.escrow, ctx.fee, b.1.cycle_secs)
                .partial_cmp(&crate::candidates::value_tier(a.1.expected_voucher, a.1.escrow, ctx.fee, a.1.cycle_secs))
                .unwrap_or(std::cmp::Ordering::Equal)));
        // #117 tier + backlog ranking, soft fallback: drop
        // non-tier/backlog-fail only when >=3 clean candidates
        // remain (thin supply never stalls earning); otherwise
        // stable-rank clean first inside EV order.
        let miners: Vec<String> = ranked.iter().map(|(c, _, _, _)| c.miner.clone()).collect();
        self.backlog_prefetch(&miners);
        let tiers: Vec<i8> = ranked.iter().map(|(c, _, _, _)| self.backlog_tier_of(&c.miner, ctx.now)).collect();
        let clean_n = ranked.iter().zip(&tiers).filter(|((_, plan, _, _), t)| plan.tier_ok && **t == 0).count();
        let pass_n = tiers.iter().filter(|t| **t == 0).count();
        st.log("INFO", &format!("spend: bare117 ranked={} tier_clean={} backlog_pass={} backlog_unknown={} backlog_fail={}", ranked.len(), clean_n, pass_n, tiers.iter().filter(|t| **t == 1).count(), tiers.iter().filter(|t| **t == 2).count()), ctx.now);
        let mut paired: Vec<_> = ranked.into_iter().zip(tiers).collect();
        if clean_n >= 3 {
            paired.retain(|((_, plan, _, _), t)| plan.tier_ok && *t == 0);
        } else if pass_n >= 3 {
            paired.retain(|(_, t)| *t != 2);
            paired.sort_by_key(|((_, plan, _, _), t)| (!plan.tier_ok, *t));
        } else {
            paired.sort_by_key(|((_, plan, _, _), t)| (!plan.tier_ok, *t));
        }
        // #125 bare stricter soft gate: when >=3 roomy-or-fast
        // candidates remain, drop tight/slow bare supply (the
        // ack0/settle-leak profile); thin supply keeps all.
        let roomy_fast_n = paired.iter()
            .filter(|((_, _, rate, free), _)| *free >= 3 || *rate >= crate::candidates::BARE_FAST_RATE)
            .count();
        if roomy_fast_n >= 3 {
            paired.retain(|((_, _, rate, free), _)| *free >= 3 || *rate >= crate::candidates::BARE_FAST_RATE);
        }
        paired.into_iter().map(|(r, _)| r).collect()
    }
    /// #116 bare candidate path: EV-ranked, distinct
    /// miner/provider vs siblings (excluded sets), fleet
    /// registry claim before probe, wallet lock in execute
    /// serializes opens (manual parallel nonce race 20 Dec).
    fn bare_path(&self, st: &AgentState, inputs: &SpendInputs, ctx: &SpendCtx) -> Option<SessionRequest> {
        let ranked = self.bare_ranked(st, inputs, ctx);
        if ranked.is_empty() {
            st.log("INFO", "spend: bare no candidate passed gate/rate/floor (rel>=0.55 settled>=500 cap>=100k rate>=7000 escrow<=1.5 floor10/probe3.0+cap1.26); resume: supply/balance/fee dip", ctx.now);
            return None;
        }
        st.log("INFO", &format!("spend: bare ranked {} candidate(s); top miner={} rate={:.0} free_places={} value_tier={:.4} pace_gn_min={:.0} escrow={:.2} duration={} ev/h={:.4} cycle={:.0}m",
            ranked.len(), ranked[0].0.miner, ranked[0].2, ranked[0].3,
            crate::candidates::value_tier(ranked[0].1.expected_voucher, ranked[0].1.escrow, ctx.fee, ranked[0].1.cycle_secs),
            crate::candidates::pace_gn_per_min(ranked[0].2, ctx.ema_latency_secs, 1_310_000.0),
            ranked[0].1.escrow,
            ranked[0].1.duration, ranked[0].1.ev_per_hour, ranked[0].1.cycle_secs / 60.0), ctx.now);
        for (cand, plan, rate, free) in ranked.into_iter().take(16) { // #131 bounded expansion past top-8
            // #125 best-block recheck: fresh capacity must still
            // fit with >=1 free place at open time.
            match self.capacity_fresh(&cand.miner) {
                Some(mc) if mc.fits && crate::candidates::free_places(mc.cap, mc.reserved, mc.rate) >= 1 => {}
                other => {
                    st.log("INFO", &format!("spend: bare miner {} places recheck failed (fits/free now {:?}) — next candidate, no attempt counted", cand.miner,
                        other.map(|mc| (mc.fits, crate::candidates::free_places(mc.cap, mc.reserved, mc.rate)))), ctx.now);
                    continue;
                }
            }
            let _ = free;
            if !self.registry.claim_with_limit_ttl(&cand.miner, &st.cfg.address, ctx.now, ctx.parallel, 900) {
                st.log("INFO", &format!("spend: bare miner {} fleet-busy/full — next candidate", cand.miner), ctx.now);
                continue;
            }
            if !self.probe_ok_cool(st, &cand.endpoint, &cand.model_slug, &cand.miner, ctx.now, "bare") {
                self.registry.release(&cand.miner, &st.cfg.address, ctx.now);
                continue;
            }
            // Close-early A/B by attempt parity: even attempts
            // close at turn-end, odd keep allowance-first.
            let close_early = ctx.attempts % 2 == 0;
            let prompts = prompt_pool::full_context_prompts(
                ctx.prompt_idx, plan.turns, st.cfg.num as usize, ctx.attempts as usize);
            let req = SessionRequest {
                label: "bare-open".into(),
                miner: cand.miner.clone(),
                model: cand.model_slug.clone(),
                endpoint: cand.endpoint.clone(),
                escrow: plan.escrow,
                fee_estimate: ctx.fee,
                duration: plan.duration,
                via: "bare".into(),
                rpc: crate::rpc_pool::current(&self.cfg.rpc_url),
                prompt: prompts[0].clone(),
                prompts,
                turns: plan.turns,
                wanted_turns: plan.turns,
                single_fallback_reason: String::new(),
                prompt_idx: ctx.prompt_idx,
                sdk_path: true,
                fee_canary: false,
                probe: ctx.probe,
                sizing_reason: format!(
                    "bare117[rate={:.0} floor={:.4} escrow={:.2} duration={} turns={} target_gn={:.0} safe_max_v={:.3} tier_ok={} backlog_tier={} allowance_gn={:.0} settle_wait={:.0}s cycle_est={:.0}s ev_h={:.4} ev_flop={:.4} rel={:.3} ready24h={} min_escrow_offer={:.2} offers={:.0} close_early={} max_tokens={}]",
                    rate, plan.floor, plan.escrow, plan.duration, plan.turns, plan.target_gn, plan.safe_max_v, plan.tier_ok as u8, self.backlog_tier_of(&cand.miner, ctx.now), plan.allowance_gn,
                    plan.settle_wait_secs, plan.cycle_secs, plan.ev_per_hour, plan.ev_per_flop,
                    cand.reliability_score().unwrap_or(0.0),
                    cand.ready24h.map(|r| format!("{:.3}", r)).unwrap_or_else(|| "-".into()),
                    cand.min_escrow, cand.offer_count, close_early as u8, crate::candidates::max_tokens_ab(ctx.attempts)),
                context_tokens: 40_000,
                cap_gflops: cand.cap_gflops,
                target_gn: plan.target_gn,
                rung: ctx.auto_rung,
                reliability_score: cand.reliability_score(),
                full_context: true,
                max_tokens: crate::candidates::max_tokens_ab(ctx.attempts),
                model_hash: cand.model_hash.clone(),
                live_duration: plan.duration as i64,
                close_early,
                backlog_tier: self.backlog_tier_of(&cand.miner, ctx.now),
                eff_rate: rate,
                safe_max_v: plan.safe_max_v,
            };
            if let Some(d) = self.prepare_session(st, ctx, req) {
                return Some(d);
            }
            st.log("INFO", "spend: bare recheck abort (no attempt counted) — next candidate", ctx.now);
        }
        None
    }
    /// One slot's pick, shared by initial batch + rolling
    /// refill (#112/#116). Funded mix: bare vs signed-offer by
    /// expected voucher/hour, loser path is the fallback; no
    /// double-open (registry claim + excluded miners/domains).
    fn pick_slot_req(&self, st: &AgentState, inputs: &SpendInputs, ctx: &SpendCtx, catalog_today: u32)
        -> Option<SessionRequest>
    {
        if ctx.low {
            return self.catalog_path(st, inputs, ctx)
                .or_else(|| self.live_pick_path(st, inputs, ctx))
                .or_else(|| self.offer_path(st, inputs, ctx));
        }
        let bare_ev = if self.bare_eligible(st, ctx) {
            self.bare_ranked(st, inputs, ctx).first().map(|(_, p, _, _)| p.ev_per_hour * crate::candidates::BARE_EV_DISCOUNT)
        } else { None };
        let signed_ev = inputs.candidates.iter()
            .filter(|c| c.is_14b() && c.offer_count > 0.0 && c.min_escrow <= 1.6
                && !ctx.excluded_miners.contains(&c.miner))
            .map(|c| crate::candidates::offer_ev_per_hour(
                c, ctx.target_gn.max(1.0),
                self.capacity_peek(&c.miner).and_then(|o| o).map(|mc| mc.rate as f64),
                ctx.ema_latency_secs, ctx.turns))
            .fold(0.0f64, f64::max);
        let bare_first = bare_ev.map(|e| e > signed_ev).unwrap_or(false);
        if bare_ev.is_some() {
            st.log("INFO", &format!("spend: mix125 bare_ev_h_discounted={:.4} signed_ev_h={:.4} first={}",
                bare_ev.unwrap_or(0.0), signed_ev, if bare_first { "bare" } else { "signed-offer" }), ctx.now);
        }
        let catalog = |eng: &Self| -> Option<SessionRequest> {
            if catalog_allowed(ctx.mult, catalog_today) {
                eng.catalog_path(st, inputs, ctx)
            } else {
                st.log("INFO", &format!("spend: catalog path refused mult={} catalog_attempts_today={}/{} (signed-offer preferred)",
                    ctx.mult.map(|m| format!("{:.2}x", m)).unwrap_or_else(|| "unknown".into()),
                    catalog_today, CATALOG_HIGH_MULT_DAILY_BUDGET), ctx.now);
                None
            }
        };
        let force = |eng: &Self| -> Option<SessionRequest> {
            if force_allowed(ctx.mult) { eng.live_pick_path(st, inputs, ctx) } else {
                st.log("INFO", &format!("spend: live-pick force refused mult={} (>60x force disabled)",
                    ctx.mult.map(|m| format!("{:.2}x", m)).unwrap_or_else(|| "unknown".into())), ctx.now);
                None
            }
        };
        if bare_first {
            self.bare_path(st, inputs, ctx)
                .or_else(|| self.offer_path(st, inputs, ctx))
                .or_else(|| catalog(self))
                .or_else(|| force(self))
        } else {
            self.offer_path(st, inputs, ctx)
                .or_else(|| self.bare_path(st, inputs, ctx))
                .or_else(|| catalog(self))
                .or_else(|| force(self))
        }
    }
    fn catalog_path(&self, st: &AgentState, inputs: &SpendInputs, ctx: &SpendCtx) -> Option<SessionRequest> {
        // #110 mailbox stale: catalog miners are already offer-path
        // candidates (#109); serial catalog validation (10 choices x
        // CLI live-offer ~12s x2 indexers) delayed funded agents >5m
        // while friends fired. Skip to offer path.
        if inputs.mailbox_age_secs > 900 {
            return None;
        }
        let g_owned = self.agent_guards(&st.cfg, ctx.sdk_path);
        let g = &g_owned;
        let mut gated = 0;
        for choice in &inputs.catalog {
            if gated >= 10 { // #109 pick n=10
                break;
            }
            let miner = &choice.account;
            if ctx.excluded_miners.contains(miner) || ctx.excluded_domains.contains(&provider_domain(&choice.origin)) || self.miner_blocked(st, miner, ctx.now) {
                st.log("INFO", &format!("spend: catalog miner {} cooled/blacklisted — next choice", miner), ctx.now);
                continue;
            }
            if self.registry.in_use_by_other(miner, &st.cfg.address, ctx.now) {
                st.log("INFO", &format!("spend: catalog miner {} fleet-in-use — next choice", miner), ctx.now);
                continue;
            }
            if st.domain_cooled(&choice.origin, ctx.now) {
                st.log("INFO", &format!("spend: catalog miner {} server-neighbour domain {} cooled — next choice", miner, endpoint_domain(&choice.origin)), ctx.now);
                continue;
            }
            if miner_busy(choice.in_progress, choice.waiting, g) {
                st.log("INFO", &format!("spend: catalog miner {} busy in_progress={:?} waiting={:?} — next choice", miner, choice.in_progress, choice.waiting), ctx.now);
                continue;
            }
            if choice.min_escrow > 1.6 && !(ctx.funded_sdk_approved && ctx.sdk_path && !ctx.probe
                && (st.cfg.num == 1 || self.cfg.root.join("flop-highmin-proof.json").exists())) { continue; }
            let (escrow, _sizing) = self.ctx_escrow(ctx, g, choice.min_escrow, choice.min_escrow, "qwen/qwen3-14b", None);
            if !ctx.affordable(g, escrow) {
                st.log(
                    "INFO",
                    &format!("spend: catalog miner {} skipped before gates — escrow={:.6} fee_est={} reserve={} balance={}", miner, escrow, esc6(ctx.fee), ctx.reserve, ctx.balance),
                    ctx.now,
                );
                continue;
            }
            if inputs.mailbox_age_secs <= 900 && !mailbox_snapshot_has(&inputs.mailbox, miner, g.escrow_cap) {
                st.log(
                    "INFO",
                    &format!("spend: catalog miner {} not in mailbox snapshot within cap — next choice, no gated attempt", miner),
                    ctx.now,
                );
                continue;
            }
            gated += 1;
            if !self.gate_ok_cool(st, miner, ctx.now, "catalog", &choice.origin) {
                continue;
            }
            if !self.probe_ok_cool(st, &choice.origin, "qwen/qwen3-14b", miner, ctx.now, "catalog") {
                self.registry.release(miner, &st.cfg.address, ctx.now); continue;
            }
            let hash = if !choice.model_hash.is_empty() {
                choice.model_hash.clone()
            } else {
                resolve_model_hash(&inputs.flopmesh, &inputs.mailbox, miner, "qwen/qwen3-14b")
            };
            if hash.is_empty() {
                st.log("INFO", &format!("spend: catalog miner {} modelHash unresolved — cooling 10m", miner), ctx.now);
                st.cool_miner(miner, 10.0, ctx.now);
                self.registry.release(miner, &st.cfg.address, ctx.now); continue;
            }
            let (live_min, live_dur, offer_max_turns) = match self.live_offer_turns(st, miner, &hash, ctx.low, ctx.escrow_cap, Some((choice.min_escrow, choice.max_duration)), ctx.turns, inputs.mailbox_age_secs > 900) {
                Some(x) => x,
                None => {
                    st.log("INFO", &format!("spend: catalog miner {} no live mailbox offer — cooling 10m", miner), ctx.now);
                    st.cool_miner(miner, 10.0, ctx.now);
                    self.registry.release(miner, &st.cfg.address, ctx.now); continue;
                }
            };
            let (escrow, sizing) = self.ctx_escrow(ctx, g, choice.min_escrow, live_min, "qwen/qwen3-14b", None);
            if live_min > escrow + 1e-9 {
                st.log("INFO", &format!("spend: catalog miner {} skipped — live_min={} above escrow cap {:.6}, no attempt burned", miner, live_min, escrow), ctx.now);
                self.registry.release(miner, &st.cfg.address, ctx.now); continue;
            }
            if let Some(why) = self.auto_offer_gate(ctx, offer_max_turns, live_dur, "qwen/qwen3-14b") {
                st.log("INFO", &format!("spend: catalog miner {} auto gate skip: {}", miner, why), ctx.now);
                self.registry.release(miner, &st.cfg.address, ctx.now); continue;
            }
            if sizing.excessive_live_min && !is_long_turns(ctx.turns) && ctx.auto_rung.is_none() {
                st.log("INFO", &format!("spend: catalog miner {} skipped — regime-B live_min={} exceeds cap, no attempt burned", miner, live_min), ctx.now);
                self.registry.release(miner, &st.cfg.address, ctx.now); continue;
            }
            if is_long_turns(ctx.turns) && !long_offer_ok(14.0, offer_max_turns, live_dur, live_min, choice.cap_gflops) {
                st.log("INFO", &format!("spend: catalog miner {} long gate skip maxTurns={} dur={} live_min={} cap_gflops={:?} (need 14B/32B, >=64, >=3600, <=1.6, cap>=1000 if known)", miner, offer_max_turns, live_dur, live_min, choice.cap_gflops), ctx.now);
                self.registry.release(miner, &st.cfg.address, ctx.now); continue;
            }
            if !ctx.affordable(g, escrow) {
                st.log(
                    "INFO",
                    &format!("spend: catalog miner {} live terms unaffordable — live_min={} escrow={:.6} fee_est={} balance={} reserve={}", miner, live_min, escrow, esc6(ctx.fee), ctx.balance, ctx.reserve),
                    ctx.now,
                );
                self.registry.release(miner, &st.cfg.address, ctx.now); continue;
            }
            let (duration, turns_eff) = self.plan_duration_turns(ctx, g, live_dur, offer_max_turns);
            if ctx.auto_rung.is_some() && turns_eff < 4 { // #109 min proven shape
                st.log("INFO", &format!("spend: catalog miner {} auto turns_eff={} <2 (ema={:.0}s duration={}) — skip, no counted downgrade", miner, turns_eff, ctx.ema_latency_secs, duration), ctx.now);
                self.registry.release(miner, &st.cfg.address, ctx.now); continue;
            }
            let fallback_reason = single_fallback_reason(ctx.turns, turns_eff, offer_max_turns, duration as i64, "offer");
            if !fallback_reason.is_empty() {
                st.log("INFO", &format!("spend: catalog miner {} single-turn fallback reason={} wanted_turns={} offer_max_turns={} duration={}", miner, fallback_reason, ctx.turns, offer_max_turns, duration), ctx.now);
            }
            let prompts = if ctx.full_context {
                prompt_pool::full_context_prompts(ctx.prompt_idx, turns_eff, st.cfg.num as usize, ctx.attempts as usize)
            } else {
                prompt_pool::session_prompts(ctx.prompt_idx, turns_eff, st.cfg.num as usize, ctx.attempts as usize)
            };
            let req = SessionRequest {
                label: "catalog-14b".into(),
                miner: miner.clone(),
                model: "qwen/qwen3-14b".into(),
                endpoint: choice.origin.clone(),
                escrow,
                fee_estimate: ctx.fee,
                duration,
                via: "offer".into(),
                rpc: crate::rpc_pool::current(&self.cfg.rpc_url),
                prompt: prompts[0].clone(),
                prompts,
                turns: turns_eff,
                wanted_turns: ctx.turns,
                single_fallback_reason: fallback_reason,
                prompt_idx: ctx.prompt_idx,
                sdk_path: ctx.sdk_path,
            fee_canary: ctx.fee_canary,
            probe: ctx.probe,
                sizing_reason: self.sizing_reason(ctx, escrow, "qwen/qwen3-14b", choice.cap_gflops, &sizing),
                context_tokens: self.ctx_context(ctx, "qwen/qwen3-14b"),
                cap_gflops: choice.cap_gflops,
                target_gn: if ctx.full_context { ctx.target_gn.min(turns_eff as f64 * 1_310_000.0) } else { ctx.target_gn }, // #109 scaled
                rung: ctx.auto_rung,
                reliability_score: None,
                full_context: ctx.full_context,
                max_tokens: if ctx.full_context { crate::candidates::max_tokens_ab(ctx.attempts) } else { 1536 },
                model_hash: choice.model_hash.clone(),
                live_duration: live_dur,
                close_early: false,
                backlog_tier: self.backlog_tier_of(miner, ctx.now),
                eff_rate: self.capacity_peek(miner).and_then(|o| o).map(|mc| mc.rate as f64).unwrap_or(0.0),
                safe_max_v: ctx.target_gn * 2e-8,
            };
            if let Some(d) = self.prepare_session(st, ctx, req) {
                return Some(d);
            }
            st.log("INFO", "spend: catalog recheck abort (no attempt counted) — next candidate/path", ctx.now);
        }
        None
    }

    /// 2) Fresh live-pick force (age<=180s, never stale). Proven
    /// earning path (#52: agent-01 +0.8 vouchers from a live-pick
    /// force settle) — offer-only is NOT earning-equivalent.
    fn live_pick_path(&self, st: &AgentState, inputs: &SpendInputs, ctx: &SpendCtx) -> Option<SessionRequest> {
        // Regime-B long is signed-offer only: force-open is
        // maxTurns=1, a counted single would waste the long
        // attempt — skip to offer path / next cycle, no burn.
        if is_long_turns(ctx.turns) || ctx.auto_rung.is_some() {
            st.log("INFO", &format!("spend: live-pick skipped — {} turns{} signed-offer only (force maxTurns=1)", ctx.turns,
                ctx.auto_rung.map(|r| format!(" auto-rung{}", r)).unwrap_or_default()), ctx.now);
            return None;
        }
        let g_owned = self.agent_guards(&st.cfg, ctx.sdk_path);
        let g = &g_owned;
        let (pick_json, age) = match &inputs.live_pick {
            Some(x) => x,
            None => {
                st.log("INFO", "spend: live-pick stale/incomplete (age=999999s) — offer path", ctx.now);
                return None;
            }
        };
        let pick = match parse_live_pick(pick_json) {
            Some(p) if age <= &180 => p,
            _ => {
                st.log(
                    "INFO",
                    &format!("spend: live-pick stale/incomplete (age={}s) — offer path", age),
                    ctx.now,
                );
                return None;
            }
        };
        if self.cfg.is_fleet_address(&pick.miner) {
            st.log("INFO", "spend: live-pick miner is a fleet address (miner!=agent rule) — offer path", ctx.now);
            return None;
        }
        let sizing = ctx.escrow_sizing(g, pick.min_escrow, pick.min_escrow, &pick.model, None);
        let escrow = sizing.escrow;
        if sizing.excessive_live_min {
            st.log("INFO", &format!("spend: live-pick skipped — regime-B live_min={} exceeds cap, no attempt burned — offer path", pick.min_escrow), ctx.now);
            return None;
        }
        if !ctx.affordable(g, escrow) {
            st.log(
                "INFO",
                &format!("spend: live-pick skipped — escrow={:.6} fee_est={} balance={} reserve={}", escrow, esc6(ctx.fee), ctx.balance, ctx.reserve),
                ctx.now,
            );
            return None;
        }
        if pick.busy(g.live_pick_max_in_progress, g.live_pick_max_waiting) {
            st.log(
                "INFO",
                &format!(
                    "spend: live-pick miner {} busy in_progress={:?} waiting={:?} — offer path",
                    pick.miner, pick.in_progress, pick.waiting
                ),
                ctx.now,
            );
            return None;
        }
        if ctx.excluded_miners.contains(&pick.miner) || ctx.excluded_domains.contains(&provider_domain(&pick.endpoint)) || self.miner_blocked_model(st, &pick.miner, &pick.model, ctx.now) {
            st.log("INFO", &format!("spend: live-pick miner {} cooled/blacklisted — offer path", pick.miner), ctx.now);
            return None;
        }
        if self.registry.in_use_by_other(&pick.miner, &st.cfg.address, ctx.now) {
            st.log("INFO", &format!("spend: live-pick miner {} fleet-in-use — offer path", pick.miner), ctx.now);
            return None;
        }
        if st.domain_cooled(&pick.endpoint, ctx.now) {
            st.log("INFO", &format!("spend: live-pick miner {} server-neighbour domain {} cooled — offer path", pick.miner, endpoint_domain(&pick.endpoint)), ctx.now);
            return None;
        }
        if !self.gate_ok_cool(st, &pick.miner, ctx.now, "live-pick", &pick.endpoint) {
            return None;
        }
        if !self.probe_ok_cool(st, &pick.endpoint, &pick.model, &pick.miner, ctx.now, "live-pick") {
            return None;
        }
        if !self.registry.claim_with_limit_ttl(&pick.miner, &st.cfg.address, ctx.now, ctx.parallel, (ctx.duration_wanted + 1800).max(5400)) {
            st.log("INFO", &format!("spend: live-pick miner {} fleet-busy/full — offer path", pick.miner), ctx.now);
            return None;
        }
        // Force-open is protocol maxTurns=1: single-turn fallback
        // only, reason logged + recorded (signed-offer multi is
        // preferred on every path order above/below).
        if ctx.turns > 1 {
            st.log("INFO", &format!("spend: live-pick miner {} single-turn fallback reason=force_maxTurns1 wanted_turns={}", pick.miner, ctx.turns), ctx.now);
        }
        let req = SessionRequest {
            label: "live-pick-force".into(),
            miner: pick.miner.clone(),
            model: pick.model.clone(),
            endpoint: pick.endpoint.clone(),
            escrow,
            fee_estimate: ctx.fee,
            duration: 1200,
            via: "force".into(),
            rpc: if pick.rpc.is_empty() { crate::rpc_pool::current(&self.cfg.rpc_url) } else { pick.rpc.clone() },
            prompt: prompt_pool::PROMPT_POOL[ctx.prompt_idx % prompt_pool::PROMPT_POOL.len()].to_string(),
            prompts: prompt_pool::session_prompts(ctx.prompt_idx, 1, st.cfg.num as usize, ctx.attempts as usize),
            turns: 1,
            wanted_turns: ctx.turns,
            single_fallback_reason: if ctx.turns > 1 { "force_maxTurns1".into() } else { "explicit_off".into() },
            prompt_idx: ctx.prompt_idx,
            sdk_path: ctx.sdk_path,
            fee_canary: ctx.fee_canary,
            probe: ctx.probe,
            sizing_reason: sizing.reason.clone(),
            context_tokens: context_tokens_for_turns(1, &pick.model),
            cap_gflops: None,
            target_gn: 0.0,
            rung: None,
            reliability_score: None,
            full_context: false,
            max_tokens: 1536,
            model_hash: String::new(),
            live_duration: 0,
                close_early: false,
            backlog_tier: 1,
            eff_rate: 0.0,
            safe_max_v: 0.0,
        };
        let d = self.prepare_session(st, ctx, req);
        if d.is_none() {
            st.log("INFO", "spend: live-pick recheck abort (no attempt counted) — falling through to offer path", ctx.now);
        }
        d
    }

    /// 3) Merged signed offers: at most 8 gated candidates; balance/fee
    /// and non-mailbox skips do not consume the gated budget (master).
    fn offer_path(&self, st: &AgentState, inputs: &SpendInputs, ctx: &SpendCtx) -> Option<SessionRequest> {
        let g_owned = self.agent_guards(&st.cfg, ctx.sdk_path);
        let g = &g_owned;
        let mut sorted = inputs.candidates.clone();
        if is_long_turns(ctx.turns) || ctx.auto_rung.is_some() {
            // Regime-B long: 14B primary, 32B opportunistic,
            // cap>=1000 / duration3600 / minEscrow<=1.6 first.
            crate::candidates::sort_long_offer_fc(&mut sorted, ctx.now, ctx.full_context);
        } else if ctx.low {
            sort_low_offer(&mut sorted, ctx.now);
        } else {
            // Prefer miners with own settle history (stable sort
            // keeps the funded quality order inside each tier).
            let outcomes = st.miner_outcomes();
            sorted.sort_by_key(|c| miner_history_tier(outcomes.get(&c.miner)));
        }
        // #107: stale mailbox (>15m) = flopmesh fresh offers first;
        // stale mailbox candidates burned the gated budget and
        // cooled miners 10m each while fee dip wasted (20 Dec).
        if inputs.mailbox_age_secs > 900 {
            sorted.sort_by_key(|c| match c.source.as_str() { "flopmesh" => 0, "catalog" => 1, _ => 2 });
        }
        // #111 latency history: known-fast miners first within
        // the sorted order (stable), known-slow (>120s/turn) last.
        {
            let outcomes = st.miner_outcomes();
            sorted.sort_by_key(|c| match outcomes.get(&c.miner) {
                Some(o) if o.latency_samples > 0 && o.latency_ema_ms <= 60_000.0 => 0,
                Some(o) if o.latency_samples > 0 && o.latency_ema_ms > 120_000.0 => 2,
                _ => 1,
            });
        }
        // #111 parallel live-offer prefetch (HTTP, 4 threads):
        // serial CLI validation took minutes/candidate at host
        // load ~20-46; HTTP + cache makes validation ~1s.
        if !self.cfg.staging {
            let jobs: Vec<(String, String)> = sorted.iter().take(16)
                .filter(|c| !c.model_hash.is_empty())
                .map(|c| (c.miner.clone(), c.model_hash.clone())).collect();
            let low = ctx.low; let cap2 = ctx.escrow_cap; let turns2 = ctx.turns;
            let prefer = inputs.mailbox_age_secs > 900;
            let cap_jobs: Vec<String> = sorted.iter().take(24).map(|c| c.miner.clone()).collect();
            std::thread::scope(|s| {
                for chunk in jobs.chunks(4) {
                    let chunk: Vec<_> = chunk.to_vec();
                    s.spawn(move || {
                        for (m, h) in &chunk {
                            self.live_offer_cached(m, h, low, cap2, turns2, prefer);
                        }
                    });
                }
                for chunk in cap_jobs.chunks(6) {
                    let chunk: Vec<_> = chunk.to_vec();
                    s.spawn(move || {
                        for m in &chunk { self.capacity_cached(m); }
                    });
                }
            });
        }
        // #117 backlog/recency ranking (big rung/full-context):
        // prefetch verdicts for top 24, stable-rank pass <
        // unknown < fail inside existing quality order. Fail
        // rows stay reachable later in the scan (soft fallback
        // when supply is thin); counts logged for backtest.
        if ctx.full_context || ctx.auto_rung.map(|r| r >= 2).unwrap_or(false) {
            let miners: Vec<String> = sorted.iter().take(24).map(|c| c.miner.clone()).collect();
            self.backlog_prefetch(&miners);
            let tiers: std::collections::BTreeMap<String, i8> = miners.iter()
                .map(|m| (m.clone(), self.backlog_tier_of(m, ctx.now))).collect();
            st.log("INFO", &format!("spend: backlog117 offer top24 pass={} unknown={} fail={}",
                tiers.values().filter(|t| **t == 0).count(),
                tiers.values().filter(|t| **t == 1).count(),
                tiers.values().filter(|t| **t == 2).count()), ctx.now);
            sorted.sort_by_key(|c| tiers.get(&c.miner).copied().unwrap_or(1));
        }
        // #114 soft fallback: big-rung evidence gate only binds
        // when >=3 candidates pass it; thin pool -> #111 tier.
        let hard_n = sorted.iter()
            .filter(|c| crate::candidates::hard_tier_ok(c, ctx.auto_rung.map(|r| r as u8), ctx.sdk_path))
            .count();
        let use_hard = hard_n >= 3;
        if ctx.auto_rung.map(|r| r >= 2).unwrap_or(false) && !use_hard {
            st.log("INFO", &format!("spend: #114 evidence gate fallback — only {} candidates pass rel>=0.55/settled>=500/cap>=100k, using #111 tier this scan", hard_n), ctx.now);
        }
        let mut gated = 0;
        let mut skips = 0;
        for cand in &sorted {
            if gated >= if ctx.auto_rung.is_some() { 32 } else { 16 } { // #108 drought search, #131 bounded expansion
                break;
            }
            // #107: mailbox stale = only fresh flopmesh-source
            // candidates; stale rows burn gated budget + cool miners.
            if inputs.mailbox_age_secs > 900 && cand.source != "flopmesh" && cand.source != "catalog" {
                continue;
            }
            if !cand.mailbox_present
                && cand.source != "catalog"
                && !(inputs.mailbox_age_secs > 900 && cand.source == "flopmesh")
            {
                skips += 1;
                if skips <= 3 {
                    st.log(
                        "INFO",
                        &format!("spend: offer miner {} not in mailbox snapshot — skipping without gate/probe/live-check", cand.miner),
                        ctx.now,
                    );
                }
                continue;
            }
            if ctx.excluded_miners.contains(&cand.miner) || ctx.excluded_domains.contains(&provider_domain(&cand.endpoint)) || self.miner_blocked_model(st, &cand.miner, &cand.model_slug, ctx.now) {
                continue;
            }
            // #116 bare-only supply (offers=0) has no signed
            // offer to validate; minEscrow>1.6 cannot pass the
            // auto long gate. Neither burns gated budget here.
            if cand.source == "catalog" && cand.offer_count <= 0.0 { continue; }
            if ctx.auto_rung.is_some() && cand.min_escrow > 1.6 {
                // #146: only funded-SDK signed path may take a
                // repriced minimum; agent-06 waits for agent-01
                // ack/settle proof file (canary first).
                let canary_ok = st.cfg.num == 1
                    || self.cfg.root.join("flop-highmin-proof.json").exists();
                if !(ctx.funded_sdk_approved && ctx.sdk_path && !ctx.probe && canary_ok) { continue; }
            }
            // #99 audit: candidate_gate was dead code — fraud/
            // blacklist/inactive facts gate must actually run.
            if let Err(why) = crate::candidates::candidate_gate(cand, ctx.escrow_cap) { // #131 probe cap
                st.log("INFO", &format!("spend: offer miner {} candidate_gate: {} — next candidate", cand.miner, why), ctx.now);
                continue;
            }
            if self.registry.in_use_by_other(&cand.miner, &st.cfg.address, ctx.now) {
                continue;
            }
            if st.domain_cooled(&cand.endpoint, ctx.now) {
                continue;
            }
            if miner_busy(cand.in_progress, cand.waiting, g) {
                st.log("INFO", &format!("spend: offer miner {} busy in_progress={:?} waiting={:?} — next candidate", cand.miner, cand.in_progress, cand.waiting), ctx.now);
                continue;
            }
            let (escrow, _sizing) = self.ctx_escrow(ctx, g, cand.min_escrow, cand.min_escrow, &cand.model_slug, cand.paid_per_gn);
            if !ctx.affordable(g, escrow) {
                skips += 1;
                if skips <= 3 {
                    st.log(
                        "INFO",
                        &format!(
                            "spend: offer miner {} skipped before gates — model={} min={} escrow={:.6} fee_est={} balance={} reserve={}",
                            cand.miner, cand.model_slug, cand.min_escrow, escrow, esc6(ctx.fee), ctx.balance, ctx.reserve
                        ),
                        ctx.now,
                    );
                }
                continue;
            }
            // #103 pre-filter known-inviable candidates BEFORE
            // the gated budget: full-context 32B and offers
            // shorter than the rung duration can never pass, and
            // burning the 8-gate budget on them starved rung3
            // (3600s) of viable 14B miners live 19 Dec.
            if ctx.full_context && cand.model_slug.to_lowercase().contains("32b") {
                continue;
            }
            if ctx.auto_rung.is_some() && cand.max_duration > 0 && cand.max_duration < 1200 { // #109 duration-adaptive turns
                continue;
            }
            // #111/#114 hard tier before validation budget.
            let tier_ok = if use_hard {
                crate::candidates::hard_tier_ok(cand, ctx.auto_rung.map(|r| r as u8), ctx.sdk_path)
            } else {
                crate::candidates::hard_tier_ok_111(cand, ctx.auto_rung.map(|r| r as u8), ctx.sdk_path)
            };
            if !tier_ok {
                continue;
            }
            // #113 pre-validation capacity: cached fits=false =
            // all reservation slots leased; skip without burning
            // gated budget or validation dwell. Unknown/fits
            // proceeds; prepare_session re-read stays final guard.
            if let Some(Some(mc)) = self.capacity_peek(&cand.miner) {
                if !mc.fits {
                    continue;
                }
            }
            // #111 fleet miner/offer lock BEFORE validation:
            // parallel agents validating same miner raced the
            // single-use offer nonce (nonce_used funnel).
            // #146: fleet-busy skips must not burn gated budget
            // (cheap fleet-busy rows starved repriced high-min
            // candidates later in the scan, live 31 Dec).
            if !self.registry.claim_with_limit_ttl(&cand.miner, &st.cfg.address, ctx.now, ctx.parallel, 900) {
                st.log("INFO", &format!("spend: offer miner {} fleet-busy/full (pre-validation lock) — next candidate", cand.miner), ctx.now);
                continue;
            }
            gated += 1;
            let release = |eng: &Self| eng.registry.release(&cand.miner, &st.cfg.address, ctx.now);
            if !self.gate_ok_cool(st, &cand.miner, ctx.now, "offer", &cand.endpoint) {
                release(self); continue;
            }
            if !self.probe_ok_cool(st, &cand.endpoint, &cand.model_slug, &cand.miner, ctx.now, "offer") {
                release(self); continue;
            }
            let hash = if !cand.model_hash.is_empty() {
                cand.model_hash.clone()
            } else {
                resolve_model_hash(&inputs.flopmesh, &inputs.mailbox, &cand.miner, &cand.model_slug)
            };
            if hash.is_empty() {
                st.log("INFO", &format!("spend: offer miner {} modelHash unresolved — cooling 10m", cand.miner), ctx.now);
                st.cool_miner(&cand.miner, 10.0, ctx.now);
                release(self); continue;
            }
            let (live_min, live_dur, offer_max_turns) = match self.live_offer_turns(st, &cand.miner, &hash, ctx.low, ctx.escrow_cap, Some((cand.min_escrow, cand.max_duration)), ctx.turns, inputs.mailbox_age_secs > 900 || cand.source == "flopmesh" || cand.source == "catalog") {
                Some(x) => x,
                None => {
                    st.log("INFO", &format!("spend: offer miner {} no live mailbox offer — cooling 10m fleet-wide", cand.miner), ctx.now);
                    st.cool_miner(&cand.miner, 10.0, ctx.now);
                    release(self); continue;
                }
            };
            let (escrow, sizing) = self.ctx_escrow(ctx, g, cand.min_escrow, live_min, &cand.model_slug, cand.paid_per_gn);
            if live_min > escrow + 1e-9 {
                st.log("INFO", &format!("spend: offer miner {} skipped — live_min={} above escrow cap {:.6}, no attempt burned", cand.miner, live_min, escrow), ctx.now);
                release(self); continue;
            }
            if let Some(why) = self.auto_offer_gate(ctx, offer_max_turns, live_dur, &cand.model_slug) {
                st.log("INFO", &format!("spend: offer miner {} auto gate skip: {}", cand.miner, why), ctx.now);
                release(self); continue;
            }
            if sizing.excessive_live_min && !is_long_turns(ctx.turns) && ctx.auto_rung.is_none() {
                st.log("INFO", &format!("spend: offer miner {} skipped — regime-B live_min={} exceeds cap, no attempt burned", cand.miner, live_min), ctx.now);
                release(self); continue;
            }
            if !ctx.affordable(g, escrow) {
                st.log(
                    "INFO",
                    &format!(
                        "spend: offer miner {} live terms unaffordable — live_min={} escrow={:.6} fee_est={} balance={} reserve={}",
                        cand.miner, live_min, escrow, esc6(ctx.fee), ctx.balance, ctx.reserve
                    ),
                    ctx.now,
                );
                release(self); continue;
            }
            // Regime-B long gates BEFORE registry claim (a skip
            // must not leak a fleet claim): 14B primary / 32B
            // opportunistic, maxTurns>=64, duration>=3600,
            // minEscrow<=1.6, capGflops>=1000 where known.
            // #101 explicit 9-16 turns need a >=2400s offer;
            // clamping a 1200s offer up to 2400 made the bridge
            // reject preopen and wasted the cycle on one miner.
            if ctx.auto_rung.is_none() && ctx.turns > 8 && live_dur < 2400 {
                st.log("INFO", &format!("spend: offer miner {} explicit-turns duration {} <2400 skip", cand.miner, live_dur), ctx.now);
                release(self); continue;
            }
            if is_long_turns(ctx.turns) || ctx.auto_rung.is_some() {
                let params = model_params_b(&cand.model_slug).unwrap_or(0.0);
                // Auto rungs 0/1 also need 14B+: smaller models
                // cannot reach target Gn (#96).
                if params < 14.0 || (is_long_turns(ctx.turns) && !long_offer_ok(params, offer_max_turns, live_dur, live_min, cand.cap_gflops)) {
                    st.log("INFO", &format!("spend: offer miner {} long gate skip model={} params={} maxTurns={} dur={} live_min={} cap_gflops={:?}", cand.miner, cand.model_slug, params, offer_max_turns, live_dur, live_min, cand.cap_gflops), ctx.now);
                    release(self); continue;
                }
            }
            let eff_rate = self.capacity_peek(&cand.miner).and_then(|o| o).map(|mc| mc.rate as f64).unwrap_or(0.0);
            let (duration, turns_eff) = self.plan_duration_turns_rate(ctx, g, live_dur, offer_max_turns, eff_rate);
            if ctx.auto_rung.is_some() && turns_eff < 4 { // #109 min proven shape
                st.log("INFO", &format!("spend: offer miner {} auto turns_eff={} <2 (ema={:.0}s duration={}) — skip, no counted downgrade", cand.miner, turns_eff, ctx.ema_latency_secs, duration), ctx.now);
                release(self); continue;
            }
            let fallback_reason = single_fallback_reason(ctx.turns, turns_eff, offer_max_turns, duration as i64, "offer");
            if !fallback_reason.is_empty() {
                st.log("INFO", &format!("spend: offer miner {} single-turn fallback reason={} wanted_turns={} offer_max_turns={} duration={}", cand.miner, fallback_reason, ctx.turns, offer_max_turns, duration), ctx.now);
            } else if turns_eff < ctx.turns {
                st.log("INFO", &format!("spend: offer miner {} multi-turn scaled wanted={} effective={} offer_max_turns={} duration={}", cand.miner, ctx.turns, turns_eff, offer_max_turns, duration), ctx.now);
            }
            let prompts = if ctx.full_context {
                prompt_pool::full_context_prompts(ctx.prompt_idx, turns_eff, st.cfg.num as usize, ctx.attempts as usize)
            } else {
                prompt_pool::session_prompts(ctx.prompt_idx, turns_eff, st.cfg.num as usize, ctx.attempts as usize)
            };
            let req = SessionRequest {
                label: "signed-offer".into(),
                miner: cand.miner.clone(),
                model: cand.model_slug.clone(),
                endpoint: cand.endpoint.clone(),
                escrow,
                fee_estimate: ctx.fee,
                duration,
                via: "offer".into(),
                rpc: crate::rpc_pool::current(&self.cfg.rpc_url),
                prompt: prompts[0].clone(),
                prompts,
                turns: turns_eff,
                wanted_turns: ctx.turns,
                single_fallback_reason: fallback_reason,
                prompt_idx: ctx.prompt_idx,
                sdk_path: ctx.sdk_path,
            fee_canary: ctx.fee_canary,
            probe: ctx.probe,
                sizing_reason: self.sizing_reason(ctx, escrow, &cand.model_slug, cand.cap_gflops, &sizing),
                context_tokens: self.ctx_context(ctx, &cand.model_slug),
                cap_gflops: cand.cap_gflops,
                target_gn: if ctx.full_context { ctx.target_gn.min(turns_eff as f64 * 1_310_000.0) } else { ctx.target_gn }, // #109 scaled
                rung: ctx.auto_rung,
                reliability_score: cand.reliability_score(),
                full_context: ctx.full_context,
                max_tokens: if ctx.full_context { crate::candidates::max_tokens_ab(ctx.attempts) } else { 1536 },
                model_hash: hash.clone(),
                live_duration: live_dur,
                close_early: false,
                backlog_tier: self.backlog_tier_of(&cand.miner, ctx.now),
                eff_rate,
                safe_max_v: crate::candidates::adaptive_target_gn(eff_rate, duration as i64, escrow, 2.05e-8, ctx.target_gn) * 2e-8,
            };
            if let Some(d) = self.prepare_session(st, ctx, req) {
                return Some(d);
            }
            st.log("INFO", "spend: offer recheck abort (no attempt counted) — next candidate", ctx.now);
        }
        None
    }

    /// Pre-attempt fresh-fee recheck + counted attempt (master
    /// run_spend_session). Registry claim is held by the caller;
    /// released here on both abort and completion. Returns Some only
    /// when an attempt was counted.
    fn prepare_session(&self, st: &AgentState, ctx: &SpendCtx, mut req: SessionRequest) -> Option<SessionRequest> {
        let g_owned = self.agent_guards(&st.cfg, ctx.sdk_path);
        let g = &g_owned;
        // Capacity re-read before open (Kriptolia, #93): fresh
        // flopscan miner read bypassing the 30s gate cache —
        // zero-capacity / swamped / overbooked state can change
        // between candidate scan and open. Abort counts no
        // attempt; fetch failure stays fail-open (probe +
        // live-offer already gated). Also settle-rate-aware
        // sizing: planned turns capped to what the pallet cap
        // rate can settle inside the channel; <2 turns skips.
        if !self.cfg.staging {
            let fresh = self.transport
                .get(&format!("https://testnet.flopscan.io/api/miners/{}", req.miner), 15)
                .and_then(|r| if r.status == 200 || r.status == 0 { r.json() } else { None });
            if fresh.is_none() {
                // #106 on-chain capacity fallback: flopscan miner
                // API 503s for hours while fee dips burn. Chain
                // storage is authoritative (rate = flopscan
                // session_cap_rate exact, verified 20 Dec) and
                // gets the SAME fit/turn-cap thresholds below.
                let rpc = reclaim_native::HttpRpc {
                    url: reclaim_native::https_rpc_url(&crate::rpc_pool::current(&self.cfg.rpc_url)),
                    transport: self.transport.as_ref(),
                };
                match reclaim_native::read_miner_capacity(&rpc, &req.miner) {
                    Some(mc) => {
                        let now = now_epoch();
                        st.put("last_capacity_read", &format!(
                            "miner={} cap={} session_rate={} reserved={} live_res={} fits={} source=onchain",
                            req.miner, mc.cap, mc.rate, mc.reserved, mc.live_reservations, mc.fits));
                        st.log("INFO", &format!(
                            "spend: capacity re-read onchain miner {} cap={} rate={} reserved={} live_res={} fits={} target_gn={:.0} duration={}",
                            req.miner, mc.cap, mc.rate, mc.reserved, mc.live_reservations, mc.fits, req.target_gn, req.duration), now);
                        // #111 reserved-share gate; proven high-cap exempt.
                        if !crate::candidates::reserved_share_ok(mc.cap as f64, mc.reserved as f64, req.cap_gflops, req.reliability_score, req.rung.map(|r| r as u8), req.sdk_path) {
                            st.log("INFO", &format!("spend: reserved-share abort miner {} reserved={} cap={} share={:.2} rung={:?} — no attempt counted", req.miner, mc.reserved, mc.cap, mc.reserved as f64 / mc.cap.max(1) as f64, req.rung), now);
                            st.cool_miner(&req.miner, 10.0, now);
                            self.registry.release(&req.miner, &st.cfg.address, now);
                            return None;
                        }
                        if !mc.fits { // #113 no proven-high bypass: fits=false is exact slot saturation (free~0), opening into it burned fee 20 Dec
                            let cool_min = mc.next_lapse_blocks
                                .map(|b| ((b as f64 * 2.0) / 60.0).clamp(2.0, 10.0))
                                .unwrap_or(10.0);
                            st.log("INFO", &format!(
                                "spend: capacity onchain abort miner {} fits={} rate={} need_secs={:?} duration={} next_lapse_blocks={:?} cool_min={:.1} — no attempt counted",
                                req.miner, mc.fits, mc.rate,
                                capacity_need_secs(req.target_gn, mc.rate as f64), req.duration, mc.next_lapse_blocks, cool_min), now);
                            st.cool_miner(&req.miner, cool_min, now);
                            self.registry.release(&req.miner, &st.cfg.address, now);
                            return None;
                        }
                        if req.turns > 1 {
                            if let Some(cap_turns) = settleable_turn_cap(
                                mc.rate as f64, req.duration as i64, &req.model, req.context_tokens)
                            {
                                if cap_turns < if req.full_context { 4 } else { 2 } {
                                    st.log("INFO", &format!(
                                        "spend: settleable sizing skip (onchain) miner {} rate={} cap_turns={} — no attempt counted",
                                        req.miner, mc.rate, cap_turns), now);
                                    st.cool_miner(&req.miner, 10.0, now);
                                    self.registry.release(&req.miner, &st.cfg.address, now);
                                    return None;
                                }
                                if cap_turns < req.turns {
                                    st.log("INFO", &format!(
                                        "spend: settleable sizing (onchain) miner {} turns {}->{} rate={}",
                                        req.miner, req.turns, cap_turns, mc.rate), now);
                                    req.turns = cap_turns;
                                    if req.full_context { req.target_gn = cap_turns as f64 * 1_310_000.0; }
                                    req.prompts.truncate(cap_turns);
                                    if let Some(first) = req.prompts.first() {
                                        req.prompt = first.clone();
                                    }
                                    req.sizing_reason = format!("{} settleable_turn_cap={} session_rate={} source=onchain", req.sizing_reason, cap_turns, mc.rate);
                                }
                            }
                        }
                    }
                    None if req.target_gn >= 10_000_000.0 => {
                        // #103 big-session fail-closed: both flopscan
                        // and on-chain read unavailable; cap_rate
                        // decides whether 15M Gn can settle at all.
                        // Do NOT cool the miner: API/RPC flakiness
                        // is not miner fault (19 Dec lesson).
                        st.log("INFO", &format!(
                            "spend: capacity re-read unavailable (flopscan+onchain) miner {} target_gn={:.0} — big-session fail-closed, no attempt counted",
                            req.miner, req.target_gn), now_epoch());
                        self.registry.release(&req.miner, &st.cfg.address, now_epoch());
                        return None;
                    }
                    None => {}
                }
            }
            if let Some(mj) = fresh {
                let now = now_epoch();
                let cap_read = capacity_of(&mj, now * 1000);
                st.put("last_capacity_read", &format!(
                    "miner={} cap={:.0} session_rate={:.0} zero_share={:.2} open={} paid2h={:.2} committed={:.0} in_flight={:.0}",
                    req.miner, cap_read.miner_cap, cap_read.session_cap_rate,
                    cap_read.zero_cap_share, cap_read.open_count, cap_read.paid_share_2h,
                    cap_read.committed, cap_read.in_flight));
                let blocked = capacity_blocked(&cap_read, mj.get("calibration").is_some());
                // #111 reserved-share (committed x rate / cap)
                if !crate::candidates::reserved_share_ok(cap_read.miner_cap, cap_read.committed * cap_read.session_cap_rate, req.cap_gflops, req.reliability_score, req.rung.map(|r| r as u8), req.sdk_path) {
                    st.log("INFO", &format!("spend: reserved-share abort (flopscan) miner {} committed={:.0} rate={:.0} cap={:.0} — no attempt counted", req.miner, cap_read.committed, cap_read.session_cap_rate, cap_read.miner_cap), now);
                    st.cool_miner(&req.miner, 10.0, now);
                    self.registry.release(&req.miner, &st.cfg.address, now);
                    return None;
                }
                let gate = miner_gate(g, Some(&mj), now * 1000);
                if blocked.is_some() || gate != MinerGate::Ok {
                    let why = blocked.unwrap_or("flopscan gate re-read");
                    st.log("INFO", &format!(
                        "spend: capacity re-read abort miner {} ({}) session_rate={:.0} zero_share={:.2} open={} paid2h={:.2} — no attempt counted",
                        req.miner, why, cap_read.session_cap_rate, cap_read.zero_cap_share,
                        cap_read.open_count, cap_read.paid_share_2h), now);
                    st.cool_miner(&req.miner, 10.0, now);
                    self.registry.release(&req.miner, &st.cfg.address, now);
                    return None;
                }
                // #99 duration fit: need=ceil(target/rate) must
                // be <=75% of channel (#103); fail-open unknown rate.
                let need = capacity_need_secs(req.target_gn, cap_read.session_cap_rate);
                let free_cap = cap_read.miner_cap - cap_read.committed * cap_read.session_cap_rate;
                st.log("INFO", &format!(
                    "spend: capacity fit miner {} need_secs={:?} duration={} rate={:.0} free_cap={:.0} target_gn={:.0}",
                    req.miner, need, req.duration, cap_read.session_cap_rate, free_cap, req.target_gn), now);
                // #145 exact saturation: reserved>=cap means bridge
                // capacity pre-open will reject fully_reserved;
                // abort+cool here instead of wasting a wrapper cycle
                // and re-picking the same miner (31 Dec loop).
                // #146c bridge fits=false when free_cap < rate
                // (reserved 654942 cap 654965 rate 19263 live):
                // abort+cool pre-dispatch, zero burn.
                if cap_read.miner_cap > 0.0 && cap_read.session_cap_rate > 0.0 && free_cap < cap_read.session_cap_rate {
                    st.log("INFO", &format!("spend: capacity saturated abort miner {} free_cap={:.0} — cool 10m, no attempt counted", req.miner, free_cap), now);
                    st.cool_miner(&req.miner, 10.0, now);
                    self.registry.release(&req.miner, &st.cfg.address, now);
                    return None;
                }
                // #110 fit-abort removed: settleable scaling below salvages >=4t, else skips
                if req.turns > 1 {
                    if let Some(cap_turns) = settleable_turn_cap(
                        cap_read.session_cap_rate, req.duration as i64, &req.model, req.context_tokens)
                    {
                        let quick240 = (cap_read.session_cap_rate * 240.0
                            / gn_per_turn_est(&req.model, req.context_tokens)).floor() as usize;
                        if cap_turns < if req.full_context { 4 } else { 2 } {
                            st.log("INFO", &format!(
                                "spend: settleable sizing skip miner {} session_rate={:.0} duration={} cap_turns={} quick240_turns={} — expected Gn cannot settle, no attempt counted",
                                req.miner, cap_read.session_cap_rate, req.duration, cap_turns, quick240), now);
                            st.cool_miner(&req.miner, 10.0, now);
                            self.registry.release(&req.miner, &st.cfg.address, now);
                            return None;
                        }
                        if cap_turns < req.turns {
                            st.log("INFO", &format!(
                                "spend: settleable sizing miner {} turns {}->{} session_rate={:.0} duration={} quick240_turns={} (pallet cap rate x blocks)",
                                req.miner, req.turns, cap_turns, cap_read.session_cap_rate, req.duration, quick240), now);
                            req.turns = cap_turns;
                            if req.full_context { req.target_gn = cap_turns as f64 * 1_310_000.0; }
                            // Prompts truncate WITH turns: the
                            // bridge requires exactly TURNS prompts
                            // (old code truncated turns only and
                            // the bridge rejected the session).
                            req.prompts.truncate(cap_turns);
                            if let Some(first) = req.prompts.first() {
                                req.prompt = first.clone();
                            }
                            req.sizing_reason = format!("{} settleable_turn_cap={} session_rate={:.0}", req.sizing_reason, cap_turns, cap_read.session_cap_rate);
                        }
                    }
                }
            }
        }
        // #111 exact live-offer re-verify before wrapper: fresh
        // HTTP terms must still match validated duration/escrow;
        // raced/expired offers abort no-count + fleet cool.
        if !self.cfg.staging && req.via == "offer" && !req.model_hash.is_empty() {
            match self.live_offer_http(&req.miner, &req.model_hash, ctx.low, req.turns, false) {
                Some((live_min, live_dur, _)) if live_min <= req.escrow + 1e-9
                    && live_dur >= req.duration as i64
                    && (req.live_duration <= 0 || live_dur == req.live_duration) => {}
                other => {
                    st.log("INFO", &format!("spend: exact live-offer re-verify abort miner {} validated_dur={} now={:?} escrow={:.6} — no attempt counted, fleet cool 10m", req.miner, req.live_duration, other, req.escrow), now_epoch());
                    st.cool_miner(&req.miner, 10.0, now_epoch());
                    self.registry.release(&req.miner, &st.cfg.address, now_epoch());
                    return None;
                }
            }
        }
        let recheck_diag = self.fee_recheck_diagnosed(now_epoch(), g.fee_max);
        let recheck = recheck_diag.clone().ok();
        // Fail-closed recheck (15 Dec race fixes): a missing fresh fee
        // or missing/stale multiplier aborts BEFORE the attempt is
        // counted, on every path. Low-balance also gets the ceiling
        // recheck it previously lacked; funded no longer proceeds when
        // the recheck source is down.
        let mult_now = self.fee_multiplier(now_epoch());
        // Spacing / fee-loss rechecked at count time (mult may have
        // crossed 85x since spend_plan): abort counts nothing.
        let spacing_abort = high_mult_spacing_wait(
            mult_now, st.last_counted_attempt_at(), now_epoch()).is_some()
            || fee_loss_budget_exhausted_above_floor(
                st.nonsettled_fee_today(now_epoch()),
                Some(ctx.balance),
                if ctx.sdk_path { Some(10.0) } else { None }, // #118
                mult_now,
                ctx.parallel_proven,
            );
        // Recheck reserve recomputed at current multiplier in
        // every mode: parked escrow => post-spend free must
        // still cover one reclaim (conservative mult).
        let recheck_reserve = crate::guards::spend_reserve(
            ctx.reserve,
            st.known_channels().len(),
            mult_now,
        );
        let abort = spacing_abort || if ctx.low {
            low_recheck_abort(g, recheck.as_ref().map(|r| r.fee), req.escrow, ctx.balance, recheck_reserve)
                || ceiling_refuse_path(g, mult_now, false)
        } else {
            match &recheck {
                None => true,
                Some(r) => {
                    fee_too_high_shape(g, req.escrow, Some(r.fee), if req.full_context { Some(escalation::tariff_escrow_floor(req.target_gn, 0.0)) } else if req.turns >= 2 { Some(0.5) } else { None })
                        || ceiling_refuse_path_canary(g, mult_now, ctx.sdk_path, ctx.fee_canary)
                        || (ctx.probe && st.probe_nonsettled_fee_today(now_epoch()) >= PROBE_FEE_LOSS_SUBCAP)
                        || (ctx.probe && st.probe_attempts_today(now_epoch()) >= PROBE_MAX_ATTEMPTS_DAY)
                        || (ctx.probe && !crate::guards::probe_escrow_ok(ctx.balance, r.fee, req.escrow))
                        || ctx.balance - req.escrow - r.fee
                            < funded_reserve(g, ctx.balance, mult_now).max(recheck_reserve)
                }
            }
        };
        if abort {
            self.registry.release(&req.miner, &st.cfg.address, now_epoch());
            // Exact refusal label: AboveCap{fee,mult} vs Stale.
            let why = if spacing_abort {
                format!(
                    "high-mult spacing/fee-loss budget (mult={} nonsettled_fee_today={:.6})",
                    mult_now.map(|m| format!("{:.2}x", m)).unwrap_or_else(|| "unknown".into()),
                    st.nonsettled_fee_today(now_epoch())
                )
            } else { match &recheck_diag {
                Err(r) => r.label(),
                Ok(r) if r.fee > g.fee_max => fee::FeeRefusal::AboveCap {
                    fee: r.fee,
                    mult: r.mult.or(mult_now),
                }
                .label(),
                Ok(r) => format!(
                    "fresh-fee recheck gate (fee={:.6} mult={})",
                    r.fee,
                    r.mult.or(mult_now)
                        .map(|m| format!("{:.2}x", m))
                        .unwrap_or_else(|| "unknown".into())
                ),
            } };
            st.put(
                "last_spend_decision",
                &format!(
                    "refused: {} {} escrow={:.6}",
                    if ctx.low { "low-balance" } else { "funded" },
                    why,
                    req.escrow
                ),
            );
            st.log("INFO", &format!("spend: recheck abort — {}", why), now_epoch());
            return None;
        }
        if let Some(r) = recheck {
            req.fee_estimate = r.fee;
        }
        self.registry.refresh_claim(&req.miner, &st.cfg.address, now_epoch(), (req.duration as i64 + 1800).max(5400));
        Some(req)
    }

    fn probe(&self, endpoint: &str, model: &str) -> bool {
        if self.cfg.staging {
            return true; // fixture candidates carry no live endpoint
        }
        let url = format!("{}/session/info-proof", endpoint.trim_end_matches('/'));
        let chal = crate::util::urandom_hex(32);
        match self.transport.post_json(&url, &json!({"challenge": chal}), 15) {
            Some(r) => probe_ok(r.json().as_ref(), model),
            None => false,
        }
    }
    /// #111 HTTP live-offer validation: indexer GET
    /// /api/session-offers?miner= returns same signed rows CLI
    /// printed, without a ~300MB Node process per candidate
    /// (host load 20-46, validation minutes -> ~1s). Rows are
    /// filtered to exact miner+modelHash before best-terms pick.
    fn live_offer_http(&self, miner: &str, model_hash: &str, low: bool, min_turns: usize, prefer_flopmesh: bool) -> Option<(f64, i64, i64)> {
        let indexers: [&str; 2] = if prefer_flopmesh {
            ["https://flopmesh.com", "https://mailbox.testnet.flop.network"]
        } else {
            ["https://mailbox.testnet.flop.network", "https://flopmesh.com"]
        };
        for indexer in indexers {
            let url = format!("{}/api/session-offers?miner={}&limit=50", indexer, miner);
            if let Some(v) = self.get_json(&url, 15) {
                let rows: Vec<Value> = crate::candidates::rows_of(&v).into_iter().filter(|o| {
                    let i = o.get("offer").unwrap_or(o);
                    i.get("miner").and_then(|x| x.as_str()) == Some(miner)
                        && i.get("modelHash").and_then(|x| x.as_str()) == Some(model_hash)
                }).collect();
                if let Some(found) = best_live_offer_full(&Value::Array(rows), low, min_turns) {
                    return Some(found);
                }
            }
        }
        None
    }
    fn live_offer_cached(&self, miner: &str, model_hash: &str, low: bool, _escrow_cap: f64, min_turns: usize, prefer_flopmesh: bool) -> Option<(f64, i64, i64)> {
        let key = format!("{}|{}|{}|{}", miner, model_hash, min_turns, low);
        let now = now_epoch();
        if let Ok(c) = self.live_offer_cache.lock() {
            if let Some((ts, v)) = c.get(&key) {
                if now - ts <= 90 {
                    return *v;
                }
            }
        }
        let v = self.live_offer_http(miner, model_hash, low, min_turns, prefer_flopmesh);
        if let Ok(mut c) = self.live_offer_cache.lock() {
            c.retain(|_, (ts, _)| now - *ts <= 300);
            c.insert(key, (now, v));
        }
        v
    }
    fn live_offer_turns(
        &self,
        _st: &AgentState,
        miner: &str,
        model_hash: &str,
        low: bool,
        escrow_cap: f64,
        staging_terms: Option<(f64, i64)>,
        min_turns: usize,
        prefer_flopmesh: bool,
    ) -> Option<(f64, i64, i64)> {
        if model_hash.is_empty() {
            return None;
        }
        if self.cfg.staging {
            return staging_terms.map(|(e, d)| (e, d, 1024));
        }
        self.live_offer_cached(miner, model_hash, low, escrow_cap, min_turns, prefer_flopmesh)
    }

    fn execute_session_batch(&self, st: &AgentState, req: &SessionRequest, now: i64, mult: Option<f64>, batch_size: usize, batch_id: &str) -> Outcome {
        let g_owned = self.agent_guards(&st.cfg, req.sdk_path);
        let g = &g_owned;
        // Wallet/nonce lock BEFORE counting the attempt, held
        // until the bridge proves the channel opened (#96). The
        // old lock started after counting, timed out into
        // proceed-anyway, and dropped 60s after the wrapper
        // marker — before prompt-gen/RPC/open finality — so
        // parallel siblings and reclaim could race the nonce.
        // Fail-closed: lock timeout = no attempt, no burn.
        let wallet_lock = crate::util::FileLock::acquire(
            &st.cfg.state_dir().join("wallet_tx.lock"),
            Duration::from_secs(900),
            1800,
        );
        if wallet_lock.is_none() {
            st.log("WARN", "spend: wallet_tx lock timeout — refusing attempt (no burn, nonce safety)", now);
            self.registry.release(&req.miner, &st.cfg.address, now);
            return Outcome::Preopen;
        }
        let (_attempt_count, attempt_id) = st.begin_attempt_probe(now, &req.label, &req.miner, req.escrow, req.probe);
        st.log(
            "INFO",
            &format!(
                "spend: CONFIRMED {} escrow={:.6} fee_est_incl_tip141={:.6} (fee+0.1 tip estimate, not paid fee) miner={} model={} duration={} via={} open_mode={} sizing={}",
                req.label, req.escrow, req.fee_estimate, req.miner, req.model, req.duration, req.via,
                if req.sdk_path { "sdk" } else if req.turns > 1 { "sdk-multi-cli-guards" } else { "cli49" }, req.sizing_reason
            ),
            now,
        );
        let wrapper = st
            .cfg
            .env
            .get("SETTLED_WRAPPER")
            .cloned()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| st.cfg.base_dir.join("run-settled-session.sh").display().to_string());
        let mut env: BTreeMap<String, String> = BTreeMap::new();
        env.insert("CONFIRM_SPEND".into(), "yes".into());
        // Multi-turn executes via SDK bridge for EVERY agent;
        // funded caps stay separate (FUNDED_SDK + SDK_MAX_MULT):
        // friends/low multi = escrow<=2.5, fee<=1.0, ceiling 48x
        // in bridge (daemon refuses >=49x pre-attempt).
        env.insert(
            "SESSION_OPEN_MODE".into(),
            if req.sdk_path || req.turns > 1 { "sdk".into() } else { "cli".into() },
        );
        env.insert("FUNDED_SDK".into(), if req.sdk_path { "1".into() } else { "0".into() });
        env.insert("SDK_MAX_MULT".into(), if req.sdk_path {
            g.sdk_ceiling_mult_refuse.to_string()
        } else if req.fee_canary { "110".into() } else { "48".into() });
        env.insert("FEE_CANARY".into(), if req.fee_canary && !req.sdk_path { "1".into() } else { "0".into() });
        env.insert("VIA".into(), req.via.clone());
        // #116 bare guards re-enforced in wrapper+bridge:
        // funded-only, escrow<=1.5, balance floor 10, close-early A/B.
        env.insert("BARE_ESCROW_CAP".into(), if req.probe { "1.26".into() } else { "1.5".into() });
        // #131 decided floor: probe 3.0 hard-min, else 10 (bridge fail-closed)
        env.insert("BALANCE_FLOOR_FLOP".into(), if req.probe { "3".into() } else { "10".into() });
        env.insert("CLOSE_EARLY".into(), if req.close_early { "1".into() } else { "0".into() });
        env.insert("FLOP_DIR".into(), st.cfg.base_dir.display().to_string());
        env.insert("AGENT".into(), st.cfg.address.clone());
        env.insert("KEYSTORE".into(), st.cfg.keystore.display().to_string());
        env.insert("PASSWORD_FILE".into(), st.cfg.password_file.display().to_string());
        // #141 FEE_ESTIMATE is total fee+0.1 tip (fee.rs fold-in);
        // OPEN_TIP_FLOP is the exact tip the bridge signs on open.
        env.insert("FEE_ESTIMATE".into(), esc6(req.fee_estimate));
        env.insert("OPEN_TIP_FLOP".into(), fee::OPEN_TIP_FLOP.to_string());
        env.insert("FEE_MAX_FLOP".into(), g.fee_max.to_string());
        env.insert("ESCROW_CAP_FLOP".into(), crate::guards::probe_effective_escrow_cap(g.escrow_cap, req.probe).to_string());
        // Aligned timeout trio (#95): daemon outer = wrapper + 60,
        // wrapper TIMEOUT_SECS = WRAPPER_TIMEOUT_SECS (bridge
        // close-poll budget reads the latter; it was never passed,
        // so bridge assumed 1800/4200 while wrapper enforced its
        // own table). One value: max(1800, duration+600).
        let wrapper_timeout = g.wrapper_timeout_secs.max(req.duration as u64 + 600);
        env.insert("TIMEOUT_SECS".into(), wrapper_timeout.to_string());
        env.insert("WRAPPER_TIMEOUT_SECS".into(), wrapper_timeout.to_string());
        if req.target_gn > 0.0 {
            env.insert("TARGET_GN".into(), format!("{:.0}", req.target_gn));
        }
        env.insert("RPC".into(), req.rpc.clone());
        env.insert("MAX_DURATION".into(), req.duration.to_string());
        env.insert("MAX_TOKENS".into(), req.max_tokens.to_string());
        env.insert("CONTEXT_RESET".into(), if req.full_context { "1".into() } else { "0".into() });
        env.insert("MINER".into(), req.miner.clone());
        env.insert("MODEL".into(), req.model.clone());
        env.insert("ENDPOINT".into(), req.endpoint.clone());
        env.insert("MAX_FLOP".into(), esc6(req.escrow));
        env.insert("PROMPT".into(), if req.full_context { "full-context dossier via PROMPTS_FILE".into() } else { req.prompt.clone() });
        // Multi-turn env-only contract: TURNS/PROMPTS_JSON/
        // PROMPT_GEN/PROMPT_TOPIC never argv/command.txt.
        env.insert("TURNS".into(), req.turns.to_string());
        env.insert("HISTORY_TOKENS".into(), req.context_tokens.to_string());
        if req.turns > 1 {
            // 128 research prompts exceed the 128KiB single-env
            // string limit: pass via mode-600 file, path only in env.
            let prompts_path = st.cfg.state_dir().join(format!("prompts-{}.json", attempt_id));
            let _ = crate::util::atomic_write_str(&prompts_path, &serde_json::to_string(&req.prompts).unwrap_or_else(|_| "[]".into()));
            #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; let _ = std::fs::set_permissions(&prompts_path, std::fs::Permissions::from_mode(0o600)); }
            env.insert("PROMPTS_FILE".into(), prompts_path.display().to_string());
            // Parallel batch: pool prompts only. Prompt-gen
            // initial (up to 60s) delayed opens inside the wallet
            // lock and herded the free API (#96).
            env.insert("PROMPT_GEN".into(), if batch_size > 1 || req.full_context { "0".into() } else { "1".into() }); // full-context dossier pre-generated, prompt-gen never delays offer race (#99)
            env.insert("PROMPT_TOPIC".into(), prompt_pool::PROMPT_TOPICS[req.prompt_idx % prompt_pool::PROMPT_TOPICS.len()].to_string());
        }
        env.insert("SESSION_ATTEMPT_ID".into(), attempt_id.clone());
        // Bridge writes session_opened-<id> after
        // openChannelWithOffer returns (nonce consumed on chain);
        // the wrapper opening marker alone proved nothing (#96).
        let marker = st.cfg.state_dir().join(format!("session_opened-{}", attempt_id));
        let _ = std::fs::remove_file(&marker);
        let wrapper_c = wrapper.clone();
        let env_c = env.clone();
        let base_c = st.cfg.base_dir.clone();
        let timeout_c = wrapper_timeout + 60;
        let handle = std::thread::spawn(move || {
            session::run_with_timeout("bash", &[wrapper_c], &env_c, Some(&base_c), Duration::from_secs(timeout_c))
        });
        {
            let deadline = std::time::Instant::now() + Duration::from_secs(900);
            while !marker.exists() && !handle.is_finished() && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(500));
            }
            if marker.exists() {
                std::thread::sleep(Duration::from_secs(10));
            } else if !handle.is_finished() {
                st.log("WARN", "spend: opened marker not seen in 900s — releasing wallet lock (bridge may be stuck pre-open)", now_epoch());
            }
            drop(wallet_lock);
        }
        let res = handle.join().unwrap_or(session::CommandResult {
            rc: 127, stdout: String::new(), stderr: "wrapper thread panic".into(), timed_out: false,
        });
        let _ = std::fs::remove_file(&marker);
        // proven outcome only; fresh MintFleet read (never pre-session cache)
        self.cache.invalidate(&format!("flopscan-acct:{}", st.cfg.address));
        self.cache.invalidate(&format!("flopscan-vouch:{}", st.cfg.address));
        let mf = self.mintfleet_fresh(&st.cfg.address);
        let mf_v = mf
            .as_ref()
            .and_then(|m| m.get("agentVoucher"))
            .and_then(crate::util::json_f64)
            .and_then(crate::util::nonnegative_amount);
        let balance_after = mf
            .as_ref()
            .and_then(|m| m.get("freeFlop"))
            .and_then(crate::util::json_f64)
            .and_then(crate::util::nonnegative_amount);
        let snap = st.get_json(&format!("spend_snapshot-{}.json", attempt_id)).unwrap_or(json!({}));
        let balance_before = snap.get("balance_before")
            .and_then(crate::util::json_f64)
            .and_then(crate::util::nonnegative_amount);
        // Reject a stale last_session entirely (finished_at <
        // attempt started_at): it is an earlier session's record
        // and its channel/error/cooperative prove nothing here.
        // Batch attribution: NEVER fall back to shared last_session in
        // a parallel batch (sibling record duplicates channel/Gn).
        let last_raw = match st.get_json(&format!("last_session-{}.json", attempt_id)) {
            Some(v) => v,
            None if batch_size <= 1 => st.get_json("last_session.json").unwrap_or(json!({})),
            None => json!({}),
        };
        let last_raw = if last_raw.get("miner").and_then(|v| v.as_str()).map(|m| m != req.miner).unwrap_or(false) {
            st.log("WARN", "spend: last_session miner mismatch rejected (batch attribution guard)", now_epoch());
            json!({})
        } else { last_raw };
        let last = if session::last_session_stale(&snap, &last_raw) {
            st.log("WARN", &format!(
                "spend: stale last_session rejected (finished_at={} < started_at={})",
                last_raw.get("finished_at").and_then(crate::util::json_f64).unwrap_or(0.0),
                snap.get("started_at").and_then(crate::util::json_f64).unwrap_or(0.0),
            ), now_epoch());
            json!({})
        } else {
            last_raw
        };
        // Record the channel for reclaim in Rust too (wrapper
        // recorder failures were silent and stranded escrow).
        let coop_settled = last.get("cooperative").and_then(|v| v.as_bool()).unwrap_or(false)
            && last.get("settle_tx").and_then(|v| v.as_str()).map(|t| !t.is_empty()).unwrap_or(false);
        if coop_settled {
            if let Some(channel) = last.get("channel").and_then(|v| v.as_str()) {
                st.remove_known_channel(channel);
            }
        }
        if let Some(channel) = last.get("channel").and_then(|v| v.as_str()).filter(|_| !coop_settled) {
            match st.upsert_known_channel_full(
                channel,
                &req.miner,
                now,
                Some(req.escrow),
                Some(req.duration as i64),
            ) {
                Ok(true) => st.log("INFO", &format!(
                    "spend: channel {} recorded in known_channels (rust upsert)", channel
                ), now_epoch()),
                Ok(false) => {}
                Err(e) => st.log("ERROR", &format!(
                    "spend: known_channels upsert FAILED for {}: {}", channel, e
                ), now_epoch()),
            }
        }
        // Unknown channel reclaim tracking: any channel-context
        // id in wrapper output is upserted, not only last_session.
        if !coop_settled {
            for cid in session::extract_channel_ids(&format!("{}\n{}", res.stdout, res.stderr)) {
                let _ = st.upsert_known_channel_full(&cid, &req.miner, now, Some(req.escrow), Some(req.duration as i64));
            }
        }
        if res.rc != 0 {
            let tail = session::stderr_tail(
                &format!("{}\n{}", res.stdout, res.stderr), 10, 1500);
            if !tail.trim().is_empty() {
                st.log("WARN", &format!(
                    "spend: wrapper rc={} output tail: {}", res.rc,
                    tail.replace('\n', " | ")
                ), now_epoch());
            }
        }
        st.put("last_escrow_sizing", &req.sizing_reason);
        let mut outcome = session::classify_outcome_batch(&snap, &last, res.rc, mf_v, batch_size);
        let coop_only = batch_size <= 1 && session::coop_only_unproven(&snap, &last, mf_v);
        // Closed/Settling/force-posted with acked work is
        // settlement-pending, not a failure: no breaker, fee-loss,
        // blacklist or ladder demotion while mint/finalize lags
        // (#96; bridge/wrapper propagate the flags).
        let settlement_pending = outcome != Outcome::Settled
            && (last.get("settlement_unknown_closed").and_then(|v| v.as_bool()).unwrap_or(false)
                || last.get("force_posted").and_then(|v| v.as_bool()).unwrap_or(false))
            && last.get("acked_turns").and_then(|v| v.as_f64()).unwrap_or(0.0) > 0.0;
        if coop_only {
            st.log("WARN", "spend: cooperative close without proven voucher delta — outcome Unknown for breaker/sizing (coop-only downgrade)", now_epoch());
            // Mint may lag: pending sizing probe resolves later.
            if let Some(b) = snap.get("mintfleet_vouchers_before")
                .and_then(crate::util::json_f64)
                .and_then(crate::util::nonnegative_amount)
            {
                st.put_json(&format!("escrow_sizing_pending-{}.json", attempt_id), &json!({
                    "escrow": req.escrow,
                    "mintfleet_vouchers_before": b,
                    "ts": now,
                }));
            }
        }
        // Proven zero-cost Unknown (no channel, balance identical)
        // debited nothing: do not count toward pause/demotion/
        // fee-loss (report §4.6). Classified Preopen for ledgers.
        let zero_cost = matches!(outcome, Outcome::Unknown | Outcome::Failed)
            && !settlement_pending
            && ((batch_size > 1
                && last.get("channel").and_then(|v| v.as_str()).unwrap_or("").is_empty()
                && matches!(last.get("error_class").and_then(|v| v.as_str()).unwrap_or(""),
                    "no_live_offer" | "fee_ceiling" | "rpc_429" | "rpc_failed" | "preflight_bridge" | "nonce_used" | "runtime_incompatible" | "genesis_mismatch"))
            || session::zero_cost_unknown(
                last.get("channel").and_then(|v| v.as_str()).unwrap_or(""),
                balance_before,
                balance_after,
            ));
        if zero_cost {
            st.log("INFO", "spend: Unknown with zero cost proven (no channel, balance unchanged) — not counted toward pause/fee-loss", now_epoch());
            outcome = Outcome::Preopen;
        }
        if outcome == Outcome::Settled && self.onboarding_stage(st) == "starter" {
            // First settle graduates onboarding: auto mode by balance
            // from next cycle (starter bootstrap sizing ends).
            st.put("onboarding_stage", "graduated");
            st.log("INFO", "onboarding: starter -> graduated (first settled session)", now);
        }
        if outcome == Outcome::Settled {
            // Sizing sample delta: same-source MintFleet
            // before/after only (never flopscan voucher_units).
            let before = snap.get("mintfleet_vouchers_before")
                .and_then(crate::util::json_f64)
                .and_then(crate::util::nonnegative_amount);
            let delta = match (before, mf_v) {
                (Some(b), Some(v)) if v > b + 1e-6 => Some(v - b),
                _ => None,
            };
            match delta {
                Some(d) if batch_size <= 1 => self.record_sizing_sample(st, req.escrow, d, now),
                Some(_) => {} // parallel: shared delta, batch total only, no per-record sample
                None if batch_size > 1 => {
                    // Parallel: one pending per sibling triple-
                    // counted the shared batch delta in the
                    // resolver (#96). Expected-Gn field suffices.
                }
                None => {
                    // Voucher mint may lag; pending probe resolved
                    // on a later cycle when MintFleet moves. Only
                    // with a known MintFleet before value.
                    if let Some(b) = before {
                        st.put_json(&format!("escrow_sizing_pending-{}.json", attempt_id), &json!({
                            "escrow": req.escrow,
                            "mintfleet_vouchers_before": b,
                            "ts": now,
                        }));
                    }
                }
            }
        }
        let now2 = now_epoch();
        // #125 costly = channel opened or balance debited.
        let costly = !last.get("channel").and_then(|v| v.as_str()).unwrap_or("").is_empty()
            || match (balance_before, balance_after) {
                (Some(b), Some(a)) => b - a > 0.001,
                _ => false,
            };
        if settlement_pending {
            st.log("INFO", "spend: settlement pending (closed/settling/force-posted, acked work) — no breaker/fee-loss/blacklist penalty", now2);
        } else { match outcome {
            Outcome::Settled => {
                let lat = last.get("avg_turn_latency_ms").and_then(|v| v.as_f64());
                st.record_miner_outcome_latency(&req.miner, true, "", lat, now2);
                st.record_miner_outcome_latency(&format!("{}|{}", req.model, req.miner), true, "", lat, now2);
                st.note_outcome(g, outcome, now2, true);
            }
            Outcome::Failed => {
                let ec = last.get("error_class").and_then(|v| v.as_str()).unwrap_or("");
                // #114 exit-124 hangs leave verified_turns null;
                // acked_turns from checkpoint is the proof of work.
                let verified_eff = last.get("verified_turns").and_then(|v| v.as_f64())
                    .or_else(|| last.get("acked_turns").and_then(|v| v.as_f64())).unwrap_or(0.0);
                let stage = failure_stage(ec, verified_eff,
                    last.get("channel").and_then(|v| v.as_str()).unwrap_or(""));
                // >60s engaged reply (255s text turn) is not a
                // blacklist failure for slowness; never-ack counts.
                // #114 verified>=4 unsettled always records: the
                // 16/16 and 8/8 losses recorded nothing, so the
                // same miner/cluster was re-picked same day.
                if counts_toward_blacklist(now2 - now, ec) || verified_eff >= 4.0 {
                    st.record_miner_outcome_latency(&req.miner, false, stage, last.get("avg_turn_latency_ms").and_then(|v| v.as_f64()), now2);
                    st.record_miner_outcome_latency(&format!("{}|{}", req.model, req.miner), false, stage, last.get("avg_turn_latency_ms").and_then(|v| v.as_f64()), now2);
                }
                st.note_outcome_costly(g, outcome, now2, false, costly);
                if verified_eff >= 4.0 {
                    // #114 settle-evidence loss: miner + provider
                    // cluster cooled 24h (v7k2m9x4 cluster lost
                    // 3/3 verified big sessions 20 Dec).
                    st.log("WARN", &format!("spend: miner {} verified {:.0} turns unsettled ({}) — cooling miner+provider {} 24h", req.miner, verified_eff, ec, provider_domain(&req.endpoint)), now2);
                    st.cool_miner(&req.miner, 1440.0, now2);
                    st.cool_domain(&provider_domain(&req.endpoint), 1440.0, now2);
                } else if let Some(ban) = crate::guards::granular_ban_mins(ec) {
                    // #117 granular persisted ban (unclosed60/
                    // brokenDA120/signer30); verified>=4 24h
                    // above still wins for big evidence losses.
                    st.log("WARN", &format!("spend: miner {} granular ban {} {:.0}m (verified {:.0})", req.miner, ec, ban, verified_eff), now2);
                    st.cool_miner(&req.miner, ban, now2);
                    if stage == "settle" {
                        st.cool_domain(&endpoint_domain(&req.endpoint), 360.0, now2);
                    }
                } else if ec == "gpu_busy" {
                    // #112 provider capacity: cool miner 60m +
                    // provider fleet 45m fleet-wide; siblings on
                    // other hosts of same fleet are busy too.
                    st.log("WARN", &format!("spend: miner {} gpu_busy — cooling miner 60m + provider {} 45m fleet-wide", req.miner, provider_domain(&req.endpoint)), now2);
                    st.cool_miner(&req.miner, 60.0, now2);
                    st.cool_domain(&provider_domain(&req.endpoint), 45.0, now2);
                } else if is_never_ack_error(ec) {
                    st.log("WARN", &format!("spend: miner {} never-ack ({}) — cooling 360m + domain 360m", req.miner, ec), now2);
                    st.cool_miner(&req.miner, NEVER_ACK_COOLDOWN_MINS, now2);
                    st.cool_domain(&endpoint_domain(&req.endpoint), 360.0, now2);
                } else {
                    st.cool_miner(&req.miner, g.miner_cool_mins, now2);
                    if stage == "settle" {
                        st.cool_domain(&endpoint_domain(&req.endpoint), 360.0, now2);
                    }
                }
            }
            Outcome::Preopen => {
                let ec = last.get("error_class").and_then(|v| v.as_str()).unwrap_or("");
                if ec == "no_live_offer" || ec == "nonce_used" || ec == "preflight_bridge" {
                    // #145 preflight capacity rejection must cool,
                    // else same saturated miner re-picked every cycle.
                    st.cool_miner(&req.miner, g.preopen_cool_mins, now2);
                }
                // 503 instant cooldown (ugoz, #93): discovery 503
                // cools the miner 30m immediately, no same-round
                // retry (backtest: 4x 503, 1 same-miner retry).
                if ec == "discovery_503" {
                    // #112: discovery infra 503, not miner fault;
                    // cooling shrank supply during indexer outage.
                    // Bridge POST /session/offer fallback (#111)
                    // is the remedy; attempt already refunded.
                    st.log("WARN", &format!("spend: miner {} discovery_503 — no miner cooldown (infra)", req.miner), now2);
                    // No outcome record: 503 may be discovery
                    // infra, not the miner (one 503 record settled).
                }
                // Proven pre-open fee-ceiling refusal (no channel, no
                // tx): the multiplier moved between recheck and open.
                // Refund the counted attempt — 24/day binds real
                // attempts, not ceiling races.
                // All proven pre-open / RPC-failed / channel-empty
                // refusals refund: 24/day binds real attempts only
                // (live 01: 4 Preopen counted, 8 GetBlock-429 Unknown).
                if last.get("channel").and_then(|v| v.as_str()).unwrap_or("").is_empty()
                    && st.refund_attempt_id_spacing(now, Some(&attempt_id), batch_size <= 1)
                {
                    st.log(
                        "INFO",
                        &format!("spend: {} pre-open/RPC refusal proven (no channel) — attempt refunded", if ec.is_empty() { "zero-cost" } else { ec }),
                        now2,
                    );
                }
            }
            Outcome::Unknown => {
                // Unknown counts as a non-settle for the regime
                // breaker (16 Dec audit burn); miner history only
                // when it counts toward blacklist (slow >60s engaged
                // replies exempt, never-ack always counts + 6h cool).
                let ec = last.get("error_class").and_then(|v| v.as_str()).unwrap_or("");
                let verified_eff = last.get("verified_turns").and_then(|v| v.as_f64())
                    .or_else(|| last.get("acked_turns").and_then(|v| v.as_f64())).unwrap_or(0.0);
                let stage = failure_stage(ec, verified_eff,
                    last.get("channel").and_then(|v| v.as_str()).unwrap_or(""));
                if counts_toward_blacklist(now2 - now, ec) || verified_eff >= 4.0 {
                    st.record_miner_outcome_latency(&req.miner, false, stage, last.get("avg_turn_latency_ms").and_then(|v| v.as_f64()), now2);
                    st.record_miner_outcome_latency(&format!("{}|{}", req.model, req.miner), false, stage, last.get("avg_turn_latency_ms").and_then(|v| v.as_f64()), now2);
                }
                st.note_outcome_costly(g, outcome, now2, false, costly);
                if verified_eff >= 4.0 {
                    // #114 settle-evidence loss: miner + provider
                    // cluster cooled 24h (v7k2m9x4 cluster lost
                    // 3/3 verified big sessions 20 Dec).
                    st.log("WARN", &format!("spend: miner {} verified {:.0} turns unsettled ({}) — cooling miner+provider {} 24h", req.miner, verified_eff, ec, provider_domain(&req.endpoint)), now2);
                    st.cool_miner(&req.miner, 1440.0, now2);
                    st.cool_domain(&provider_domain(&req.endpoint), 1440.0, now2);
                } else if let Some(ban) = crate::guards::granular_ban_mins(ec) {
                    // #117 granular persisted ban (unclosed60/
                    // brokenDA120/signer30); verified>=4 24h
                    // above still wins for big evidence losses.
                    st.log("WARN", &format!("spend: miner {} granular ban {} {:.0}m (verified {:.0})", req.miner, ec, ban, verified_eff), now2);
                    st.cool_miner(&req.miner, ban, now2);
                    if stage == "settle" {
                        st.cool_domain(&endpoint_domain(&req.endpoint), 360.0, now2);
                    }
                } else if ec == "gpu_busy" {
                    // #112 provider capacity: cool miner 60m +
                    // provider fleet 45m fleet-wide; siblings on
                    // other hosts of same fleet are busy too.
                    st.log("WARN", &format!("spend: miner {} gpu_busy — cooling miner 60m + provider {} 45m fleet-wide", req.miner, provider_domain(&req.endpoint)), now2);
                    st.cool_miner(&req.miner, 60.0, now2);
                    st.cool_domain(&provider_domain(&req.endpoint), 45.0, now2);
                } else if is_never_ack_error(ec) {
                    st.log("WARN", &format!("spend: miner {} never-ack ({}) — cooling 360m + domain 360m", req.miner, ec), now2);
                    st.cool_miner(&req.miner, NEVER_ACK_COOLDOWN_MINS, now2);
                    st.cool_domain(&endpoint_domain(&req.endpoint), 360.0, now2);
                } else {
                    st.cool_miner(&req.miner, g.miner_cool_mins, now2);
                    if stage == "settle" {
                        st.cool_domain(&endpoint_domain(&req.endpoint), 360.0, now2);
                    }
                }
            }
        } }
        // Auto-ladder update (#95): only sessions that tested a
        // rung move it, on proven outcome only. EMA folds in
        // measured per-turn latencies either way. Parallel batch
        // siblings each apply their own proven outcome; the file
        // write is last-writer-wins per agent (batch is one agent).
        let mut ladder_action = String::new();
        if let Some(rung_tested) = req.rung {
            let ec = last.get("error_class").and_then(|v| v.as_str()).unwrap_or("");
            let verified = last.get("verified_turns").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let acked_t = last.get("acked_turns").and_then(|v| v.as_f64()).unwrap_or(verified);
            let acked_gn = last.get("acked_gn").and_then(|v| v.as_str()).and_then(|x| x.parse::<f64>().ok())
                .or_else(|| last.get("aggregate_gn").and_then(|v| v.as_str()).and_then(|x| x.parse::<f64>().ok()))
                .unwrap_or(0.0);
            let channel = last.get("channel").and_then(|v| v.as_str()).unwrap_or("");
            let ladder = if settlement_pending {
                LadderOutcome::SettledNotClean
            } else {
                classify_ladder_outcome(outcome, ec, verified, acked_t, acked_gn, channel, req.turns, req.wanted_turns, req.target_gn)
            };
            // Serialise ladder load-apply-save across parallel
            // siblings; apply_parallel makes failure demotion and
            // clean streaks deterministic (#96).
            let _esc_lock = crate::util::FileLock::acquire(
                &st.cfg.state_dir().join("escalation.lock"), Duration::from_secs(30), 120);
            let mut esc = load_escalation(st);
            ladder_action = escalation::apply_parallel(&mut esc, ladder, rung_tested, now2);
            if let Some(samples) = last.get("per_turn_latency_ms").and_then(|v| v.as_array()) {
                // One EMA sample per session (mean), not per turn:
                // per-turn alpha made EMA = last session only (#96).
                let secs: Vec<f64> = samples.iter().filter_map(|v| v.as_f64()).map(|ms| ms / 1000.0).collect();
                if !secs.is_empty() {
                    esc.observe_latencies(&[secs.iter().sum::<f64>() / secs.len() as f64]);
                }
            }
            save_escalation(st, &esc);
            st.log("INFO", &format!(
                "escalation: {} (outcome={:?} ladder={} acked={:.0}/{} acked_gn={:.0} target_gn={:.0} ema_latency={:.0}s parallel_unlocked={})",
                ladder_action, outcome, ladder.label(), acked_t, req.turns, acked_gn, req.target_gn,
                esc.ema_latency_secs, esc.parallel_unlocked), now2);
        }
        // #146 canary proof: agent-01 high-min ack/settle
        // unlocks agent-06 high-min (shared root file).
        if st.cfg.num == 1 && req.escrow > 1.6 {
            let acked = last.get("acked_turns").and_then(|v| v.as_f64())
                .or_else(|| last.get("verified_turns").and_then(|v| v.as_f64())).unwrap_or(0.0);
            if acked > 0.0 || matches!(outcome, Outcome::Settled) {
                let _ = std::fs::write(self.cfg.root.join("flop-highmin-proof.json"),
                    format!("{{\"agent\":1,\"acked\":{},\"escrow\":{},\"ts\":{}}}", acked, req.escrow, now2));
                st.log("INFO", &format!("spend: #146 high-min proof acked={:.0} escrow={:.2} — agent-06 unlocked", acked, req.escrow), now2);
            }
        }
        // Fee-loss ledger: Failed/Unknown counted attempts burned
        // (at least) the open fee; Settled bought vouchers and
        // Preopen spent no tx fee, so neither counts.
        if !settlement_pending && matches!(outcome, Outcome::Failed | Outcome::Unknown) {
            st.add_nonsettled_fee_probe(now2, req.fee_estimate, req.probe);
        }
        st.append_session_record(&json!({
            "ts": iso_utc(now2),
            "started_at": now,
            "finished_at": now2,
            "duration_secs": now2 - now,
            "agent": st.cfg.label(),
            "path": req.label,
            "via": req.via,
            "miner": req.miner,
            "endpoint": req.endpoint,
            "endpoint_domain": endpoint_domain(&req.endpoint),
            "failure_stage": if outcome == Outcome::Settled { "settled" } else {
                failure_stage(last.get("error_class").and_then(|v| v.as_str()).unwrap_or(""),
                    last.get("verified_turns").and_then(|v| v.as_f64()).unwrap_or(0.0),
                    last.get("channel").and_then(|v| v.as_str()).unwrap_or("")) },
            "model": req.model,
            "escrow": req.escrow,
            "fee_estimate": req.fee_estimate, // #141 includes 0.1 open tip
            "open_tip_flop": fee::OPEN_TIP_FLOP,
            "mult": mult,
            "sdk_path": req.sdk_path,
            "balance_mode": st.get("balance_mode"),
            "outcome": format!("{:?}", outcome),
            "error_class": last.get("error_class").and_then(|v| v.as_str()).unwrap_or(""),
            "channel": last.get("channel").and_then(|v| v.as_str()).unwrap_or(""),
            "settle_tx": last.get("settle_tx").and_then(|v| v.as_str()).unwrap_or(""),
            "cooperative": last.get("cooperative").cloned().unwrap_or(json!(null)),
            "coop_only_unproven": coop_only,
            "settlement_pending": settlement_pending,
            "zero_cost_unknown": zero_cost,
            "balance_before": balance_before,
            "balance_after": balance_after.or_else(|| last.get("balance_after")
                .and_then(crate::util::json_f64)
                .and_then(crate::util::nonnegative_amount)),
            "mintfleet_vouchers_before": snap.get("mintfleet_vouchers_before")
                .and_then(crate::util::json_f64)
                .and_then(crate::util::nonnegative_amount),
            "mintfleet_vouchers_after": mf_v,
            "nonsettled_fee_today": st.nonsettled_fee_today(now2),
            "probe": req.probe,
            "probe_attempts_today": st.probe_attempts_today(now2),
            "probe_nonsettled_fee_today": st.probe_nonsettled_fee_today(now2),
            "stderr_tail": session::stderr_tail(&res.stderr, 20, 2000),
            "wrapper_exit": res.rc,
            "sizing_reason": req.sizing_reason,
            "attempt_id": attempt_id,
            "turns": req.turns,
            "wanted_turns": req.wanted_turns,
            "single_fallback_reason": req.single_fallback_reason,
            "prompt_idx": req.prompt_idx,
            "verified_turns": last.get("verified_turns").cloned().unwrap_or(json!(null)),
            "aggregate_gn": last.get("aggregate_gn").cloned().unwrap_or(json!(null)),
            "per_turn_gn": last.get("per_turn_gn").cloned().unwrap_or(json!(null)),
            "prompt_sources": last.get("prompt_sources").cloned().unwrap_or(json!(null)),
            "prompt_gen_reasons": last.get("prompt_gen_reasons").cloned().unwrap_or(json!(null)),
            "stopped_reason": last.get("stopped_reason").cloned().unwrap_or(json!(null)),
            "context_tokens": req.context_tokens,
            "rung": req.rung,
            "target_gn": req.target_gn,
            "ladder_action": ladder_action,
            "cap_gflops": req.cap_gflops,
            "per_turn_latency_ms": last.get("per_turn_latency_ms").cloned().unwrap_or(json!(null)),
            // #98 token-sizing evidence: bridge emits these, the
            // record dropped them, so MAX_TOKENS could not be
            // judged from records (keep 1536 until measured).
            "max_tokens": req.max_tokens,
            "backlog_tier": req.backlog_tier,
            "eff_rate": req.eff_rate,
            "safe_max_v": req.safe_max_v,
            "adaptive_target_gn": last.get("adaptive_target_gn").cloned().unwrap_or(json!(null)),
            "chars_per_token": last.get("chars_per_token").cloned().unwrap_or(json!(null)),
            "precision_turn": last.get("precision_turn").cloned().unwrap_or(json!(null)),
            "paced_ms": last.get("paced_ms").cloned().unwrap_or(json!(null)),
            "settle_margin_blocks": last.get("settle_margin_blocks").cloned().unwrap_or(json!(null)),
            "full_context": req.full_context,
            "prompt_tokens_est": req.prompts.iter().map(|p| p.len() / 4).collect::<Vec<_>>(),
            "per_turn_completion_tokens": last.get("per_turn_completion_tokens").cloned().unwrap_or(json!(null)),
            "finish_reason": last.get("finish_reason").cloned().unwrap_or(json!(null)),
            "reliability_score": req.reliability_score,
            "avg_turn_latency_ms": last.get("avg_turn_latency_ms").cloned().unwrap_or(json!(null)),
            "gn_per_turn": match (last.get("aggregate_gn").and_then(|v| v.as_str()).and_then(|x| x.parse::<f64>().ok()),
                last.get("verified_turns").and_then(|v| v.as_f64())) {
                (Some(gn), Some(vt)) if vt > 0.0 => json!(gn / vt), _ => json!(null) },
            "acked_turns": last.get("acked_turns").cloned().unwrap_or(json!(null)),
            "acked_gn": last.get("acked_gn").cloned().unwrap_or(json!(null)),
            "force_posted": last.get("force_posted").cloned().unwrap_or(json!(false)),
            // #114 bridge emits these; record dropped them, so
            // evidence loss was invisible in session records.
            "evidence_status": last.get("evidence_status").cloned().unwrap_or(json!(null)),
            "channel_state": last.get("channel_state").cloned().unwrap_or(json!(null)),
            "batch_id": batch_id,
            "batch_size": batch_size,
            // Parallel attribution: shared snapshot delta is the
            // BATCH total; per-record own delta is unknown (null)
            // in a batch, never triple-counted.
            // Batch total written once only for single sessions;
            // parallel records carry expected own (Gn*2e-8) below,
            // never a duplicated shared delta.
            "voucher_delta_batch": if batch_size <= 1 {
                match (snap.get("mintfleet_vouchers_before").and_then(crate::util::json_f64), mf_v) {
                    (Some(b), Some(a)) => json!(a - b), _ => json!(null) }
            } else { json!(null) },
            // #119 per-attempt vd: batch records carry expected own
            // (aggregate_gn*2e-8) on cooperative settle instead of
            // null, so parallel attribution is never lost; batch
            // snapshot delta stays null (never triple-counted).
            "voucher_delta_own": if batch_size <= 1 {
                match (snap.get("mintfleet_vouchers_before").and_then(crate::util::json_f64), mf_v) {
                    (Some(b), Some(a)) => json!(a - b), _ => json!(null) }
            } else if last.get("cooperative").and_then(|v| v.as_bool()).unwrap_or(false) {
                match last.get("aggregate_gn").and_then(|v| v.as_str()).and_then(|x| x.parse::<f64>().ok()) {
                    Some(gn) => json!(gn * 2e-8), _ => json!(null) }
            } else { json!(null) },
            "voucher_per_million_gn": match (last.get("aggregate_gn").and_then(|v| v.as_str()).and_then(|x| x.parse::<f64>().ok()),
                if batch_size <= 1 { match (snap.get("mintfleet_vouchers_before").and_then(crate::util::json_f64), mf_v) { (Some(b), Some(a)) if a > b => Some(a - b), _ => None } } else { None }) {
                (Some(gn), Some(d)) if gn > 0.0 => json!(d / (gn / 1_000_000.0)), _ => json!(null) },
            // Exact regime-B mint (kvzuobai #3888/#3898, 65/65 settlements):
            // agent_raw = aggregateGn*20_000_000_000 + verified_turns*basePerTurn(1),
            // units 1e-18 => voucher = Gn*2e-8 + turns*1e-18. Miner = 85% of agent.
            "expected_voucher_gn_2e8": last.get("aggregate_gn").and_then(|v| v.as_str()).and_then(|x| x.parse::<f64>().ok()).map(|gn| gn * 2e-8 + last.get("verified_turns").and_then(|v| v.as_f64()).unwrap_or(0.0) * 1e-18),
            "balance_delta_batch": if batch_size <= 1 { match (balance_before, balance_after) {
                (Some(b), Some(a)) => json!(a - b), _ => json!(null) } } else { json!(null) },
        }));
        st.put(
            "last_spend_decision",
            &format!("{} outcome={:?} wrapper_exit={} (attempt counted)", req.label, outcome, res.rc),
        );
        outcome
    }

    fn run_node_bridge(
        &self,
        agent: &AgentConfig,
        script_name: &str,
        args: &[&str],
        timeout_secs: u64,
    ) -> Option<(i32, String)> {
        let script = agent.base_dir.join(script_name);
        if !script.exists() {
            return None;
        }
        let mut argv: Vec<String> = vec![script.display().to_string()];
        argv.extend(args.iter().map(|s| s.to_string()));
        let _permit = self.bridge_permits.acquire();
        let res = session::run_with_timeout(
            "node",
            &argv,
            &BTreeMap::new(),
            Some(&agent.base_dir),
            Duration::from_secs(timeout_secs),
        );
        let tail: Vec<&str> = res.stdout.lines().rev().take(6).collect();
        Some((
            res.rc,
            tail.into_iter().rev().collect::<Vec<_>>().join(" | "),
        ))
    }

    /// Persistent automatic-refund queue summary (16 Dec 2026):
    /// state/reclaim_queue.json per agent, rewritten only on
    /// change. known_channels.json remains the authoritative
    /// queue (survives restarts); this file records the class,
    /// affordable-dip threshold (below-1), current budget cap and
    /// mode so dashboard/operators see exactly why a refund is
    /// waiting. No subsidy ever: each agent pays its own fee.
    fn write_reclaim_queue(&self, st: &AgentState, now: i64) {
        let known = st.known_channels();
        let bal = st.balance();
        let mult = self.fee_multiplier(now);
        let class = match bal {
            Some(b) if b >= 3.0 => "funded",
            Some(b) if b < 1.0 => "below1-dip-queue",
            Some(_) => "below3",
            None => "unknown-balance",
        };
        let (parked_count, parked_total, parked_unknown, earliest_deadline) =
            st.parked_summary();
        let fee_est = mult.map(|m| crate::guards::TIMEOUT_FEE_COEFF * m);
        let budget_cap = bal.map(|b| {
            reclaim_native::budget_cap_parked(
                b,
                mult,
                if parked_unknown && parked_total <= 0.0 {
                    None
                } else {
                    Some(parked_total)
                },
            )
        });
        // Recovery state first-class (#123): state the REAL
        // blocker. Per-channel 50% cap is the binding rule at
        // high mult — fee <= 0.99*free alone does NOT make reclaim
        // affordable (old text lied while submitted=0).
        let escrows: Vec<f64> = known
            .iter()
            .filter(|e| crate::balance_mode::is_parked(e))
            .filter_map(|e| {
                ["escrowFlop", "escrow_flop", "escrow", "locked_flop"]
                    .iter()
                    .find_map(|k| e.get(k).and_then(crate::util::json_f64))
            })
            .collect();
        let largest_escrow = escrows.iter().copied().fold(0.0f64, f64::max);
        let recovery_state = reclaim_native::recovery_state_text(
            parked_count,
            parked_total,
            &escrows,
            bal,
            fee_est,
            mult,
            earliest_deadline.map(crate::util::iso_utc),
        );
        let q = json!({
            "agent": st.cfg.label(),
            "agent_name": st.cfg.display_name(),
            "class": class,
            "balance_flop": bal,
            "known_channels": known.len(),
            "channel_ids": known.iter().filter_map(|e| e.get("id").and_then(|v| v.as_str()).map(|s| s.to_string())).collect::<Vec<_>>(),
            "channels": known.iter().map(|e| json!({
                "id": e.get("id").cloned().unwrap_or(json!(null)),
                "escrow_flop": e.get("escrowFlop").cloned().unwrap_or(json!(null)),
                "opened_at": e.get("opened_at").cloned().unwrap_or(json!(null)),
                "deadline_at": e.get("deadline_at").cloned().unwrap_or(json!(null)),
                "deadline_block": e.get("deadline_block").cloned().unwrap_or(json!(null)),
                "channel_state": e.get("channel_state").cloned().unwrap_or(json!(null)),
                "miner": e.get("miner").cloned().unwrap_or(json!(null)),
            })).collect::<Vec<_>>(),
            "parked_escrow_flop": parked_total,
            "parked_unknown": parked_unknown,
            "earliest_deadline_at": earliest_deadline,
            "earliest_deadline_utc": earliest_deadline.map(crate::util::iso_utc),
            "reclaim_mode": self.reclaim_mode(&st.cfg).label(),
            "fee_multiplier": mult,
            "fee_est_flop": fee_est,
            "budget_cap_flop": budget_cap,
            "fee_vs_balance": match (fee_est, bal) {
                (Some(f), Some(b)) if b > 0.0 => json!(f / b),
                _ => json!(null),
            },
            "mult_needed": crate::guards::reclaim_mult_needed(bal),
            "dip_threshold_mult": bal.filter(|b| *b < 1.0).map(fee::reclaim_threshold),
            "recovery_state": recovery_state,
            "largest_escrow_flop": if largest_escrow > 0.0 { json!(largest_escrow) } else { json!(null) },
            "per_channel_cap_flop": if largest_escrow > 0.0 { json!(0.5 * largest_escrow) } else { json!(null) },
            "dip_first_mult": if largest_escrow > 0.0 { json!(0.5 * largest_escrow / crate::guards::TIMEOUT_FEE_COEFF) } else { json!(null) },
            "auto_submit": "per-cycle known-channel reclaim + hourly scan (every discovered agent); per-channel fee <= 50% of that channel escrow, cumulative fees <= 50% of recovered + balance cap (partial reclaim of passing channels); below-3 extreme-mult deferral",
            "updated_utc": iso_utc(now),
        });
        let _ = crate::util::atomic_write_str_fast_if_changed(
            &st.cfg.state_dir().join("reclaim_queue.json"),
            &serde_json::to_string_pretty(&q).unwrap_or_default(),
        );
    }

    /// Per-agent reclaim execution mode (Phase 3):
    /// state/reclaim_native_mode wins over env FLOP_RECLAIM_MODE,
    /// default node. Read every run: rollout/rollback are flag flips.
    pub fn reclaim_mode(&self, agent: &AgentConfig) -> ReclaimMode {
        let flag = std::fs::read_to_string(agent.state_dir().join("reclaim_native_mode")).ok();
        reclaim_native::resolve_mode(
            flag.as_deref(),
            agent.env.get("FLOP_RECLAIM_MODE").map(|s| s.as_str()),
        )
    }

    /// Shadow stops churning after a spec-pin mismatch: effective
    /// mode becomes Node (bridge still submits on its throttle)
    /// until the daemon restarts with an updated pin.
    pub fn effective_reclaim_mode(&self, agent: &AgentConfig) -> ReclaimMode {
        let mode = self.reclaim_mode(agent);
        if mode == ReclaimMode::Shadow
            && self.reclaim_shadow_disabled.lock().unwrap().contains(&agent.num)
        {
            ReclaimMode::Node
        } else {
            mode
        }
    }

    /// Per-cycle reclaim (master reclaim_check): tracked channels only,
    /// under the known_channels flock. Node mode: Node bridge submits
    /// (unchanged). Shadow: native construct+sign+price, then Node
    /// bridge when node_too (10-min/affordable throttle). Native:
    /// Rust submits; pre-submit error with nothing submitted falls
    /// back to the Node bridge loudly. wallet_tx flock serializes
    /// against CLI session opens for the same account nonce.
    pub fn run_reclaim(&self, agent: &AgentConfig, live: bool) -> String {
        self.run_reclaim_mode(agent, live, true)
    }

    pub fn run_reclaim_mode(&self, agent: &AgentConfig, live: bool, node_too: bool) -> String {
        let st = AgentState::new(agent.clone());
        if st.known_channels().is_empty() {
            return "reclaim: no known channels tracked".into();
        }
        if !live {
            return format!(
                "reclaim: dry-run — {} known channel(s), would run reclaim-timeout.mjs (no tx)",
                st.known_channels().len()
            );
        }
        let _lock = match crate::util::FileLock::acquire(
            &agent.state_dir().join("known_channels.lock"),
            Duration::from_secs(30),
            600,
        ) {
            Some(l) => l,
            None => return "reclaim: known_channels lock timeout — skipping this cycle".into(),
        };
        self.run_reclaim_locked(agent, node_too)
    }

    /// Reclaim body with known_channels flock already held (hourly
    /// scan path shares it). Acquires wallet_tx flock (skip cycle on
    /// timeout: a session open is in flight for this wallet).
    fn run_reclaim_locked(&self, agent: &AgentConfig, node_too: bool) -> String {
        let _wallet = match crate::util::FileLock::acquire(
            &agent.state_dir().join("wallet_tx.lock"),
            Duration::from_secs(30),
            600,
        ) {
            Some(l) => l,
            None => {
                return "reclaim: wallet_tx lock timeout (session open in flight) — skipping"
                    .into()
            }
        };
        // Reclaim deferral: ample balance + mult>70x + young
        // channel => wait for a dip instead of paying ~1.35
        // timeout fees at 100x. Below-3 extreme-mult deferral
        // (17 Dec repo-owner): fee >25% of parked (or parked
        // unknown) at >70x defers instead of burning a small
        // wallet on dispatch-error-prone submits; parked >> fee
        // still proceeds under the relief budget.
        {
            let st = AgentState::new(agent.clone());
            let now = now_epoch();
            let ages: Vec<Option<i64>> = st
                .known_channels()
                .iter()
                .map(|e| {
                    e.get("first_seen_utc")
                        .and_then(|v| v.as_str())
                        .and_then(parse_iso)
                        .map(|seen| now - seen)
                })
                .collect();
            let bal = st.balance();
            let mult = self.fee_multiplier(now);
            if reclaim_defer(bal, mult, &ages) {
                return format!(
                    "reclaim: deferred balance={:.3} mult={:.2}x channel_ages={:?} (submit at <=70x, balance<15, or all ages>12h)",
                    bal.unwrap_or(0.0),
                    mult.unwrap_or(0.0),
                    ages
                );
            }
            let (_, parked_total, parked_unknown, _) = st.parked_summary();
            let parked = if parked_unknown && parked_total <= 0.0 {
                None
            } else {
                Some(parked_total)
            };
            if crate::guards::reclaim_defer_below3(bal, mult, parked) {
                return format!(
                    "reclaim: deferred below-3 extreme mult balance={:.3} mult={:.2}x parked={} (fee_est would exceed 25% of recovered; submit at <=70x or when parked >> fee)",
                    bal.unwrap_or(0.0),
                    mult.unwrap_or(0.0),
                    parked.map(|p| format!("{:.6}", p)).unwrap_or_else(|| "unknown".into())
                );
            }
        }
        let mode = self.effective_reclaim_mode(agent);
        if mode == ReclaimMode::Node {
            return match self.run_node_bridge(agent, "reclaim-timeout.mjs", &["--live"], 180) {
                Some((rc, tail)) => format!("reclaim rc={} {}", rc, tail),
                None => "reclaim: reclaim-timeout.mjs missing — reported only".into(),
            };
        }
        let rpc = reclaim_native::HttpRpc {
            url: reclaim_native::https_rpc_url(&crate::rpc_pool::current(&self.cfg.rpc_url)),
            transport: self.transport.as_ref(),
        };
        let run = reclaim_native::run_reclaim_native(agent, &rpc, mode, 60);
        if mode == ReclaimMode::Shadow
            && run.fallback.as_deref().map(|f| f.contains("spec_pin_mismatch")).unwrap_or(false)
        {
            self.reclaim_shadow_disabled.lock().unwrap().insert(agent.num);
        }
        let mut msg = run.lines.join(" | ");
        if let Some(why) = &run.fallback {
            msg.push_str(&format!(
                " | RECLAIM_NATIVE_FALLBACK reason={why} -> node bridge"
            ));
            match self.run_node_bridge(agent, "reclaim-timeout.mjs", &["--live"], 180) {
                Some((rc, tail)) => msg.push_str(&format!(" | reclaim rc={rc} {tail}")),
                None => msg.push_str(" | reclaim-timeout.mjs missing — reported only"),
            }
        } else if mode == ReclaimMode::Shadow && node_too {
            match self.run_node_bridge(agent, "reclaim-timeout.mjs", &["--live"], 180) {
                Some((rc, tail)) => msg.push_str(&format!(" | reclaim rc={rc} {tail}")),
                None => msg.push_str(" | reclaim-timeout.mjs missing — reported only"),
            }
        }
        msg
    }

    /// Hourly stranded-escrow scan+reclaim for all agents (master
    /// watchdog run_hourly_scan_reclaim): sequential per agent under
    /// that agent's known_channels flock, scan runs even with an empty
    /// known list (stranded-unrecorded case, 30 recent opens), own
    /// non-blocking hourly lock so a shell watchdog and Rust never
    /// double-run. Dry mode reports only — no scan mutation, no tx.
    pub fn hourly_scan_reclaim(&self, live: bool) -> Vec<String> {
        let agent01 = FleetConfig::agent_dir(&self.cfg.root, 1);
        let _hourly = match crate::util::DaemonLock::try_acquire(
            &agent01.join("logs/watchdog-reclaim.lock"),
        ) {
            Some(l) => l,
            None => return vec!["hourly scan/reclaim already running — skipping".into()],
        };
        if live {
            let stamp_path = agent01.join("state/last_hourly_scan");
            let last: i64 = crate::util::read_trim(&stamp_path).parse().unwrap_or(0);
            let now = crate::util::now_epoch();
            let mult = self.fee_multiplier(now);
            if !crate::ops::hourly_scan_due(mult, last, now) {
                return vec![format!(
                    "hourly scan/reclaim skipped: fee mult {:?} >45x, last full scan {}s ago (6h gate, reclaim unaffordable)",
                    mult.map(|m| (m * 10.0).round() / 10.0),
                    now - last
                )];
            }
            let _ = crate::util::atomic_write_str(&stamp_path, &now.to_string());
        }
        let mut out = Vec::new();
        for agent in &self.cfg.agents {
            if !live {
                let st = AgentState::new(agent.clone());
                out.push(format!(
                    "hourly scan/reclaim {} dry-run — {} known channel(s), would scan 30 opens + reclaim (no tx)",
                    agent.label(),
                    st.known_channels().len()
                ));
                continue;
            }
            out.push(format!("hourly scan/reclaim {}", agent.label()));
            let _lock = match crate::util::FileLock::acquire(
                &agent.state_dir().join("known_channels.lock"),
                Duration::from_secs(30),
                600,
            ) {
                Some(l) => l,
                None => {
                    out.push(format!("hourly scan/reclaim {} lock timeout — skipping agent", agent.label()));
                    continue;
                }
            };
            match self.run_node_bridge(agent, "find-channel-by-tx.mjs", &["--scan", "", "30"], 120) {
                Some((rc, tail)) => out.push(format!("{} scan_exit={} {}", agent.label(), rc, tail)),
                None => out.push(format!("{} find-channel-by-tx.mjs missing — scan skipped", agent.label())),
            }
            out.push(format!(
                "{} reclaim: {}",
                agent.label(),
                self.run_reclaim_locked(agent, true)
            ));
        }
        out.push("hourly scan/reclaim done".into());
        out
    }

    /// Per-agent faucet execution mode: state/faucet_native_mode file
    /// wins over env FLOP_FAUCET_MODE, default node. Read every shot so
    /// shadow/canary/fleet rollout and rollback are flag flips, no
    /// daemon restart. A shadow hash mismatch disables shadow for that
    /// agent in-memory (Node keeps sending) until restart.
    pub fn faucet_mode(&self, agent: &AgentConfig) -> faucet::FaucetMode {
        let flag = std::fs::read_to_string(agent.state_dir().join("faucet_native_mode")).ok();
        let mode = faucet::resolve_mode(
            flag.as_deref(),
            agent.env.get("FLOP_FAUCET_MODE").map(|s| s.as_str()),
        );
        if mode == faucet::FaucetMode::Shadow
            && self.shadow_disabled.lock().unwrap().contains(&agent.num)
        {
            return faucet::FaucetMode::Node;
        }
        mode
    }

    /// One faucet shot. Decisions (nonce/egress/pace/bookkeeping) are
    /// the pure machine in faucet.rs; execution is node bridge, shadow
    /// (native sign + hash compare, Node sends), or native Rust
    /// sign+POST/poll (faucet_native.rs) per faucet_mode().
    /// Returns (log line, seconds to sleep before next shot). The
    /// wait honours post_shot backoff (retry-after / spend-missing /
    /// grant pause, pace floor 30s + jitter): the caller previously
    /// slept a fixed 30s, spawning the Node claim bridge far more
    /// often than the faucet's own pacing asked for.
    pub fn faucet_shot(&self, agent: &AgentConfig, now: i64) -> (String, i64) {
        let (msg, wait) = self.faucet_shot_inner(agent, now);
        (format!("{} {}", iso_utc(now), msg), wait)
    }
    fn faucet_shot_inner(&self, agent: &AgentConfig, now: i64) -> (String, i64) {
        let st = AgentState::new(agent.clone());
        if self.cfg.staging || self.cfg.dry_run || self.cfg.no_spend {
            return ("faucet: staging/dry-run — no claim shot".into(), 30);
        }
        // #131 pending grant verification: no fresh claim until
        // verified / proven-not-granted / bounded expiry.
        if let Some(pv) = st.get_json("grant_verify_pending.json") {
            let since = pv.get("since").and_then(crate::util::json_f64).unwrap_or(0.0) as i64;
            let pre = pv.get("pre_balance").and_then(crate::util::json_f64);
            let amount = pv.get("amount_flop").and_then(crate::util::json_f64);
            let mf = self.mintfleet_fresh(&agent.address);
            let free = mf.as_ref().and_then(|m| m.get("freeFlop")).and_then(crate::util::json_f64);
            if faucet::grant_verified(pre, free, amount) {
                st.put("last_grant", &since.to_string());
                let _ = std::fs::remove_file(agent.state_dir().join("grant_verify_pending.json"));
                let _ = std::fs::remove_file(agent.state_dir().join("faucet_claim.json"));
                return ("faucet: pending grant VERIFIED on reconciliation — parking 24h".into(), 300);
            }
            if faucet::grant_verify_expired(since, now) { // #139 expiry unconditional: unreadable balance must not deadlock claims forever
                let _ = std::fs::remove_file(agent.state_dir().join("grant_verify_pending.json"));
                st.log("WARN", "faucet: pending grant expired (1h, no verified delta) — proven-not-granted bound, fresh claim allowed", now);
            } else {
                return (format!("faucet: grant verification pending since {} (free={:?}) — no fresh claim", since, free), 60);
            }
        }
        // Treasury gate + grant priority (16 Dec opt): poll /limits
        // (60s fleet cache); funded:false backs every agent off
        // 5 min instead of firing into an empty treasury. Queued
        // receipt polls still proceed. On a false->true flip the
        // funded pair shoots first (01, +60s 06, +120s the day's
        // priority friend, +600s everyone else); steady-state
        // minimum intervals keep non-priority agents at 30 min so
        // the per-IP 3 grants/day cap is spent on 01/06+1 friend.
        {
            let queued = st
                .get_json("faucet_claim.json")
                .and_then(|v| v.get("status").and_then(|s| s.as_str()).map(|s| s == "queued"))
                .unwrap_or(false);
            if !queued {
                // Per-agent 24h grant cooldown (#84): granted agent
                // must not re-compete for shared 3/IP/day budget.
                let last_grant: i64 = st.get("last_grant").parse().unwrap_or(0);
                if let Some(rem) = faucet::grant_cooldown_remaining(last_grant, now) {
                    return (format!("faucet: per-agent grant cooldown — {}s left, no shot", rem), rem.min(300));
                }
                // Spend-missing park (#120): cannot grant until a
                // session settles (settle clears the flag); do not
                // hammer faucet_busy or hold a priority slot.
                let needs_spend_at: i64 =
                    st.get("faucet_needs_spend").parse().unwrap_or(0);
                if let Some(rem) = faucet::needs_spend_park_remaining(needs_spend_at, now) {
                    return (
                        format!(
                            "faucet: spend-missing park — {}s left or until a settle clears it, no shot",
                            rem
                        ),
                        rem.min(300),
                    );
                }
                // /limits unreadable backoff (300s after 3
                // consecutive failures): failures are not cached,
                // so without this every shot refetched a down
                // endpoint. Queued polls exempt (above).
                let backoff_until: i64 =
                    st.get("faucet_limits_backoff_until").parse().unwrap_or(0);
                if now < backoff_until {
                    let wait = (backoff_until - now).min(300);
                    return (
                        format!("faucet: /limits unreadable backoff — waiting {}s, no shot", wait),
                        wait,
                    );
                }
                let limits = self.cached_json("faucet-limits", 60, faucet::LIMITS_URL, 15);
                let funded = limits.as_ref().and_then(faucet::parse_limits_funded);
                match funded {
                    Some(_) => st.put("faucet_limits_fail_count", "0"),
                    None => {
                        let count: u32 =
                            st.get("faucet_limits_fail_count").parse().unwrap_or(0) + 1;
                        if let Some(backoff) = faucet::limits_unreadable_backoff(count) {
                            st.put("faucet_limits_fail_count", "0");
                            st.put(
                                "faucet_limits_backoff_until",
                                &(now + backoff).to_string(),
                            );
                            return (
                                format!(
                                    "faucet: /limits unreadable {}x consecutive — backing off {}s, no shot",
                                    count, backoff
                                ),
                                backoff,
                            );
                        }
                        st.put("faucet_limits_fail_count", &count.to_string());
                    }
                }
                if let Some(f) = funded {
                    let mut state = self.faucet_funded_state.lock().unwrap();
                    match *state {
                        Some((prev, _)) if prev != f => *state = Some((f, now)),
                        None => *state = Some((f, now)),
                        _ => {}
                    }
                }
                if funded == Some(false) {
                    return (
                        "faucet: treasury funded=false (/limits) — backing off 300s, no shot".into(),
                        300,
                    );
                }
                let day = now.div_euclid(86_400);
                // Priority slots go to ELIGIBLE agents only (#101):
                // an agent in 24h grant cooldown or parked
                // (faucet_blocked_until) cannot claim, so counting
                // it in the 3 priority slots starved eligible
                // friends at 1800s pacing while the slot sat idle
                // (19 Dec: rotating slot was agent-08 in cooldown,
                // agent-01 also cooldown, 07/10 paced 30 min).
                let all_nums: Vec<u32> = self
                    .cfg
                    .agents
                    .iter()
                    .filter(|a| {
                        let s = AgentState::new((*a).clone());
                        let last_grant: i64 = s.get("last_grant").parse().unwrap_or(0);
                        let blocked_until: i64 =
                            s.get("faucet_blocked_until").parse().unwrap_or(0);
                        let needs_spend_at: i64 =
                            s.get("faucet_needs_spend").parse().unwrap_or(0);
                        faucet::grant_cooldown_remaining(last_grant, now).is_none()
                            && blocked_until <= now
                            // #127b: spend-missing flag excludes from
                            // priority until a settle clears it (park
                            // expiry alone let agent-10, spend-missing
                            // since 22 Dec, hold the rotating slot).
                            && needs_spend_at <= 0
                    })
                    .map(|a| a.num)
                    .collect();
                let approved_nums: Vec<u32> = self
                    .cfg
                    .agents
                    .iter()
                    .filter(|a| a.funded_sdk_approved)
                    .map(|a| a.num)
                    .collect();
                let flip_age = {
                    let state = self.faucet_funded_state.lock().unwrap();
                    match *state {
                        Some((true, since)) => Some(now - since),
                        _ => None,
                    }
                };
                let flip_delay = match faucet::faucet_priority_rank(
                    agent.num, day, &approved_nums, &all_nums,
                ) {
                    Some(0) => 0,
                    Some(1) => 60,
                    Some(_) => 120,
                    None => 180, // #139 was 600
                };
                if let Some(age) = flip_age {
                    if age < flip_delay {
                        return (
                            format!(
                                "faucet: funded flip stagger — priority agents first, waiting {}s",
                                (flip_delay - age).min(300)
                            ),
                            (flip_delay - age).min(300),
                        );
                    }
                }
                let min_interval = faucet::faucet_min_interval_secs(agent.num, day, &approved_nums, &all_nums);
                let last_shot: i64 = st.get("last_faucet_shot_at").parse().unwrap_or(0);
                if last_shot > 0 && now - last_shot < min_interval {
                    let wait = (min_interval - (now - last_shot)).min(300);
                    return (
                        format!(
                            "faucet: priority pacing min_interval={}s priority={} — waiting {}s",
                            min_interval,
                            faucet::faucet_priority(agent.num, day, &approved_nums, &all_nums),
                            wait
                        ),
                        wait,
                    );
                }
            }
        }
        // Permit before decide(): nonce/egress decisions must be made
        // with a bridge slot held, never queued stale behind others.
        let permit = self.bridge_permits.acquire();
        let claim = st
            .get_json("faucet_claim.json")
            .and_then(|v| faucet::ClaimState::from_json(&v));
        let egress = faucet::EgressState {
            sticky_key: st.get("faucet_egress_key"),
            direct_blocked_until: st.get("faucet_direct_blocked_until").parse().unwrap_or(0),
            blocked_until: st.get("faucet_blocked_until").parse().unwrap_or(0),
        };
        let proxies = read_proxies(&agent.base_dir.join("proxies.txt"));
        let cooldowns = self.proxy_cooldowns();
        let proxy_available =
            faucet::choose_proxy(&proxies, &cooldowns, now, crate::util::rand_below(1024)).is_some();
        let prev_nonce: Option<i64> = st.get("last_faucet_nonce").parse().ok();
        let fresh = faucet::next_nonce(crate::util::now_ms(), prev_nonce);
        let action = faucet::decide(
            claim.as_ref(),
            &egress,
            &|key| cooldowns.get(key).map(|u| *u > now).unwrap_or(false),
            proxy_available,
            &fresh.to_string(),
            now,
        );
        let (mode, nonce, egress_key) = match action {
            faucet::FaucetAction::Wait { secs, why } => {
                return (format!("faucet: wait {}s ({})", secs, why), secs);
            }
            faucet::FaucetAction::PollReceipt { egress } => ("status", String::new(), egress),
            faucet::FaucetAction::Submit { nonce, egress, reuse } => {
                if !reuse {
                    // persist nonce BEFORE the POST (bridge also persists claim row)
                    st.put("last_faucet_nonce", &nonce);
                }
                ("submit", nonce, egress)
            }
        };
        st.put("last_faucet_shot_at", &now.to_string());
        // resolve egress to a proxy line (never logged with credentials)
        let mut proxy_line: Option<String> = None;
        let mut via = "direct".to_string();
        if egress_key == "proxy-random" {
            proxy_line = faucet::choose_proxy(&proxies, &cooldowns, now, crate::util::rand_below(1024));
            if let Some(p) = &proxy_line {
                via = format!("proxy {}", faucet::proxy_key(p));
                st.put("faucet_egress_key", faucet::proxy_key(p));
            }
        } else if egress_key != "direct" {
            proxy_line = proxies
                .iter()
                .find(|p| faucet::proxy_key(p) == egress_key)
                .cloned();
            if proxy_line.is_none() {
                return (format!("faucet: sticky proxy {} not in list — waiting", egress_key), 30);
            }
            via = format!("proxy {}", egress_key);
            st.put("faucet_egress_key", &egress_key);
        } else {
            st.put("faucet_egress_key", "direct");
        }
        let fmode = self.faucet_mode(agent);
        let mut note = String::new();
        let pre_balance = st.balance();
        // Native first when flagged; pre-POST failure falls back to the
        // Node bridge for this same shot (same nonce/egress). Shadow
        // signs natively, then Node sends and hashes are compared.
        let mut native_outcome: Option<faucet::Outcome> = None;
        let mut shadow: Option<(String, String, u128)> = None;
        if fmode == faucet::FaucetMode::Native {
            let transport = crate::faucet_native::CurlFaucetTransport {
                proxy: proxy_line.clone(),
            };
            let result = if mode == "status" {
                crate::faucet_native::native_status(agent, &transport)
            } else {
                crate::faucet_native::native_submit(agent, &nonce, &transport)
            };
            match result {
                crate::faucet_native::NativeResult::Done(shot) => {
                    note = shot.note;
                    native_outcome = Some(shot.outcome);
                }
                crate::faucet_native::NativeResult::Fallback(why) => {
                    note = format!("FAUCET_NATIVE_FALLBACK reason={} -> node bridge", why);
                }
            }
        } else if fmode == faucet::FaucetMode::Shadow && mode == "submit" {
            match crate::faucet_native::sign_claim(agent, &agent.address, &nonce) {
                Ok((sig, msg, unlock_ms)) => {
                    let (sh, mh) = crate::faucet_native::shadow_hashes(&sig, &msg);
                    shadow = Some((sh, mh, unlock_ms));
                }
                Err(why) => {
                    note = format!("FAUCET_SHADOW_SIGN_FAILED reason={} (node still sends)", why);
                }
            }
        }
        let outcome = match native_outcome {
            Some(o) => {
                drop(permit);
                o
            }
            None => {
                let pw_raw = std::fs::read_to_string(&agent.password_file).unwrap_or_default();
                let pw = crate::keystore::js_trim(&pw_raw).to_string();
                let mut env: BTreeMap<String, String> = BTreeMap::new();
                env.insert("FLOP_PW".into(), pw);
                if shadow.is_some() {
                    env.insert("FLOP_EMIT_SIG_HASH".into(), "1".into());
                }
                if let Some(p) = &proxy_line {
                    env.insert("HTTPS_PROXY".into(), format!("http://{}", p));
                    env.insert("HTTP_PROXY".into(), format!("http://{}", p));
                }
                let mut args = vec![
                    agent.base_dir.join("claim-async-faucet.mjs").display().to_string(),
                ];
                if mode == "status" {
                    args.push("--status".into());
                } else {
                    args.push("--submit".into());
                    args.push("--nonce".into());
                    args.push(nonce.clone());
                }
                args.push("--keystore".into());
                args.push(agent.keystore.display().to_string());
                args.push("--password-env".into());
                args.push("FLOP_PW".into());
                args.push("--address".into());
                args.push(agent.address.clone());
                let res = session::run_with_timeout(
                    "node",
                    &args,
                    &env,
                    Some(&agent.base_dir),
                    Duration::from_secs(180),
                );
                drop(permit); // grant-verify sleep/curl must not hold a bridge slot
                let parsed: Option<Value> = res
                    .stdout
                    .lines()
                    .rev()
                    .find_map(|l| serde_json::from_str::<Value>(l.trim()).ok());
                let v = match parsed {
                    Some(v) if v.get("status").is_some() || v.get("ok").is_some() => v,
                    _ => {
                        return (
                            format!(
                                "faucet: [async] {} shot [{}] mode={} rc={} no_json — egress kept, pace 30s {}",
                                mode, via, fmode.label(), res.rc, note
                            ),
                            30,
                        );
                    }
                };
                if let Some((want_sig, want_msg, unlock_ms)) = &shadow {
                    let got_sig = v.get("sig_hash").and_then(|x| x.as_str());
                    let got_msg = v.get("msg_hash").and_then(|x| x.as_str());
                    let reason = v.get("reason").and_then(|x| x.as_str()).unwrap_or("");
                    if got_sig == Some(want_sig.as_str()) && got_msg == Some(want_msg.as_str()) {
                        note = format!(
                            "shadow_match=true sig_sha256={} msg_sha256={} unlock_ms={}",
                            crate::util::truncate_chars(&want_sig, 16),
                            crate::util::truncate_chars(&want_msg, 16),
                            unlock_ms
                        );
                    } else if got_sig.is_none()
                        && ["pending", "claim_address_mismatch", "claim_lock_busy",
                            "keystore_address_mismatch", "missing_address"]
                            .contains(&reason)
                    {
                        // Bridge refused before signing: nothing to compare.
                        note = format!("shadow_no_compare reason={} unlock_ms={}", reason, unlock_ms);
                    } else {
                        self.shadow_disabled.lock().unwrap().insert(agent.num);
                        note = format!(
                            "FAUCET_SHADOW_MISMATCH native_sig_sha256={} node_sig_sha256={} — shadow disabled for agent, node keeps sending",
                            crate::util::truncate_chars(&want_sig, 16),
                            got_sig.map(|s| crate::util::truncate_chars(s, 16)).unwrap_or("none")
                        );
                    }
                }
                let opt_str = |k: &str| {
                    v.get(k)
                        .and_then(|x| x.as_str())
                        .filter(|s| !s.is_empty())
                        .map(String::from)
                };
                faucet::Outcome {
                    kind: if v.get("ok").and_then(|x| x.as_bool()) == Some(true) {
                        faucet::ClaimKind::Granted
                    } else if v.get("claim_status").and_then(|x| x.as_str()) == Some("queued") {
                        faucet::ClaimKind::Queued
                    } else if v.get("claim_status").and_then(|x| x.as_str()) == Some("refused") {
                        faucet::ClaimKind::Refused
                    } else {
                        faucet::ClaimKind::Unknown
                    },
                    http_status: v.get("status").and_then(crate::util::json_f64).unwrap_or(0.0) as i64,
                    reason: v.get("reason").and_then(|x| x.as_str()).unwrap_or("").into(),
                    reason_code: v
                        .get("reasonCode")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_lowercase(),
                    queue: v.get("queue").and_then(|x| x.as_str()).unwrap_or("").into(),
                    action: v.get("action").and_then(|x| x.as_str()).unwrap_or("").into(),
                    retry_after_secs: v
                        .get("retry_after_seconds")
                        .and_then(crate::util::json_f64)
                        .unwrap_or(30.0) as i64,
                    next_eligible_at: opt_str("next_eligible_at"),
                    next_free_at: opt_str("next_free_at"),
                    reusable: v.get("reusable").and_then(|x| x.as_bool()).unwrap_or(false),
                    receipt: None,
                    amount_flop: v.get("amount_flop").and_then(crate::util::json_f64),
                    tx_hash: None,
                }
            }
        };
        let mut post = faucet::post_shot(&outcome, proxy_line.is_some());
        if post.grant {
            // Verify balance delta before parking (phantom-grant
            // hole). #114: single 5s read lagged a real +10 grant
            // (agent-07 20 Dec) -> no park, could steal next IP
            // slot / double-claim. Retry reads ~65s total.
            let mut verified = false;
            for wait in [5u64, 15, 20, 25] {
                std::thread::sleep(Duration::from_secs(wait));
                let mf = self.mintfleet_fresh(&agent.address);
                let free = mf
                    .as_ref()
                    .and_then(|m| m.get("freeFlop"))
                    .and_then(crate::util::json_f64);
                if faucet::grant_verified(pre_balance, free, outcome.amount_flop) {
                    verified = true;
                    break;
                }
            }
            if !verified {
                // #131 persist pending verification; keep claim +
                // sticky egress; no fresh claim until resolved.
                st.put_json("grant_verify_pending.json", &json!({
                    "since": now, "pre_balance": pre_balance,
                    "amount_flop": outcome.amount_flop, "via": via,
                }));
                return (format!("faucet: GRANT UNVERIFIED via [{}] — pending verification persisted, no fresh claim", via), 60);
            }
            st.put("last_grant", &now.to_string());
            let _ = std::fs::remove_file(agent.state_dir().join("faucet_claim.json"));
        }
        if post.release_sticky {
            st.del("faucet_egress_key");
        }
        if let Some(cd) = post.cool_egress_secs {
            if let Some(p) = &proxy_line {
                self.cool_proxy(faucet::proxy_key(p), now + cd, &format!("429_{}", outcome.reason_code));
            }
        }
        if let Some(cd) = post.block_direct_secs {
            st.put("faucet_direct_blocked_until", &(now + cd).to_string());
        }
        if let Some(delta) = post.blocked_until_delta {
            st.put("faucet_blocked_until", &(now + delta).to_string());
        }
        if post.ip_daily_budget {
            // Park same nonce + same egress until an IP-budget slot
            // frees (3/day/IP, 20/day/range). Never rotate proxies
            // to evade the cap; sticky egress was kept by post_shot.
            let park = faucet::ip_budget_park_secs(&outcome, now);
            st.put("faucet_blocked_until", &(now + park).to_string());
            note = format!("{} ip_daily_budget park={}s same-nonce same-egress (no rotation)", note, park);
        }
        if post.needs_spend {
            st.put("faucet_needs_spend", &now.to_string());
        }
        // #123 faucet_busy exponential backoff: consecutive busy
        // outcomes double the wait (45s base, 600s cap) instead of
        // retrying every ~35-42s forever; any different outcome
        // (grant/queued/other refusal) resets the streak.
        if faucet::is_faucet_busy(&outcome) {
            let streak: u32 = st.get("faucet_busy_streak").parse().unwrap_or(0) + 1;
            st.put("faucet_busy_streak", &streak.to_string());
            let backoff = faucet::faucet_busy_backoff_secs(streak, outcome.retry_after_secs);
            if backoff > post.wait_secs {
                post.wait_secs = backoff;
            }
            note = format!("{} faucet_busy streak={} backoff={}s", note, streak, post.wait_secs);
        } else {
            st.put("faucet_busy_streak", "0");
        }
        post.wait_secs = faucet::pace_secs(post.wait_secs, crate::util::rand_below(11) as i64);
        st.put("faucet_loop_active", &now.to_string());
        st.put(
            "last_faucet_result",
            &format!(
                "{} status={} reason={} via {} mode={}",
                mode, outcome.http_status, outcome.reason_code, via, fmode.label()
            ),
        );
        (
            format!(
                "faucet: [async] {} shot [{}] mode={} ok={} status={} reason={} reusable={} wait={}s {}",
                mode,
                via,
                fmode.label(),
                outcome.kind == faucet::ClaimKind::Granted,
                outcome.http_status,
                outcome.reason_code,
                outcome.reusable,
                post.wait_secs,
                note
            ),
            post.wait_secs,
        )
    }
    pub fn proxy_cooldowns(&self) -> BTreeMap<String, i64> {
        let mut out = BTreeMap::new();
        if let Ok(text) = std::fs::read_to_string(self.cfg.proxy_cooldown_path()) {
            if let Ok(v) = serde_json::from_str::<Value>(&text) {
                if let Some(obj) = v.as_object() {
                    for (k, val) in obj {
                        let until = val
                            .get("until")
                            .and_then(crate::util::json_f64)
                            .or_else(|| crate::util::json_f64(val))
                            .unwrap_or(0.0) as i64;
                        out.insert(k.clone(), until);
                    }
                }
            }
        }
        out
    }
    pub fn cool_proxy(&self, key: &str, until: i64, reason: &str) {
        let path = self.cfg.proxy_cooldown_path();
        let _lock = crate::util::FileLock::acquire(
            &PathBuf::from(format!("{}.lock", path.display())),
            Duration::from_secs(10),
            120,
        );
        let now = now_epoch();
        let mut d: BTreeMap<String, Value> = self
            .proxy_cooldowns()
            .into_iter()
            .filter(|(_, u)| *u > now)
            .map(|(k, u)| (k, json!({"until": u, "reason": "cooldown"})))
            .collect();
        d.insert(key.to_string(), json!({"until": until, "reason": reason}));
        let _ = crate::util::atomic_write_str(&path, &json!(d).to_string());
    }
}

pub fn read_proxies(path: &std::path::Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .map(|t| {
            t.lines()
                .map(|l| l.trim().trim_end_matches('\r').to_string())
                .filter(|l| !l.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

pub fn curl_engine(cfg: FleetConfig) -> Engine {
    Engine::new(cfg, Arc::new(CurlTransport::default()))
}
pub fn today() -> String {
    date_utc(now_epoch())
}
pub fn iso_now() -> String {
    iso_utc(now_epoch())
}

/// cheapest.json candidate row (master shape; dashboard.py reads
/// miner/model_slug/minEscrow/endpoint).
pub fn candidate_json(c: &Candidate) -> Value {
    json!({
        "miner": c.miner,
        "model_slug": c.model_slug,
        "endpoint": c.endpoint,
        "modelHash": c.model_hash,
        "minEscrow": c.min_escrow,
        "maxDuration": c.max_duration,
        "routable": c.routable,
        "capacityFreeSlots": c.capacity_free_slots,
        "capacityFits": c.capacity_fits,
        "source": c.source,
        "mailboxPresent": c.mailbox_present,
        "mailboxMinEscrow": c.mailbox_min_escrow,
        "settleRate": c.settle_rate,
        "settledCount": c.settled_count,
        "timeoutCount": c.timeout_count,
        "recentPaidAt": c.recent_paid_at,
        "blacklisted": c.blacklisted,
        "active": c.active,
        "chosenEscrowNormal": (c.min_escrow.max(0.6) * 1e6).round() / 1e6,
        "chosenEscrowLow": (c.min_escrow.max(0.5) * 1e6).round() / 1e6,
    })
}

/// Identity CLI cache: fresh only on a confirmed match timestamp
/// within TTL; corrupt/future timestamps re-verify.
///
/// Multi-turn shape resolution (18 Dec 2026, #95): the auto
/// escalation ladder (escalation.rs) is the default for every
/// agent — flag auto/missing/on/invalid all mean the persisted
/// rung. Explicit canaryN/onN (2..128, no 9-16 gap) and off are
/// manual overrides only. The old scaled default (32/64/128
/// turns by balance) survives solely as the low-wallet degrade
/// path, capped at 8 turns, when even rung0 escrow is
/// unaffordable.
pub fn scaled_default_turns(mode: BalanceMode, balance: f64, low: bool, starter: bool) -> usize {
    if starter || low || balance < 0.90 { 32 }
    else if balance < 3.0 { 64 }
    else { match mode { BalanceMode::DipQueue => 32, BalanceMode::Bootstrap => 64, _ => 128 } }
}
/// Legacy explicit-flag view: (turns, canary); auto = (0,false)
/// sentinel (ladder decides), off = (1,false).
pub fn parse_multi_turn_mode(v: &str) -> (usize, bool) {
    match escalation::parse_flag(v) {
        FlagMode::Explicit { turns, canary } => (turns, canary),
        FlagMode::Off => (1, false),
        FlagMode::Auto => (0, false),
    }
}
pub fn is_long_turns(turns: usize) -> bool { turns >= 17 }
/// History trim band for explicit/legacy shapes (auto uses the
/// rung table): 14B 16k short, 24k at 17+, 32k at 24+, 36k at
/// 30+; 32B 12k short, 16k at 17+, 24k at 30+ (the old code
/// pinned every long shape to 24k and every 32B to 12k).
pub fn context_tokens_for_turns(turns: usize, model_slug: &str) -> usize {
    if model_slug.to_lowercase().contains("32b") {
        if turns >= 30 { 24_000 } else if turns >= 17 { 16_000 } else { 12_000 }
    } else if turns >= 30 {
        36_000
    } else if turns >= 24 {
        32_000
    } else if turns >= 17 {
        24_000
    } else {
        16_000
    }
}
pub fn long_context_tokens(turns: usize) -> usize {
    context_tokens_for_turns(turns, "qwen/qwen3-14b")
}
/// Long escrow floor: 1.0 for every path (the old 0.8 low value
/// was rejected by wrapper+bridge, which require >=1.0 long).
pub fn long_escrow(_sdk_path: bool) -> f64 { 1.0 }
/// Explicit long escrow: max(1.0, 2*fee, live_min) capped 2.5 —
/// the 2*fee term keeps fee<=50% escrow satisfiable (the old
/// formula ignored the ratio, so fee>0.5 killed every long).
pub fn long_escrow_for(turns: usize, sdk_path: bool, balance: f64, fee: f64, reserve: f64, live_min: f64) -> f64 {
    let _ = (turns, sdk_path, balance, reserve);
    1.0f64.max(2.0 * fee).max(live_min).min(escalation::AUTO_ESCROW_CAP)
}
/// Long offer gate: 14B primary / 32B opportunistic (params
/// >=14), offer maxTurns>=64, maxDuration>=2400,
/// minEscrow<=1.6, miner capGflopsPerSec>=4000 where known
/// (settleable ceiling cap*3300 blocks).
pub fn long_offer_ok(params_b: f64, offer_max_turns: i64, live_dur: i64, live_min: f64, cap_gflops: Option<f64>) -> bool {
    params_b >= 14.0 && offer_max_turns >= 64 && live_dur >= 2400 && live_min <= 1.6
        && cap_gflops.map(|c| c >= 4000.0).unwrap_or(true)
}
/// Deadline-feasible turn cap for explicit/legacy shapes (auto
/// uses escalation::turns_eff with the latency EMA). Turns 9-16
/// are long-channel shapes now, not a rejected gap.
pub fn deadline_turn_cap(duration_secs: i64, wanted: usize) -> usize {
    if wanted <= 1 { return 1; }
    if wanted > 8 {
        return if duration_secs >= 2400 { wanted.min(128) } else if is_long_turns(wanted) { 1 } else { wanted.min(8) };
    }
    if duration_secs >= 1200 { wanted.min(8) }
    else if duration_secs >= 900 { wanted.min(3) }
    else { wanted.min(2) }
}
/// Effective turns for one signed offer (explicit/legacy):
/// wanted scaled by duration deadline + offer maxTurns
/// (missing/0 maxTurns fails closed to single fallback).
pub fn effective_turns(wanted: usize, duration_secs: i64, offer_max_turns: i64) -> usize {
    if wanted <= 1 { return 1; }
    deadline_turn_cap(duration_secs, wanted)
        .min(if offer_max_turns > 0 { offer_max_turns as usize } else { 1 })
        .max(1)
}
pub fn single_fallback_reason(wanted: usize, effective: usize, offer_max_turns: i64, duration_secs: i64, via: &str) -> String {
    if effective > 1 { return String::new(); }
    if wanted <= 1 { return "explicit_off".into(); }
    if via == "force" { return "force_maxTurns1".into(); }
    if offer_max_turns < 2 { return format!("offer_maxTurns={}", offer_max_turns); }
    if wanted > 8 && duration_secs < 2400 { return format!("long_duration={}<2400", duration_secs); }
    format!("duration={}", duration_secs)
}

/// #97 parallel proof for the fee-loss raise: funded-sdk path
/// + own-run-loop approval + persisted ladder parallel_unlocked
/// (which itself requires rung>=2 and clears on any non-clean,
/// so a relock reverts the budget to base automatically).
pub fn parallel_proven(_engine: &Engine, st: &AgentState, sdk_path: bool) -> bool {
    sdk_path && st.cfg.funded_sdk_approved && load_escalation(st).parallel_unlocked
}

/// Load persisted ladder state; missing/corrupt = rung0 default.
pub fn load_escalation(st: &AgentState) -> escalation::Escalation {
    st.get_json("escalation.json")
        .map(|v| escalation::Escalation::from_json(&v))
        .unwrap_or_default()
}
/// Persist ladder state atomically (fsync path via put_json is
/// telemetry-fast; escalation loss only replays one rung step,
/// it can never double-spend — attempts/balance state is the
/// critical set). Written pretty for operator inspection.
pub fn save_escalation(st: &AgentState, e: &escalation::Escalation) {
    let path = st.cfg.state_dir().join("escalation.json");
    let _ = crate::util::atomic_write_str(
        &path,
        &serde_json::to_string_pretty(&e.to_json()).unwrap_or_default(),
    );
}

/// Classify a finished auto session for the ladder from proven
/// outcome + last_session evidence. Pure; unit-tested.
/// - Settled + clean bar + no TOPLOC/ack-401 = Clean
/// - Settled otherwise = SettledNotClean
/// - Failed/Unknown with verified>0 at settle stage = SettleFail
///   (includes TOPLOC/close-stall classes even at verified=0
///   reporting, and ack_401 with verified>0)
/// - Failed/Unknown, channel opened, verified=0, turn stage
///   = TurnFail
/// - Preopen / never-ack / open-stage / zero-cost = NoChange
pub fn classify_ladder_outcome(
    outcome: Outcome,
    error_class: &str,
    verified_turns: f64,
    acked_turns: f64,
    acked_gn: f64,
    channel: &str,
    effective_turns: usize,
    rung_turns: usize,
    target_gn: f64,
) -> LadderOutcome {
    let evidence_problem = matches!(error_class, "toploc_evidence_missing" | "ack_401");
    match outcome {
        Outcome::Settled => {
            if !evidence_problem
                && escalation::is_clean_rung(acked_turns, effective_turns, rung_turns, acked_gn, target_gn)
            {
                LadderOutcome::Clean
            } else {
                LadderOutcome::SettledNotClean
            }
        }
        Outcome::Preopen => LadderOutcome::NoChange,
        Outcome::Failed | Outcome::Unknown => {
            if crate::guards::is_never_ack_error(error_class) {
                return LadderOutcome::NoChange;
            }
            let stage = failure_stage(error_class, verified_turns, channel);
            if stage == "settle" && (verified_turns > 0.0 || evidence_problem
                || error_class == "coop_close_stalled")
            {
                LadderOutcome::SettleFail
            } else if stage == "turn" && !channel.is_empty() {
                LadderOutcome::TurnFail
            } else {
                LadderOutcome::NoChange
            }
        }
    }
}
pub fn identity_cache_fresh(verified_at: i64, now: i64, ttl_secs: i64) -> bool {
    verified_at > 0 && now >= verified_at && now - verified_at < ttl_secs
}

/// MintFleet mirror fallback: usable only when the mirror is
/// <=300s old and the value is a valid non-negative amount.
/// Older/negative/missing = unknown (None), never zero/stale.
pub fn mintfleet_fallback(value: Option<f64>, updated_at: i64, now: i64) -> Option<f64> {
    if updated_at <= 0 || now - updated_at > 300 {
        return None;
    }
    value.and_then(crate::util::nonnegative_amount)
}

/// CLI balance output: `free <planck>` -> FLOP (master cli_balance).
pub fn parse_cli_balance(stdout: &str) -> Option<f64> {
    let mut it = stdout.split_whitespace();
    while let Some(tok) = it.next() {
        if tok == "free" {
            let raw: f64 = it.next()?.parse().ok()?;
            return crate::util::nonnegative_amount(raw / 1e18);
        }
    }
    None
}

/// Flopscan account balance: balance|free|total, planck if >10000.
pub fn parse_flopscan_balance(d: &Value) -> Option<f64> {
    if d.get("error").is_some() {
        return None;
    }
    let v = d
        .get("balance")
        .or_else(|| d.get("free"))
        .or_else(|| d.get("total"))
        .and_then(crate::util::json_f64)?;
    crate::util::nonnegative_amount(if v > 10_000.0 { v / 1e18 } else { v })
}

/// Flopscan vouchers: (streams, recent, total units). Error body or
/// missing streams+recent = unknown (None), never zero.
pub fn parse_vouchers(d: &Value) -> Option<(usize, usize, f64)> {
    if d.get("error").is_some() {
        return None;
    }
    let streams = d.get("streams").and_then(|v| v.as_array());
    let recent = d.get("recent").and_then(|v| v.as_array());
    if streams.is_none() && recent.is_none() {
        return None;
    }
    let units_of = |e: &Value| -> f64 {
        for k in ["totalUnits", "amount", "units", "value"] {
            if let Some(v) = e.get(k).and_then(crate::util::json_f64) {
                return v;
            }
        }
        0.0
    };
    let (ns, nr) = (streams.map(|a| a.len()).unwrap_or(0), recent.map(|a| a.len()).unwrap_or(0));
    let tot: f64 = if ns > 0 {
        streams.unwrap().iter().map(units_of).sum()
    } else {
        recent.map(|a| a.iter().map(units_of).sum()).unwrap_or(0.0)
    };
    Some((ns, nr, tot / 1e18))
}
pub fn voucher_detail(d: &Value) -> Value {
    let streams: Vec<Value> = d
        .get("streams")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .map(|s| {
                    json!({
                        "instrument": s.get("instrument").cloned().unwrap_or(json!("")),
                        "source": s.get("source").cloned().unwrap_or(json!("")),
                        "mints": s.get("mints").cloned().unwrap_or(json!(0)),
                        "firstBlock": s.get("firstBlock").cloned().unwrap_or(Value::Null),
                        "lastBlock": s.get("lastBlock").cloned().unwrap_or(Value::Null),
                        "totalUnits": s.get("totalUnits").and_then(|v| v.as_str()).unwrap_or("0"),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let recent: Vec<Value> = d
        .get("recent")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .take(5)
                .map(|r| {
                    json!({
                        "blockNumber": r.get("blockNumber").cloned().unwrap_or(Value::Null),
                        "units": r.get("units").and_then(|v| v.as_str()).unwrap_or("0"),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    json!({"streams": streams, "recent": recent})
}

#[cfg(test)]
mod tests {
    #[test]
    fn paid_share_stale_snapshot_fails_open_105() {
        assert!(super::paid_share_blocks(427, 0, 0), "fresh collapse blocks");
        assert!(super::paid_share_blocks(427, 0, 900));
        assert!(!super::paid_share_blocks(427, 0, 901), "stale fails open");
        assert!(!super::paid_share_blocks(427, 0, 15_000));
        assert!(!super::paid_share_blocks(427, 335, 0), "healthy share");
        assert!(!super::paid_share_blocks(49, 0, 0), "small sample");
    }

    use super::*;
    #[test]
    fn identity_cache_rules() {
        assert!(identity_cache_fresh(1000, 1000 + 21_599, 21_600));
        assert!(!identity_cache_fresh(1000, 1000 + 21_600, 21_600));
        assert!(!identity_cache_fresh(0, 1000, 21_600));
        assert!(!identity_cache_fresh(2000, 1000, 21_600), "future ts re-verifies");
    }
    #[test]
    fn balance_parsers() {
        assert_eq!(parse_cli_balance("free 1126703168506379445\n"), Some(1.1267031685063794));
        assert_eq!(parse_cli_balance("nope"), None);
        assert_eq!(
            parse_flopscan_balance(&json!({"balance": "41910000000000000000"})),
            Some(41.91)
        );
        assert_eq!(parse_flopscan_balance(&json!({"free": 0})), Some(0.0));
        assert_eq!(parse_flopscan_balance(&json!({"free": -0.0})), Some(0.0));
        assert_eq!(parse_flopscan_balance(&json!({"free": -5})), None, "negative = unknown");
        assert_eq!(parse_cli_balance("free -100\n"), None);
        assert_eq!(parse_flopscan_balance(&json!({"error": "era-t"})), None);
        assert_eq!(parse_flopscan_balance(&json!({})), None);
        // MintFleet fallback age gate <=300s
        assert_eq!(mintfleet_fallback(Some(1.5), 1000, 1300), Some(1.5));
        assert_eq!(mintfleet_fallback(Some(1.5), 1000, 1301), None, "stale mirror = unknown");
        assert_eq!(mintfleet_fallback(Some(1.5), 0, 1000), None);
        assert_eq!(mintfleet_fallback(Some(-1.5), 1000, 1100), None);
        assert_eq!(mintfleet_fallback(None, 1000, 1100), None);
    }
    #[test]
    fn voucher_parser_unknown_never_zero() {
        let d = json!({"streams":[{"totalUnits":"880000000000000000"},{"totalUnits":"1040000000000000000"}],
                       "recent":[{"units":"5"}]});
        let (ns, nr, u) = parse_vouchers(&d).unwrap();
        assert_eq!((ns, nr), (2, 1));
        assert!((u - 1.92).abs() < 1e-9);
        assert!(parse_vouchers(&json!({"error":"flap"})).is_none());
        assert!(parse_vouchers(&json!({})).is_none());
        let empty = parse_vouchers(&json!({"streams":[],"recent":[]})).unwrap();
        assert_eq!(empty.2, 0.0, "explicit empty is a real zero");
    }
    #[test]
    fn escrow_target_master_rules() {
        let g = crate::config::Guards::default();
        // funded: cap target, chosen max(target, live_min)
        let ctx = SpendCtx { balance: 41.91, fee: 0.44, reserve: 1.2, floor: 0.6,
            ratio_floor: 0.88, target: 2.5, low: false, starter: false, sdk_path: false, escrow_cap: 2.5, regime_ratio: None, measured_value: None, prompt_tokens: 1600.0, attempts: 0, prompt_idx: 0, mult: None, now: 0, parallel: 1, parallel_proven: false, turns: 1, auto_rung: None, target_gn: 0.0, duration_wanted: 0, ema_latency_secs: 90.0, excluded_miners: BTreeSet::new(), excluded_domains: BTreeSet::new(), full_context: false, surge_tier: 0, fee_canary: false, probe: false, funded_sdk_approved: false };
        assert_eq!(ctx.escrow_for(&g, 0.98, 0.98), 2.5);
        // low dip: prefer 0.6 when covered
        let ctx = SpendCtx { balance: 0.85, fee: 0.09, reserve: 0.05, floor: 0.5,
            ratio_floor: 0.5, target: 0.5, low: true, starter: false, sdk_path: false, escrow_cap: 2.5, regime_ratio: None, measured_value: None, prompt_tokens: 1600.0, attempts: 0, prompt_idx: 0, mult: None, now: 0, parallel: 1, parallel_proven: false, turns: 1, auto_rung: None, target_gn: 0.0, duration_wanted: 0, ema_latency_secs: 90.0, excluded_miners: BTreeSet::new(), excluded_domains: BTreeSet::new(), full_context: false, surge_tier: 0, fee_canary: false, probe: false, funded_sdk_approved: false };
        assert_eq!(ctx.escrow_for(&g, 0.5, 0.5), 0.6);
        // low #58: fee 0.27 -> escrow 0.54, affordable at balance 0.90
        let ctx = SpendCtx { balance: 0.90, fee: 0.27, reserve: 0.05, floor: 0.5,
            ratio_floor: 0.54, target: 0.54, low: true, starter: false, sdk_path: false, escrow_cap: 2.5, regime_ratio: None, measured_value: None, prompt_tokens: 1600.0, attempts: 0, prompt_idx: 0, mult: None, now: 0, parallel: 1, parallel_proven: false, turns: 1, auto_rung: None, target_gn: 0.0, duration_wanted: 0, ema_latency_secs: 90.0, excluded_miners: BTreeSet::new(), excluded_domains: BTreeSet::new(), full_context: false, surge_tier: 0, fee_canary: false, probe: false, funded_sdk_approved: false };
        assert!((ctx.escrow_for(&g, 0.5, 0.5) - 0.54).abs() < 1e-9);
        assert!(ctx.affordable(&g, 0.54));
        // live_min above target wins, then affordability decides
        assert_eq!(ctx.escrow_for(&g, 0.5, 0.98), 0.98);
        assert!(!ctx.affordable(&g, 0.98));
    }

    #[test]
    fn multi_turn_mode_and_deadline() {
        assert_eq!(parse_multi_turn_mode("canary2"), (2, true));
        assert_eq!(parse_multi_turn_mode("canary3\n"), (3, true));
        assert_eq!(parse_multi_turn_mode("on2"), (2, false));
        assert_eq!(parse_multi_turn_mode("on8"), (8, false));
        assert_eq!(parse_multi_turn_mode("off"), (1, false));
        // Auto ladder default (#95): missing/on/auto/invalid all
        // resolve to the ladder sentinel, NEVER scaled 128.
        assert_eq!(parse_multi_turn_mode(""), (0, false));
        assert_eq!(parse_multi_turn_mode("on"), (0, false));
        assert_eq!(parse_multi_turn_mode("auto"), (0, false));
        assert_eq!(parse_multi_turn_mode("garbage"), (0, false));
        assert_eq!(parse_multi_turn_mode("CANARY2"), (0, false));
        assert_eq!(parse_multi_turn_mode("canary9"), (9, true), "9-16 gap closed");
        assert_eq!(parse_multi_turn_mode("canary12"), (12, true));
        assert_eq!(parse_multi_turn_mode("canary16"), (16, true));
        assert_eq!(parse_multi_turn_mode("canary17"), (17, true));
        assert_eq!(parse_multi_turn_mode("canary24"), (24, true));
        assert_eq!(parse_multi_turn_mode("canary30"), (30, true));
        assert_eq!(parse_multi_turn_mode("on30"), (30, false));
        assert_eq!(parse_multi_turn_mode("canary48"), (48, true));
        assert_eq!(parse_multi_turn_mode("on128"), (128, false));
        assert_eq!(parse_multi_turn_mode("on129"), (0, false), "invalid -> auto, not 128");
        assert_eq!(parse_multi_turn_mode("canaryLong"), (128, true));
        assert_eq!(parse_multi_turn_mode("onLong"), (128, false));
        assert_eq!(deadline_turn_cap(3600, 128), 128);
        assert_eq!(deadline_turn_cap(3000, 30), 30); assert_eq!(deadline_turn_cap(1200, 30), 1);
        assert_eq!(deadline_turn_cap(3600, 12), 12);
        assert_eq!(deadline_turn_cap(1200, 12), 8);
        // Context bands per shape/model (was 24k all long, 12k all 32B).
        assert_eq!(long_context_tokens(17), 24_000);
        assert_eq!(long_context_tokens(24), 32_000);
        assert_eq!(long_context_tokens(30), 36_000);
        assert_eq!(long_context_tokens(128), 36_000);
        assert_eq!(long_context_tokens(8), 16_000);
        assert_eq!(context_tokens_for_turns(17, "qwen/qwen3-32b-fp8"), 16_000);
        assert_eq!(context_tokens_for_turns(30, "qwen/qwen3-32b-fp8"), 24_000);
        assert_eq!(context_tokens_for_turns(8, "qwen/qwen3-32b-fp8"), 12_000);
        // Long escrow floor 1.0 all paths + fee-ratio term.
        assert_eq!(long_escrow(true), 1.0);
        assert_eq!(long_escrow(false), 1.0, "0.8 rejected by wrapper/bridge");
        assert!(long_offer_ok(14.0, 64, 3600, 1.6, Some(4000.0)));
        assert!(long_offer_ok(32.0, 1024, 3600, 0.49, None), "32B opportunistic, unknown cap allowed");
        assert!(!long_offer_ok(8.0, 1024, 3600, 0.49, Some(5000.0)), "8B not long");
        assert!(!long_offer_ok(14.0, 32, 3600, 0.49, Some(5000.0)), "maxTurns<64");
        assert!(!long_offer_ok(14.0, 1024, 1200, 0.49, Some(5000.0)), "duration<2400");
        assert!(long_offer_ok(14.0, 1024, 2400, 0.49, Some(5000.0)), "2400 duration long ok");
        assert!(!long_offer_ok(14.0, 1024, 3600, 1.7, Some(5000.0)), "minEscrow>1.6");
        assert!(!long_offer_ok(14.0, 1024, 3600, 0.49, Some(3999.0)), "known cap<4000 gated");
        assert_eq!(deadline_turn_cap(1200, 8), 8);
        assert_eq!(deadline_turn_cap(900, 8), 3);
        assert_eq!(deadline_turn_cap(600, 3), 2);
        assert_eq!(deadline_turn_cap(1200, 1), 1);
        assert_eq!(long_escrow_for(128, true, 64.0, 0.32, 1.2, 0.5), 1.0);
        assert_eq!(long_escrow_for(128, false, 3.34, 0.32, 1.2, 0.5), 1.0);
        assert!((long_escrow_for(30, true, 64.0, 0.6, 1.2, 0.5) - 1.2).abs() < 1e-9, "2*fee ratio term");
        assert_eq!(long_escrow_for(128, true, 64.0, 0.32, 1.2, 1.6), 1.6, "live min raises escrow");
        assert_eq!(effective_turns(8, 1200, 1024), 8);
        assert_eq!(effective_turns(8, 900, 1024), 3);
        assert_eq!(effective_turns(4, 1200, 1), 1);
        assert_eq!(effective_turns(12, 3600, 1024), 12);
        assert_eq!(single_fallback_reason(4, 1, 1, 1200, "offer"), "offer_maxTurns=1");
        assert_eq!(single_fallback_reason(4, 1, 1024, 1200, "force"), "force_maxTurns1");
        assert_eq!(single_fallback_reason(8, 8, 1024, 1200, "offer"), "");
    }
    #[test]
    fn ladder_outcome_classification() {
        use LadderOutcome::*;
        // Clean: settled, acked>=80% eff, no evidence problem.
        assert_eq!(classify_ladder_outcome(Outcome::Settled, "opened", 12.0, 12.0, 4_100_000.0, "0x1", 12, 12, 4_000_000.0), Clean);
        // Clean via Gn bar despite fewer turns.
        assert_eq!(classify_ladder_outcome(Outcome::Settled, "opened", 5.0, 5.0, 3_300_000.0, "0x1", 12, 12, 4_000_000.0), Clean);
        // Truncated settle (live canary shape): holds, not clean.
        assert_eq!(classify_ladder_outcome(Outcome::Settled, "opened", 3.0, 3.0, 330_000.0, "0x1", 8, 8, 2_500_000.0), SettledNotClean);
        // TOPLOC/ack401 taints even a full settle.
        // #96: truncated shape (3 of rung-12 turns, low Gn) must
        // not prove the rung even though 3/3 effective acked.
        assert_eq!(classify_ladder_outcome(Outcome::Settled, "opened", 3.0, 3.0, 330_000.0, "0x1", 3, 12, 4_000_000.0), SettledNotClean);
        assert_eq!(classify_ladder_outcome(Outcome::Settled, "ack_401", 12.0, 12.0, 4_100_000.0, "0x1", 12, 12, 4_000_000.0), SettledNotClean);
        // Settle-stage fail with verified work (agent-08 live shape).
        assert_eq!(classify_ladder_outcome(Outcome::Unknown, "toploc_evidence_missing", 7.0, 7.0, 1_614_084.0, "0x1", 8, 8, 2_500_000.0), SettleFail);
        assert_eq!(classify_ladder_outcome(Outcome::Failed, "coop_close_stalled", 5.0, 5.0, 0.0, "0x1", 12, 12, 4_000_000.0), SettleFail);
        assert_eq!(classify_ladder_outcome(Outcome::Unknown, "opened", 5.0, 5.0, 0.0, "0x1", 12, 12, 4_000_000.0), SettleFail, "verified>0 unsettled = settle stage");
        // Turn-stage: opened, zero verified.
        assert_eq!(classify_ladder_outcome(Outcome::Unknown, "opened", 0.0, 0.0, 0.0, "0x1", 12, 12, 4_000_000.0), TurnFail);
        // Never-ack / preopen / open-stage: no move.
        assert_eq!(classify_ladder_outcome(Outcome::Unknown, "ack_timeout", 0.0, 0.0, 0.0, "0x1", 12, 12, 4_000_000.0), NoChange);
        assert_eq!(classify_ladder_outcome(Outcome::Preopen, "no_live_offer", 0.0, 0.0, 0.0, "", 12, 12, 4_000_000.0), NoChange);
        assert_eq!(classify_ladder_outcome(Outcome::Failed, "nonce_used", 0.0, 0.0, 0.0, "", 12, 12, 4_000_000.0), NoChange);
        assert_eq!(classify_ladder_outcome(Outcome::Unknown, "", 0.0, 0.0, 0.0, "", 12, 12, 4_000_000.0), NoChange);
    }
}
