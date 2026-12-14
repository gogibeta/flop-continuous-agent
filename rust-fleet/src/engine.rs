//! Fleet engine: shared fee/mailbox snapshots, per-agent cycle
//! (balance/vouchers -> offers -> spend plan -> reclaim -> status),
//! faucet driver (Node claim bridge), fee-sniper driver, watchdog.
//! Spend/claim execution is gated: staging/dry-run/no-spend never invoke
//! the wrapper or claim bridge for real.
use crate::candidates::*;
use crate::config::{AgentConfig, FleetConfig};
use crate::faucet;
use crate::fee;
use crate::guards::*;
use crate::http::{CurlTransport, SharedCache, Transport};
use crate::registry::Registry;
use crate::session::{self, SessionRequest};
use crate::state::AgentState;
use crate::util::{date_utc, esc6, iso_utc, now_epoch, read_trim};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

pub struct Engine {
    pub cfg: FleetConfig,
    pub transport: Arc<dyn Transport>,
    pub cache: Arc<SharedCache>,
    pub registry: Registry,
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
        }
    }
    fn get_json(&self, url: &str, timeout: u64) -> Option<Value> {
        self.transport.get(url, timeout).and_then(|r| {
            if r.status == 200 || r.status == 0 {
                r.json()
            } else {
                None
            }
        })
    }
    /// One mailbox snapshot fleet-wide: 3 pages x 100 = 300 offers, TTL 60s.
    pub fn mailbox_snapshot(&self) -> Vec<Value> {
        let transport = self.transport.clone();
        let v = self.cache.get_or_fetch("mailbox", Duration::from_secs(60), || {
            let mut rows = Vec::new();
            for offset in [0, 100, 200] {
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
        v.and_then(|v| v.as_array().cloned()).unwrap_or_default()
    }
    pub fn mintfleet(&self, address: &str) -> Option<Value> {
        if address.is_empty() {
            return None;
        }
        let key = format!("mintfleet:{}", address);
        let transport = self.transport.clone();
        let url = format!("https://flop.mintfleet.app/api/lookup?address={}", address);
        self.cache.get_or_fetch(&key, Duration::from_secs(60), || {
            transport.get(&url, 15).and_then(|r| r.json())
        })
    }
    /// Shared fee snapshot: live-pick (models rotate) + agent-01 MintFleet,
    /// TTL 30s single-flight. Falls back to fee-sniper state file.
    pub fn fee_snapshot(&self, now: i64) -> Option<fee::FeeSnapshot> {
        let transport = self.transport.clone();
        let live = self.cache.get_or_fetch("live-pick", Duration::from_secs(30), || {
            for model in ["qwen/qwen3-14b", "qwen/qwen3-8b", "qwen/qwen3-4b"] {
                let url = format!(
                    "https://live.138-201-203-184.sslip.io/pick?model={}&flop=1",
                    model
                );
                if let Some(d) = transport.get(&url, 20).and_then(|r| r.json()) {
                    if d.get("network_open_fee_flop_now").is_some() {
                        return Some(d);
                    }
                }
            }
            None
        });
        let agent01 = self.cfg.agents.first().map(|a| a.address.clone()).unwrap_or_default();
        let mf = self.mintfleet(&agent01);
        let live_age = self.cache.age_secs("live-pick").unwrap_or(999_999);
        let mf_age = self
            .cache
            .age_secs(&format!("mintfleet:{}", agent01))
            .unwrap_or(999_999);
        let fee_state = std::fs::read_to_string(self.cfg.fee_state_path())
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok());
        fee::fresh_fee_recheck(
            fee_state.as_ref(),
            live.as_ref().map(|v| (v, live_age)),
            mf.as_ref().map(|v| (v, mf_age)),
            self.cfg.guards.fee_max,
            now,
        )
        .or_else(|| {
            fee::live_fee_estimate(
                live.as_ref().map(|v| (v, live_age)),
                mf.as_ref().map(|v| (v, mf_age)),
                self.cfg.guards.fee_max,
                180,
                300,
                now,
            )
        })
    }
    pub fn fee_multiplier(&self, now: i64) -> Option<f64> {
        let fee_state = std::fs::read_to_string(self.cfg.fee_state_path())
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok());
        let agent01 = self.cfg.agents.first().map(|a| a.address.clone()).unwrap_or_default();
        let mf = self.mintfleet(&agent01);
        let mf_age = self
            .cache
            .age_secs(&format!("mintfleet:{}", agent01))
            .unwrap_or(999_999);
        fee::fresh_fee_multiplier(fee_state.as_ref(), mf.as_ref().map(|v| (v, mf_age)), now)
    }

    /// Balance/voucher refresh: MintFleet primary in Rust engine (flopscan
    /// fallback), unknown is never zero — failed reads keep last state.
    pub fn refresh_balance(&self, st: &AgentState) {
        if let Some(mf) = self.mintfleet(&st.cfg.address) {
            st.put_json("mintfleet-lookup.json", &mf);
            if let Some(free) = mf.get("freeFlop").and_then(crate::util::json_f64) {
                st.put("balance", &esc6(free));
                st.put("balance_source", "mintfleet");
            }
            if let Some(v) = mf.get("agentVoucher").and_then(crate::util::json_f64) {
                st.put("mintfleet_vouchers", &esc6(v));
                st.put("voucher_units", &esc6(v));
                st.put("voucher_source", "mintfleet");
            }
            if let Some(r) = mf.get("refillUnlocked") {
                st.put(
                    "mintfleet_refill_unlocked",
                    if r.as_bool() == Some(true) { "true" } else { "false" },
                );
            }
            if let Some(n) = mf.get("nextAction").and_then(|v| v.as_str()) {
                st.put("mintfleet_next_action", n);
            }
            return;
        }
        // flopscan fallback
        if !st.cfg.address.is_empty() {
            if let Some(fs) = self.get_json(
                &format!("https://testnet.flopscan.io/api/accounts/{}", st.cfg.address),
                15,
            ) {
                let raw = fs
                    .get("balance")
                    .or_else(|| fs.get("free"))
                    .or_else(|| fs.get("total"))
                    .and_then(crate::util::json_f64);
                if let Some(raw) = raw {
                    st.put("balance", &esc6(raw / 1e18));
                    st.put("balance_source", "flopscan");
                }
            }
        }
    }

    /// One agent cycle. Returns a decision summary line.
    pub fn agent_cycle(&self, agent: &AgentConfig, now: i64) -> String {
        let st = AgentState::new(agent.clone());
        // identity: keystore presence every cycle (cheap check)
        if !agent.keystore.exists() && !self.cfg.staging {
            st.log("ERROR", &format!("identity: keystore MISSING at {}", agent.keystore.display()), now);
        }
        self.refresh_balance(&st);
        let mailbox = self.mailbox_snapshot();
        st.put_json("mailbox-offers.json", &json!({"data": mailbox}));
        let cands = merge_candidates(&mailbox, &[], &BTreeMap::new(), self.cfg.guards.escrow_cap);
        let cheapest: Vec<Value> = cands
            .iter()
            .take(10)
            .map(|c| {
                json!({"miner": c.miner, "model": c.model_slug, "minEscrow": c.min_escrow,
                       "endpoint": c.endpoint, "mailboxPresent": c.mailbox_present})
            })
            .collect();
        st.put_json("cheapest.json", &json!(cheapest));
        let decision = self.spend_plan(&st, &cands, now);
        // reclaim: dry-run reports only; live invokes Node bridge under lock
        if self.cfg.spend_allowed() && !st.known_channels().is_empty() {
            let _ = self.run_reclaim(agent, true);
        }
        st.write_status(now, self.cfg.dry_run || self.cfg.no_spend, &json!(cheapest));
        st.log("INFO", &format!("cycle done: {}", decision), now);
        decision
    }

    /// Spend plan: every guard in master order. Returns decision; executes
    /// at most one session, only when spend_allowed().
    pub fn spend_plan(&self, st: &AgentState, cands: &[Candidate], now: i64) -> String {
        let g = &self.cfg.guards;
        let refuse = |st: &AgentState, why: &str| -> String {
            st.put("last_spend_decision", &format!("refused: {}", why));
            format!("refused: {}", why)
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
        let tracker = st.fail_tracker();
        if tracker.paused(now) {
            st.put("last_spend_decision", "paused: consecutive failures");
            return "paused: consecutive failures".into();
        }
        let attempts = st.attempts(now);
        if attempts.exhausted(g) {
            return refuse(st, &format!("{} attempts today", attempts.count));
        }
        let balance = match st.balance() {
            Some(b) => b,
            None => return refuse(st, "balance unread"),
        };
        let fee_snap = match self.fee_snapshot(now) {
            Some(f) => f,
            None => return refuse(st, "no fresh live fee estimate"),
        };
        let fee = fee_snap.fee;
        let reserve = effective_reserve(g, Some(balance));
        let refill = st.get("mintfleet_refill_unlocked") == "true";
        let low = low_balance_eligible(st.cfg.low_balance_enabled, refill, balance);
        let floor = escrow_floor(g, low);
        let ratio = ratio_floor(g, floor, fee);
        let target = spend_target(g, balance, fee, reserve, ratio, low);
        st.put("fee_estimate", &esc6(fee));
        st.put("low_balance_eligible", if low { "1" } else { "0" });
        st.log(
            "INFO",
            &format!(
                "spend: balance={} reserve={} live_fee~{} source={} escrow_floor={} ratio_floor={:.6} low_balance={} attempts_today={}/{} escrow_cap={} spend_target={:.6}",
                balance, reserve, esc6(fee), fee_snap.source, floor, ratio, low as u8,
                attempts.count, g.max_attempts_per_day, g.escrow_cap, target
            ),
            now,
        );
        if ceiling_refuse(g, self.fee_multiplier(now)) {
            return refuse(st, "fee multiplier >= CLI ceiling");
        }
        // Candidate iteration: at most 8 gated candidates (master offer path)
        let mut sorted: Vec<Candidate> = cands.to_vec();
        if low {
            sort_low(&mut sorted, now);
        } else {
            sort_funded(&mut sorted, now);
        }
        let outcomes = st.miner_outcomes();
        let cooled = st.cooled_miners();
        let mut gated = 0;
        for cand in &sorted {
            if gated >= 8 {
                break;
            }
            if candidate_gate(cand, g.escrow_cap).is_err() {
                continue;
            }
            if miner_blacklisted(g, outcomes.get(&cand.miner), now)
                || miner_cooled(&cooled, &cand.miner, now)
            {
                continue;
            }
            if self.registry.in_use_by_other(&cand.miner, &st.cfg.address, now) {
                continue;
            }
            gated += 1;
            // flopscan miner gate (fail-open on API down)
            let miner_json = self.get_json(
                &format!("https://testnet.flopscan.io/api/miners/{}", cand.miner),
                15,
            );
            if miner_gate(g, miner_json.as_ref(), now * 1000) != MinerGate::Ok {
                st.log("INFO", &format!("spend: miner {} flopscan gate skip", cand.miner), now);
                continue;
            }
            // probe
            if !self.probe(cand) {
                st.cool_miner(&cand.miner, g.probe_cool_mins, now);
                continue;
            }
            // live mailbox offer gate (CLI bridge; fixture mode uses snapshot terms)
            let live = self.live_offer(st, cand, low);
            let (live_min, live_dur) = match live {
                Some(x) => x,
                None => {
                    st.log("INFO", &format!("spend: miner {} no live offer — next", cand.miner), now);
                    continue;
                }
            };
            let escrow = if low {
                low_balance_desired(g, balance, fee, reserve, live_min)
            } else {
                chosen_escrow(target, live_min)
            };
            if fee_too_high(g, escrow, Some(fee))
                || !spend_covered(g, Some(balance), escrow, fee, reserve, floor)
            {
                continue;
            }
            if !self.registry.claim(&cand.miner, &st.cfg.address, now) {
                continue;
            }
            // Pre-attempt fresh-fee recheck before counting the attempt.
            let recheck = self.fee_snapshot(now_epoch());
            // Post-#58: no hard 0.25 low-balance recheck cap; ratio +
            // balance-fit gate instead (low_recheck_abort).
            let abort = if low {
                low_recheck_abort(g, recheck.as_ref().map(|r| r.fee), escrow, balance, reserve)
            } else {
                match &recheck {
                    None => false, // funded proceeds when sniper down
                    Some(r) => {
                        r.fee > g.fee_max
                            || ceiling_refuse(g, self.fee_multiplier(now_epoch()))
                    }
                }
            };
            if abort {
                self.registry.release(&cand.miner, &st.cfg.address, now_epoch());
                st.put("last_spend_decision", "refused: fresh-fee recheck");
                continue;
            }
            let fee_now = recheck.map(|r| r.fee).unwrap_or(fee);
            let req = SessionRequest {
                miner: cand.miner.clone(),
                model: cand.model_slug.clone(),
                endpoint: cand.endpoint.clone(),
                escrow,
                fee_estimate: fee_now,
                duration: session_duration(g, Some(live_dur as f64)),
                via: "offer".into(),
                prompt: PROMPT_POOL[(attempts.count as usize) % PROMPT_POOL.len()].to_string(),
            };
            let outcome = self.execute_session(st, &req, attempts.count, now);
            self.registry.release(&cand.miner, &st.cfg.address, now_epoch());
            return format!("attempt outcome={:?} miner={} escrow={:.6}", outcome, cand.miner, escrow);
        }
        let max_esc = (balance - fee - reserve).max(0.0);
        refuse(
            st,
            &format!(
                "no candidate passed — balance={} fee~{} reserve={} max_affordable_escrow={:.6} floor={} gated_attempts={}",
                balance, esc6(fee), reserve, max_esc, floor, gated
            ),
        )
    }

    fn probe(&self, cand: &Candidate) -> bool {
        if self.cfg.staging {
            return true; // fixture candidates carry no live endpoint
        }
        let url = format!("{}/session/info-proof", cand.endpoint.trim_end_matches('/'));
        let chal = crate::util::urandom_hex(32);
        match self.transport.post_json(&url, &json!({"challenge": chal}), 15) {
            Some(r) => probe_ok(r.json().as_ref(), &cand.model_slug),
            None => false,
        }
    }
    fn live_offer(&self, st: &AgentState, cand: &Candidate, low: bool) -> Option<(f64, i64)> {
        if cand.model_hash.is_empty() {
            return None;
        }
        if self.cfg.staging {
            // snapshot terms are the fixture's live terms
            return if cand.mailbox_present {
                Some((cand.min_escrow, cand.max_duration))
            } else {
                None
            };
        }
        let cli = st
            .cfg
            .env
            .get("CLI")
            .cloned()
            .unwrap_or_else(|| {
                st.cfg
                    .base_dir
                    .join("cli/node_modules/.bin/flop")
                    .display()
                    .to_string()
            });
        let args: Vec<String> = vec![
            "--network".into(),
            "testnet".into(),
            "--rpc".into(),
            self.cfg.rpc_url.clone(),
            "session".into(),
            "offers".into(),
            "--miner".into(),
            cand.miner.clone(),
            "--model-hash".into(),
            cand.model_hash.clone(),
            "--precision".into(),
            "2".into(),
            "--max-flop".into(),
            self.cfg.guards.escrow_cap.to_string(),
            "--indexer".into(),
            "https://mailbox.testnet.flop.network".into(),
            "--json".into(),
        ];
        let res = session::run_with_timeout(&cli, &args, &BTreeMap::new(), None, Duration::from_secs(90));
        let start = res.stdout.find(['{', '['])?;
        let v: Value = serde_json::from_str(&res.stdout[start..]).ok()?;
        best_live_offer(&v, low)
    }

    fn execute_session(
        &self,
        st: &AgentState,
        req: &SessionRequest,
        _attempts_before: u32,
        now: i64,
    ) -> Outcome {
        let g = &self.cfg.guards;
        st.begin_attempt(now, "offer", &req.miner, req.escrow);
        st.log(
            "INFO",
            &format!(
                "spend: CONFIRMED offer escrow={:.6} fee~{:.6} miner={} model={} duration={}",
                req.escrow, req.fee_estimate, req.miner, req.model, req.duration
            ),
            now,
        );
        let wrapper = st
            .cfg
            .env
            .get("SETTLED_WRAPPER")
            .cloned()
            .unwrap_or_else(|| st.cfg.base_dir.join("run-settled-session.sh").display().to_string());
        let mut env: BTreeMap<String, String> = BTreeMap::new();
        env.insert("CONFIRM_SPEND".into(), "yes".into());
        env.insert("VIA".into(), req.via.clone());
        env.insert("FLOP_DIR".into(), st.cfg.base_dir.display().to_string());
        env.insert("AGENT".into(), st.cfg.address.clone());
        env.insert("KEYSTORE".into(), st.cfg.keystore.display().to_string());
        env.insert("PASSWORD_FILE".into(), st.cfg.password_file.display().to_string());
        env.insert("FEE_ESTIMATE".into(), esc6(req.fee_estimate));
        env.insert("FEE_MAX_FLOP".into(), g.fee_max.to_string());
        env.insert("ESCROW_CAP_FLOP".into(), g.escrow_cap.to_string());
        env.insert("TIMEOUT_SECS".into(), g.wrapper_timeout_secs.to_string());
        env.insert("RPC".into(), self.cfg.rpc_url.clone());
        env.insert("MAX_DURATION".into(), req.duration.to_string());
        env.insert("MAX_TOKENS".into(), g.max_tokens.to_string());
        env.insert("MINER".into(), req.miner.clone());
        env.insert("MODEL".into(), req.model.clone());
        env.insert("ENDPOINT".into(), req.endpoint.clone());
        env.insert("MAX_FLOP".into(), esc6(req.escrow));
        env.insert("PROMPT".into(), req.prompt.clone());
        let res = session::run_with_timeout(
            "bash",
            &[wrapper],
            &env,
            Some(&st.cfg.base_dir),
            Duration::from_secs(g.wrapper_timeout_secs + 60),
        );
        // proven outcome only
        let mf = self.mintfleet(&st.cfg.address);
        let mf_v = mf
            .as_ref()
            .and_then(|m| m.get("agentVoucher"))
            .and_then(crate::util::json_f64);
        let mf_refill = mf
            .as_ref()
            .and_then(|m| m.get("refillUnlocked"))
            .and_then(|v| v.as_bool());
        let snap = st.get_json("spend_snapshot.json").unwrap_or(json!({}));
        let last = st.get_json("last_session.json").unwrap_or(json!({}));
        let outcome = session::classify_outcome(&snap, &last, res.rc, mf_v, mf_refill);
        let now2 = now_epoch();
        match outcome {
            Outcome::Settled => {
                st.record_miner_outcome(&req.miner, true, now2);
                let mut t = st.fail_tracker();
                t.note(g, outcome, now2);
                st.save_fail_tracker(&t, true);
            }
            Outcome::Failed => {
                st.record_miner_outcome(&req.miner, false, now2);
                let mut t = st.fail_tracker();
                t.note(g, outcome, now2);
                st.save_fail_tracker(&t, false);
                st.cool_miner(&req.miner, g.miner_cool_mins, now2);
            }
            Outcome::Preopen => {
                let ec = last.get("error_class").and_then(|v| v.as_str()).unwrap_or("");
                if ec == "no_live_offer" || ec == "nonce_used" {
                    st.cool_miner(&req.miner, g.preopen_cool_mins, now2);
                }
            }
            Outcome::Unknown => {}
        }
        st.put(
            "last_spend_decision",
            &format!("offer outcome={:?} wrapper_exit={} (attempt counted)", outcome, res.rc),
        );
        outcome
    }

    pub fn run_reclaim(&self, agent: &AgentConfig, live: bool) -> String {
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
        let script = agent.base_dir.join("reclaim-timeout.mjs");
        if !script.exists() {
            return "reclaim: reclaim-timeout.mjs missing — reported only".into();
        }
        let _lock = crate::util::FileLock::acquire(
            &agent.state_dir().join("known_channels.lock"),
            Duration::from_secs(30),
            600,
        );
        let res = session::run_with_timeout(
            "node",
            &[script.display().to_string(), "--live".into()],
            &BTreeMap::new(),
            Some(&agent.base_dir),
            Duration::from_secs(180),
        );
        let tail: Vec<&str> = res.stdout.lines().rev().take(6).collect();
        format!("reclaim rc={} {}", res.rc, tail.into_iter().rev().collect::<Vec<_>>().join(" | "))
    }

    /// One faucet shot for an agent via the Node claim bridge. Decisions
    /// (nonce/egress/pace/bookkeeping) are the pure machine in faucet.rs;
    /// signing+POST+receipt poll stay in claim-async-faucet.mjs.
    pub fn faucet_shot(&self, agent: &AgentConfig, now: i64) -> String {
        let st = AgentState::new(agent.clone());
        if self.cfg.staging || self.cfg.dry_run || self.cfg.no_spend {
            return "faucet: staging/dry-run — no claim shot".into();
        }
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
                return format!("faucet: wait {}s ({})", secs, why);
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
                return format!("faucet: sticky proxy {} not in list — waiting", egress_key);
            }
            via = format!("proxy {}", egress_key);
            st.put("faucet_egress_key", &egress_key);
        } else {
            st.put("faucet_egress_key", "direct");
        }
        let pw = read_trim(&agent.base_dir.join("keys/.password"));
        let mut env: BTreeMap<String, String> = BTreeMap::new();
        env.insert("FLOP_PW".into(), pw);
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
        let pre_balance = st.balance();
        let res = session::run_with_timeout(
            "node",
            &args,
            &env,
            Some(&agent.base_dir),
            Duration::from_secs(180),
        );
        let parsed: Option<Value> = res
            .stdout
            .lines()
            .rev()
            .find_map(|l| serde_json::from_str::<Value>(l.trim()).ok());
        let v = match parsed {
            Some(v) if v.get("status").is_some() || v.get("ok").is_some() => v,
            _ => {
                return format!(
                    "faucet: [async] {} shot [{}] rc={} no_json — egress kept, pace 30s",
                    mode, via, res.rc
                );
            }
        };
        let outcome = faucet::Outcome {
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
            next_eligible_at: None,
            next_free_at: None,
            reusable: v.get("reusable").and_then(|x| x.as_bool()).unwrap_or(false),
            receipt: None,
            amount_flop: v.get("amount_flop").and_then(crate::util::json_f64),
            tx_hash: None,
        };
        let mut post = faucet::post_shot(&outcome, proxy_line.is_some());
        if post.grant {
            // verify balance delta before parking (phantom-grant hole)
            std::thread::sleep(Duration::from_secs(5));
            let mf = self.mintfleet(&agent.address);
            let free = mf
                .as_ref()
                .and_then(|m| m.get("freeFlop"))
                .and_then(crate::util::json_f64);
            if !faucet::grant_verified(pre_balance, free, outcome.amount_flop) {
                st.del("faucet_egress_key");
                let _ = std::fs::remove_file(agent.state_dir().join("faucet_claim.json"));
                return format!("faucet: GRANT UNVERIFIED via [{}] — not parking", via);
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
        if post.needs_spend {
            st.put("faucet_needs_spend", &now.to_string());
        }
        post.wait_secs = faucet::pace_secs(post.wait_secs, crate::util::rand_below(11) as i64);
        st.put("faucet_loop_active", &now.to_string());
        st.put(
            "last_faucet_result",
            &format!(
                "{} status={} reason={} via {}",
                mode, outcome.http_status, outcome.reason_code, via
            ),
        );
        format!(
            "faucet: [async] {} shot [{}] ok={} status={} reason={} reusable={} wait={}s",
            mode,
            via,
            outcome.kind == faucet::ClaimKind::Granted,
            outcome.http_status,
            outcome.reason_code,
            outcome.reusable,
            post.wait_secs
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
