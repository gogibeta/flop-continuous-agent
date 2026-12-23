//! Configuration: exact guard defaults from the shell master (14 Dec 2026,
//! MISTAKES #56), per-agent directory discovery compatible with the live
//! layout (/opt/flop-agent, /opt/flop-agent-02..10), run-loop.sh export
//! parsing, and staging isolation (separate root/ports/state, no-spend
//! default).
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq)]
pub struct Guards {
    pub max_attempts_per_day: u32, // default 24; per-agent override <=200 all agents (17 Dec user override; fee-loss/breaker/balance guards bind)
    pub escrow_cap: f64,           // fleet default 2.5; per-agent override <=27.0 (funded SDK only effective >2.5, user 17 Dec Joey-scale)
    pub reserve: f64,              // 1.2 (effective 0.05 while balance < 3)
    pub bootstrap_reserve: f64,    // 0.05
    pub bootstrap_balance_below: f64, // 3.0
    pub fee_max: f64,              // 1.0 CLI/low-balance/friends (never raised)
    pub sdk_fee_max: f64,          // funded SDK path only; default 1.0, per-agent override <=1.38 (user 20 Dec #118, 110x)
    pub fee_ratio_max: f64,        // fee <= 50% of escrow
    pub ceiling_mult_refuse: f64,  // >=49x refuse pre-attempt (CLI ceiling 50x)
    pub sdk_ceiling_mult_refuse: f64, // funded SDK only; default 85x, per-agent override <=110x (user 20 Dec #118)
    pub funded_floor: f64,         // 0.6
    pub low_balance_floor: f64,    // 0.5 (miner_paid 0.425 exactly)
    pub low_balance_prefer: f64,   // 0.6 whenever affordable
    pub consec_fail_pause_secs: i64, // 3 consecutive non-settles (incl Unknown) -> 600s breaker pause + single probe (#108/#122)
    pub consec_fail_limit: u32,    // 3
    pub blacklist_min_fails: u32,  // >=3 fails, 0 settled, last fail <24h
    pub blacklist_window_secs: i64, // 86400
    pub miner_cool_mins: f64,      // 120 after proven failure
    pub probe_cool_mins: f64,      // 45 after probe failure
    pub preopen_cool_mins: f64,    // 10 for no_live_offer/nonce_used
    pub capacity_free_min_gn: f64, // >=6000 G_n/s headroom, fail-open no data
    pub fleet_max_concurrent: usize, // 16 concurrent sessions fleet-wide (#108: funded <=6 each, friends <=3 each)
    pub fleet_claim_ttl_secs: i64, // 1900
    pub mailbox_limit: usize,      // 300 offers (3 pages x 100)
    pub max_tokens: u32,           // 1536 hard
    pub wrapper_timeout_secs: u64, // 1800 hard
    pub duration_min: u32,         // 600
    pub duration_max: u32,         // 1200
    pub live_pick_max_in_progress: i64, // 5
    pub live_pick_max_waiting: i64,     // 10
    pub faucet_pace_secs: i64,          // 30 floor, never faster
    pub grant_pause_secs: i64,          // 300, no local 24h park
    pub spend_missing_backoff_min: i64, // 300
    pub reclaim_max_per_run: usize,     // 3
    pub reclaim_fee_budget_cap: f64,    // min(1.0, 0.85*free)
    pub reclaim_fee_budget_frac: f64,   // 0.85
    pub identity_cache_ttl_secs: i64,   // 21600 (6h CLI keys-inspect cache)
}
impl Default for Guards {
    fn default() -> Self {
        Guards {
            max_attempts_per_day: 24,
            escrow_cap: 2.5,
            reserve: 1.2,
            bootstrap_reserve: 0.05,
            bootstrap_balance_below: 3.0,
            fee_max: 1.0,
            sdk_fee_max: 1.0,
            fee_ratio_max: 0.5,
            ceiling_mult_refuse: 49.0,
            sdk_ceiling_mult_refuse: 85.0,
            funded_floor: 0.6,
            low_balance_floor: 0.5,
            low_balance_prefer: 0.6,
            consec_fail_pause_secs: 600, // #108 max throughput: 10m breaker pause
            consec_fail_limit: 3, // #122 burn fix: 3 non-settles -> pause+single probe (was 6 #108; parallel batch burned ~13 FLOP before breaker)
            blacklist_min_fails: 3,
            blacklist_window_secs: 86_400,
            miner_cool_mins: 120.0,
            probe_cool_mins: 15.0, // #108
            preopen_cool_mins: 10.0,
            capacity_free_min_gn: 6000.0,
            fleet_max_concurrent: 16, // #108 parallel 6+6+3+3+3 fleet-capped
            fleet_claim_ttl_secs: 1900,
            mailbox_limit: 300,
            max_tokens: 1536,
            wrapper_timeout_secs: 1800,
            duration_min: 600,
            duration_max: 1200,
            live_pick_max_in_progress: 5,
            live_pick_max_waiting: 10,
            faucet_pace_secs: 30,
            grant_pause_secs: 300,
            spend_missing_backoff_min: 300,
            reclaim_max_per_run: 3,
            reclaim_fee_budget_cap: 1.0,
            reclaim_fee_budget_frac: 0.85,
            identity_cache_ttl_secs: 21_600,
        }
    }
}
impl Guards {
    /// Overlay env exactly as flop-loop.sh does (same variable names).
    pub fn from_env_map(env: &BTreeMap<String, String>) -> Guards {
        let mut g = Guards::default();
        let f = |k: &str| env.get(k).and_then(|v| v.trim().parse::<f64>().ok());
        let u = |k: &str| env.get(k).and_then(|v| v.trim().parse::<u32>().ok());
        if let Some(v) = u("MAX_SPENDS_PER_DAY") {
            g.max_attempts_per_day = v;
        }
        if let Some(v) = f("SPEND_MAX_ESCROW_FLOP") {
            g.escrow_cap = v;
        }
        if let Some(v) = f("MIN_FREE_RESERVE_FLOP") {
            g.reserve = v;
        }
        if let Some(v) = f("FEE_MAX_FLOP") {
            g.fee_max = v;
        }
        if let Some(v) = f("SDK_FEE_MAX_FLOP") {
            g.sdk_fee_max = v;
        }
        if let Some(v) = f("SDK_MAX_MULT") {
            g.sdk_ceiling_mult_refuse = v;
        }
        if let Some(v) = env
            .get("FLEET_MAX_CONCURRENT")
            .and_then(|v| v.trim().parse::<usize>().ok())
        {
            g.fleet_max_concurrent = v;
        }
        if let Some(v) = env
            .get("FLEET_CLAIM_TTL_SECS")
            .and_then(|v| v.trim().parse::<i64>().ok())
        {
            g.fleet_claim_ttl_secs = v;
        }
        if let Some(v) = env
            .get("LIVE_PICK_MAX_IN_PROGRESS")
            .and_then(|v| v.trim().parse::<i64>().ok())
        {
            g.live_pick_max_in_progress = v;
        }
        if let Some(v) = env
            .get("LIVE_PICK_MAX_WAITING")
            .and_then(|v| v.trim().parse::<i64>().ok())
        {
            g.live_pick_max_waiting = v;
        }
        if let Some(v) = env
            .get("IDENTITY_CACHE_TTL_SECS")
            .and_then(|v| v.trim().parse::<i64>().ok())
        {
            g.identity_cache_ttl_secs = v;
        }
        g
    }
    pub fn validate(&self) -> Vec<String> {
        let mut errs = Vec::new();
        if self.max_attempts_per_day == 0 || self.max_attempts_per_day > 200 {
            errs.push(format!(
                "max_attempts_per_day {} outside 1..=200 (user-approved cap; other guards bind)",
                self.max_attempts_per_day
            ));
        }
        if !(0.5..=27.0).contains(&self.escrow_cap) {
            errs.push(format!("escrow_cap {} outside 0.5..=27.0", self.escrow_cap));
        }
        if self.sdk_ceiling_mult_refuse <= 0.0 || self.sdk_ceiling_mult_refuse > 110.0 {
            errs.push(format!(
                "sdk_ceiling_mult_refuse {} outside 0..=110 (funded SDK user max 110x 20 Dec #118, never above)",
                self.sdk_ceiling_mult_refuse
            ));
        }
        if self.reserve < 0.0 || self.fee_max <= 0.0 || self.fee_max > 1.0 {
            errs.push("reserve/fee_max outside approved bounds (CLI fee_max <=1.0)".into());
        }
        if self.sdk_fee_max <= 0.0 || self.sdk_fee_max > 1.38 {
            errs.push("sdk_fee_max outside approved bounds (funded SDK <=1.38 #118)".into());
        }
        if self.max_tokens != 1536 {
            errs.push("max_tokens must stay 1536 (hard guard)".into());
        }
        if self.wrapper_timeout_secs != 1800 {
            errs.push("wrapper timeout must stay 1800s (hard guard)".into());
        }
        errs
    }
}

#[derive(Debug, Clone)]
pub struct AgentConfig {
    pub num: u32, // agent number from dir name (flop-agent=1, flop-agent-NN)
    pub base_dir: PathBuf,
    pub address: String, // SS58, from keys/.identity or AGENT env; may be empty in staging fixtures
    pub did: String,
    pub keystore: PathBuf,
    pub password_file: PathBuf,
    pub low_balance_enabled: bool,
    /// Per-agent escrow cap from this agent's own run-loop.sh
    /// SPEND_MAX_ESCROW_FLOP (never the daemon process env, so one
    /// funded agent's 5.0 cannot leak fleet-wide). Default 2.5;
    /// values outside 0.5..=5.0 fall back to 2.5. Effective cap
    /// above 2.5 only on the funded SDK path (guards::effective_escrow_cap).
    pub escrow_cap: f64,
    /// Per-agent funded-SDK caps from this agent's own run-loop.sh
    /// (SDK_FEE_MAX_FLOP / SDK_MAX_MULT, never daemon process env).
    /// Conservative defaults 1.0 / 85x; live agent-01/06 set
    /// 1.38 / 110 (user-approved 20 Dec 2026 #118; was 1.25/100). Effective ONLY on
    /// the funded SDK path (balance>=3, not low-balance); CLI,
    /// friends and low-balance keep fee 1.0 / >=49x refusal.
    pub sdk_fee_max: f64,
    pub sdk_ceiling_mult: f64,
    /// FUNDED_SDK_APPROVED=1 in this agent's OWN run-loop.sh only
    /// (17 Dec 2026 wallet lifecycle modes). Default 0. Balance
    /// alone never grants funded-sdk (cap<=27/fee<=1.38/<=110x);
    /// a human sets this per agent (live: agent-01/06 only).
    /// Process env can never set it (anti-leak, like the caps).
    pub funded_sdk_approved: bool,
    /// #127 FEE_CANARY_APPROVED=1 in own run-loop.sh only: one
    /// friend may open above 49x up to 110x/fee1.38, escrow cap
    /// stays 2.5, bounded probe attempts/fee-loss in engine.
    pub fee_canary_approved: bool,
    /// MAX_PARALLEL_SESSIONS in own run-loop.sh only (1..=6, #108
    /// default 1). Funded-sdk approved <=6; friends auto <=3;
    /// low/starter/canary/probe always 1; fleet cap 16.
    pub max_parallel: usize,
    /// MAX_SPENDS_PER_DAY in own run-loop.sh only. Default 24;
    /// live fleet set 200 all agents (17 Dec 2026 user override:
    /// many sessions now; fee-loss pause, regime breaker,
    /// balance/reserve/fee gates still bind every attempt).
    pub max_attempts_per_day: u32,
    pub env: BTreeMap<String, String>,
}
impl AgentConfig {
    pub fn state_dir(&self) -> PathBuf {
        self.base_dir.join("state")
    }
    pub fn log_dir(&self) -> PathBuf {
        self.base_dir.join("logs")
    }
    pub fn dash_dir(&self) -> PathBuf {
        self.base_dir.join("dashboard")
    }
    pub fn label(&self) -> String {
        format!("agent-{:02}", self.num)
    }
    /// Human name from state/agent_name (repo-owner report §4.10:
    /// name labels were never read; dashboard showed Agent NN).
    /// Falls back to "Agent NN". Sanitised: single line, <=40
    /// chars, no control characters.
    pub fn display_name(&self) -> String {
        agent_display_name(&self.base_dir, self.num)
    }
}

#[derive(Debug, Clone)]
pub struct FleetConfig {
    pub root: PathBuf, // parent of flop-agent[-NN]
    pub staging: bool,
    pub dry_run: bool,
    pub no_spend: bool,
    pub confirm_spend: bool, // explicit flag AND env CONFIRM_SPEND=yes
    pub dashboard_port: u16,
    pub dashboard_bind: String,
    pub loop_interval_secs: u64,
    pub rpc_url: String,
    pub rpc_urls: Vec<String>, // FLOP_RPC_URLS pool, benchmarked q30min
    pub guards: Guards,
    pub agents: Vec<AgentConfig>,
}
impl FleetConfig {
    pub fn agent_dir(root: &Path, num: u32) -> PathBuf {
        if num == 1 {
            root.join("flop-agent")
        } else {
            root.join(format!("flop-agent-{:02}", num))
        }
    }
    /// FLOP testnet rule (Dec 9 post, via kvzuobai 14 Dec): miner != agent
    /// in every session for the rest of testnet. None of our agents run a
    /// miner, but exclude every fleet address from miner selection anyway
    /// (own address and friends') so the rule can never be violated even
    /// if a fleet address ever appears in catalog/mailbox/live-pick data.
    pub fn is_fleet_address(&self, addr: &str) -> bool {
        !addr.is_empty() && self.agents.iter().any(|a| a.address == addr)
    }
    /// Guards for one agent: fleet guards with that agent's own
    /// escrow cap. Every spend path must use this (not cfg.guards
    /// directly) so agent-01/06 at 5.0 never raise friends' 2.5.
    pub fn guards_for(&self, agent: &AgentConfig) -> Guards {
        let mut g = self.guards.clone();
        g.max_attempts_per_day = agent.max_attempts_per_day;
        g.escrow_cap = agent.escrow_cap;
        g.sdk_fee_max = agent.sdk_fee_max;
        g.sdk_ceiling_mult_refuse = agent.sdk_ceiling_mult;
        g
    }
    pub fn registry_path(&self) -> PathBuf {
        self.root.join("flop-fleet-miner-inuse.json")
    }
    pub fn fee_state_path(&self) -> PathBuf {
        self.root.join("flop-fee-state.json")
    }
    pub fn proxy_cooldown_path(&self) -> PathBuf {
        self.root.join("flop-fleet-proxy-cooldowns.json")
    }
    /// Live spend is allowed only when every gate agrees. Default-safe:
    /// staging, dry-run or no-spend each independently forbid it.
    pub fn spend_allowed(&self) -> bool {
        self.confirm_spend && !self.dry_run && !self.no_spend && !self.staging
    }
    /// Live reclaim (timeout/expire/finalize tx) gate: master reclaim_check
    /// and the watchdog hourly scan submit without CONFIRM_SPEND (the
    /// script's own fee budget min(1.0, 0.85*free) binds), but staging /
    /// dry-run / no-spend still forbid any tx from this binary.
    pub fn reclaim_allowed(&self) -> bool {
        !self.dry_run && !self.no_spend && !self.staging
    }
    /// Single-instance daemon lock paths for `run`: fleet lock + sniper
    /// lock + per-agent shell loop/faucet locks. Holding the per-agent
    /// locks is what prevents Rust and a still-running shell daemon from
    /// both spending/claiming for the same wallet during migration.
    pub fn daemon_lock_paths(&self) -> Vec<PathBuf> {
        let mut paths = vec![
            self.root.join("flop-fleetd.lock"),
            self.root.join("flop-fee-sniper.lock"),
        ];
        for a in &self.agents {
            if a.base_dir.exists() {
                paths.push(a.state_dir().join("loop.lock"));
                paths.push(a.state_dir().join("faucet-loop.lock"));
            }
        }
        paths
    }
}

/// Parse `export KEY=value` / `KEY=value` lines from a run-loop.sh copy.
/// Values may be quoted; no shell expansion is performed (paths on the box
/// are literal). This is how per-agent guards/paths are discovered without
/// executing shell.
pub fn parse_env_exports(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line).trim();
        if let Some((k, v)) = line.split_once('=') {
            let k = k.trim();
            if k.is_empty()
                || !k.chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
            {
                continue;
            }
            let mut v = v.trim().to_string();
            // strip trailing comment first (quoted values may precede it)
            if let Some(pos) = v.find(" #") {
                v.truncate(pos);
                v = v.trim().to_string();
            }
            if (v.starts_with('"') && v.ends_with('"') && v.len() >= 2)
                || (v.starts_with('\'') && v.ends_with('\'') && v.len() >= 2)
            {
                v = v[1..v.len() - 1].to_string();
            }
            out.insert(k.to_string(), v);
        }
    }
    out
}

pub fn discover_agent(root: &Path, num: u32, process_env: &BTreeMap<String, String>) -> AgentConfig {
    let base_dir = FleetConfig::agent_dir(root, num);
    let mut env = BTreeMap::new();
    let mut run_loop_env = BTreeMap::new();
    if let Ok(text) = std::fs::read_to_string(base_dir.join("run-loop.sh")) {
        run_loop_env = parse_env_exports(&text);
        env.extend(run_loop_env.clone());
    }
    // Per-agent cap: run-loop.sh only. Process env is merged into
    // env below for other keys, but must never set every agent's cap.
    let escrow_cap = run_loop_env
        .get("SPEND_MAX_ESCROW_FLOP")
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|v| (0.5..=27.0).contains(v))
        .unwrap_or(2.5);
    // Funded-SDK caps: run-loop.sh only, same anti-leak rule.
    let sdk_fee_max = run_loop_env
        .get("SDK_FEE_MAX_FLOP")
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|v| *v > 0.0 && *v <= 1.38)
        .unwrap_or(1.0);
    let sdk_ceiling_mult = run_loop_env
        .get("SDK_MAX_MULT")
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|v| *v > 0.0 && *v <= 110.0)
        .unwrap_or(85.0);
    // Funded-SDK approval: own run-loop.sh only, exact "1".
    let funded_sdk_approved = run_loop_env
        .get("FUNDED_SDK_APPROVED")
        .map(|v| v.trim() == "1")
        .unwrap_or(false);
    let fee_canary_approved = run_loop_env
        .get("FEE_CANARY_APPROVED")
        .map(|v| v.trim() == "1")
        .unwrap_or(false);
    let max_attempts_per_day = run_loop_env
        .get("MAX_SPENDS_PER_DAY")
        .and_then(|v| v.trim().parse::<u32>().ok())
        .filter(|v| *v >= 1 && *v <= 200)
        .unwrap_or(24);
    let max_parallel = run_loop_env
        .get("MAX_PARALLEL_SESSIONS")
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|v| (1..=6).contains(v))
        .unwrap_or(1);
    // Process env wins over run-loop exports, as in shell — EXCEPT
    // the per-agent privilege keys, which are run-loop-only. Before
    // 17 Dec 2026 a daemon-process FLOP_SESSION_MODE=sdk leaked
    // into every agent's env (session_sdk_mode read agent.env), so
    // one export could put all 10 wallets on the SDK bridge; the
    // caps had the same shape and were already read pre-merge.
    // Protected keys are restored from run-loop (or removed) after
    // the merge so agent.env can never carry a leaked value.
    const PROTECTED: [&str; 8] = [
        "MAX_SPENDS_PER_DAY",
        "FLOP_SESSION_MODE",
        "FUNDED_SDK_APPROVED",
        "FEE_CANARY_APPROVED",
        "SPEND_MAX_ESCROW_FLOP",
        "SDK_FEE_MAX_FLOP",
        "SDK_MAX_MULT",
        "MAX_PARALLEL_SESSIONS",
    ];
    for (k, v) in process_env {
        env.insert(k.clone(), v.clone());
    }
    for k in PROTECTED {
        match run_loop_env.get(k) {
            Some(v) => {
                env.insert(k.to_string(), v.clone());
            }
            None => {
                env.remove(k);
            }
        }
    }
    // Identity single source (repo-owner report §4.11):
    // keys/.identity wins over env AGENT/DID — a stale run-loop
    // export must never point the daemon at another wallet.
    // Env is only a fallback when no identity file exists yet.
    let identity = crate::util::read_trim(&base_dir.join("keys/.identity"));
    let mut id_lines = identity.lines();
    let id_address = id_lines.next().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let id_did = id_lines.next().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let address = id_address
        .or_else(|| env.get("AGENT").cloned().filter(|s| !s.is_empty() && !s.starts_with("PLACE_YOUR")))
        .unwrap_or_default();
    let did = id_did
        .or_else(|| env.get("DID").cloned().filter(|s| !s.is_empty() && !s.starts_with("PLACE_YOUR")))
        .unwrap_or_default();
    let keystore = env
        .get("KEYSTORE")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| {
            // keys/agent-*.json, first sorted (master behaviour)
            let keys = base_dir.join("keys");
            let mut names: Vec<PathBuf> = std::fs::read_dir(&keys)
                .map(|rd| {
                    rd.filter_map(|e| e.ok().map(|e| e.path()))
                        .filter(|p| {
                            p.file_name()
                                .map(|n| {
                                    let n = n.to_string_lossy();
                                    n.starts_with("agent-") && n.ends_with(".json")
                                })
                                .unwrap_or(false)
                        })
                        .collect()
                })
                .unwrap_or_default();
            names.sort();
            names
                .into_iter()
                .next()
                .unwrap_or_else(|| base_dir.join(format!("keys/agent-{:02}.json", num)))
        });
    let password_file = env
        .get("PASSWORD_FILE")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| base_dir.join("keys/.password"));
    let low_balance_enabled = env.get("LOW_BALANCE_ENABLED").map(|v| v == "1").unwrap_or(false)
        || base_dir.join("state/low_balance_enabled").exists();
    AgentConfig {
        num,
        base_dir,
        address,
        did,
        keystore,
        password_file,
        low_balance_enabled,
        escrow_cap,
        sdk_fee_max,
        sdk_ceiling_mult,
        funded_sdk_approved,
        fee_canary_approved,
        max_parallel,
        max_attempts_per_day,
        env,
    }
}

/// Human display name for an agent dir: state/agent_name if
/// present and sane, else "Agent NN".
pub fn agent_display_name(base_dir: &Path, num: u32) -> String {
    let raw = crate::util::read_trim(&base_dir.join("state/agent_name"));
    let name: String = raw
        .lines()
        .next()
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_control())
        .take(40)
        .collect::<String>()
        .trim()
        .to_string();
    if name.is_empty() {
        format!("Agent {:02}", num)
    } else {
        name
    }
}

/// AGENT_COUNT from env (setup .env): how many agents the
/// operator configured. Respected as a cap on discovery
/// (repo-owner report §4.9: hardcoded 1..=10 ignored it and
/// created phantom dirs). Invalid/out-of-range -> None
/// (existing-dir discovery alone defines the fleet).
pub fn agent_count(env: &BTreeMap<String, String>) -> Option<u32> {
    env.get("AGENT_COUNT")
        .and_then(|v| v.trim().parse::<u32>().ok())
        .filter(|v| (1..=99).contains(v))
}

/// Agent numbers whose directories actually exist under root,
/// by scanning flop-agent / flop-agent-NN entries (fleet-
/// agnostic: works for 1, 5, 7 or 10 agents, contiguous or
/// not), capped by AGENT_COUNT when set. Existing-dir
/// discovery is the fleet definition: template installs create
/// exactly the dirs they want, and a removed agent's dir must
/// never resurrect as a phantom with empty identity/balance.
pub fn discover_agent_nums(root: &Path, env: &BTreeMap<String, String>) -> Vec<u32> {
    let cap = agent_count(env);
    let mut nums: Vec<u32> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(root) {
        for e in rd.flatten() {
            if !e.path().is_dir() {
                continue;
            }
            let name = e.file_name().to_string_lossy().to_string();
            let num = if name == "flop-agent" {
                Some(1)
            } else if let Some(rest) = name.strip_prefix("flop-agent-") {
                rest.parse::<u32>().ok().filter(|n| *n >= 2)
            } else {
                None
            };
            if let Some(n) = num {
                if cap.map(|c| n <= c).unwrap_or(true) && !nums.contains(&n) {
                    nums.push(n);
                }
            }
        }
    }
    // Root unreadable / empty (fresh staging): fall back to the
    // configured count's dirs that exist, else none.
    nums.sort_unstable();
    nums
}

pub fn discover_agents(root: &Path, env: &BTreeMap<String, String>) -> Vec<AgentConfig> {
    discover_agent_nums(root, env)
        .into_iter()
        .map(|n| discover_agent(root, n, env))
        .collect()
}

pub fn process_env_map() -> BTreeMap<String, String> {
    std::env::vars().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn discover_agents_existing_dirs_and_agent_count() {
        let root = std::env::temp_dir().join(format!("flop-disc-{}", crate::util::rand_u64()));
        // Non-contiguous fleet (any count): only existing dirs.
        for n in [1u32, 3, 7] {
            std::fs::create_dir_all(FleetConfig::agent_dir(&root, n).join("keys")).unwrap();
        }
        let nums: Vec<u32> = discover_agents(&root, &BTreeMap::new()).iter().map(|a| a.num).collect();
        assert_eq!(nums, vec![1, 3, 7], "existing dirs define the fleet");
        // AGENT_COUNT respected as a cap (report §4.9).
        let mut env = BTreeMap::new();
        env.insert("AGENT_COUNT".to_string(), "3".to_string());
        assert_eq!(discover_agent_nums(&root, &env), vec![1, 3]);
        env.insert("AGENT_COUNT".to_string(), "1".to_string());
        assert_eq!(discover_agent_nums(&root, &env), vec![1]);
        env.insert("AGENT_COUNT".to_string(), "bogus".to_string());
        assert_eq!(discover_agent_nums(&root, &env), vec![1, 3, 7], "invalid count ignored");
        // Full 10-agent shape still discovers all 10.
        for n in 1..=10u32 {
            std::fs::create_dir_all(FleetConfig::agent_dir(&root, n).join("keys")).unwrap();
        }
        assert_eq!(discover_agent_nums(&root, &BTreeMap::new()).len(), 10);
        // agent_name display + fallback
        let d1 = FleetConfig::agent_dir(&root, 1);
        std::fs::create_dir_all(d1.join("state")).unwrap();
        assert_eq!(agent_display_name(&d1, 1), "Agent 01");
        std::fs::write(d1.join("state/agent_name"), "Saroo\n").unwrap();
        assert_eq!(agent_display_name(&d1, 1), "Saroo");
        let _ = std::fs::remove_dir_all(&root);
    }
    #[test]
    fn guard_defaults_exact() {
        let g = Guards::default();
        assert_eq!(g.max_attempts_per_day, 24);
        assert_eq!(g.escrow_cap, 2.5);
        assert_eq!(g.reserve, 1.2);
        assert_eq!(g.fee_max, 1.0);
        assert_eq!(g.sdk_fee_max, 1.0);
        assert_eq!(g.ceiling_mult_refuse, 49.0);
        assert_eq!(g.sdk_ceiling_mult_refuse, 85.0);
        assert!(g.validate().is_empty());
        // Funded SDK raise bounds (#118 20 Dec): 110x/1.38 valid, above refused.
        let mut raised = g.clone();
        raised.sdk_ceiling_mult_refuse = 110.0;
        raised.sdk_fee_max = 1.38;
        assert!(raised.validate().is_empty());
        raised.sdk_ceiling_mult_refuse = 111.0;
        assert!(!raised.validate().is_empty());
        raised.sdk_ceiling_mult_refuse = 110.0;
        raised.sdk_fee_max = 1.39;
        assert!(!raised.validate().is_empty());
        // CLI fee cap never raises with the SDK raise.
        raised.sdk_fee_max = 1.38;
        raised.fee_max = 1.38;
        assert!(!raised.validate().is_empty());
    }
    #[test]
    fn parse_run_loop_exports() {
        let text = "# comment\nexport CONFIRM_SPEND=yes\nexport SPEND_MAX_ESCROW_FLOP=2.5\nMAX_SPENDS_PER_DAY=\"24\" # cap\nexport FLOP_DIR=/opt/flop-agent\ncd /opt/flop-agent && exec ./flop-loop.sh \"$@\"\n";
        let m = parse_env_exports(text);
        assert_eq!(m["CONFIRM_SPEND"], "yes");
        assert_eq!(m["SPEND_MAX_ESCROW_FLOP"], "2.5");
        assert_eq!(m["MAX_SPENDS_PER_DAY"], "24");
        assert_eq!(m["FLOP_DIR"], "/opt/flop-agent");
        let g = Guards::from_env_map(&m);
        assert_eq!(g.escrow_cap, 2.5);
        assert_eq!(g.max_attempts_per_day, 24);
    }
    #[test]
    fn spend_gate_default_safe() {
        let mut c = FleetConfig {
            root: PathBuf::from("/tmp/x"),
            staging: true,
            dry_run: false,
            no_spend: false,
            confirm_spend: true,
            dashboard_port: 18080,
            dashboard_bind: "127.0.0.1".into(),
            loop_interval_secs: 120,
            rpc_url: "wss://flop-testnet-rpc.publicnode.com".into(),
            rpc_urls: Vec::new(),
            guards: Guards::default(),
            agents: vec![],
        };
        assert!(!c.spend_allowed(), "staging forbids spend");
        c.staging = false;
        assert!(c.spend_allowed());
        c.dry_run = true;
        assert!(!c.spend_allowed());
        c.dry_run = false;
        c.no_spend = true;
        assert!(!c.spend_allowed());
    }
    #[test]
    fn per_agent_escrow_cap_from_run_loop_only() {
        let root = std::env::temp_dir().join(format!("flop-cap-test-{}", std::process::id()));
        for (num, cap) in [(1u32, "27.0"), (2, "2.5"), (6, "27"), (7, "99")] {
            let dir = FleetConfig::agent_dir(&root, num);
            std::fs::create_dir_all(&dir).unwrap();
            let att = if num == 1 { "export MAX_SPENDS_PER_DAY=200\n" } else if num == 6 { "export MAX_SPENDS_PER_DAY=200\n" } else { "" };
            let sdk = if num == 1 || num == 6 { "export SDK_FEE_MAX_FLOP=1.38\nexport SDK_MAX_MULT=110\nexport MAX_PARALLEL_SESSIONS=3\n" } else if num == 7 { "export SDK_FEE_MAX_FLOP=9\nexport SDK_MAX_MULT=111\n" } else { "" };
            std::fs::write(dir.join("run-loop.sh"), format!("export SPEND_MAX_ESCROW_FLOP={}\n{}{}", cap, att, sdk)).unwrap();
        }
        // Process env trying to set 5 fleet-wide must be ignored for caps.
        let mut proc = BTreeMap::new();
        proc.insert("SPEND_MAX_ESCROW_FLOP".to_string(), "5.0".to_string());
        proc.insert("SDK_FEE_MAX_FLOP".to_string(), "1.38".to_string());
        proc.insert("SDK_MAX_MULT".to_string(), "110".to_string());
        proc.insert("MAX_PARALLEL_SESSIONS".to_string(), "3".to_string());
        proc.insert("MAX_SPENDS_PER_DAY".to_string(), "200".to_string());
        assert_eq!(discover_agent(&root, 1, &proc).escrow_cap, 27.0);
        assert_eq!(discover_agent(&root, 1, &proc).max_attempts_per_day, 200, "agent-01 user cap 200");
        assert_eq!(discover_agent(&root, 6, &proc).max_attempts_per_day, 200, "friend cap 200 by user override, other guards bind");
        assert_eq!(discover_agent(&root, 2, &proc).max_attempts_per_day, 24, "process env cannot raise friend");
        assert_eq!(discover_agent(&root, 2, &proc).escrow_cap, 2.5);
        assert_eq!(discover_agent(&root, 6, &proc).escrow_cap, 27.0);
        assert_eq!(discover_agent(&root, 7, &proc).escrow_cap, 2.5, "out-of-range falls back");
        assert_eq!(discover_agent(&root, 3, &proc).escrow_cap, 2.5, "missing run-loop defaults");
        // Funded SDK caps: per-agent run-loop only, process env cannot leak.
        assert_eq!(discover_agent(&root, 1, &proc).sdk_fee_max, 1.38);
        assert_eq!(discover_agent(&root, 1, &proc).sdk_ceiling_mult, 110.0);
        assert_eq!(discover_agent(&root, 6, &proc).sdk_fee_max, 1.38);
        assert_eq!(discover_agent(&root, 2, &proc).sdk_fee_max, 1.0, "friend unchanged");
        assert_eq!(discover_agent(&root, 2, &proc).sdk_ceiling_mult, 85.0, "friend unchanged");
        assert_eq!(discover_agent(&root, 7, &proc).sdk_fee_max, 1.0, "out-of-range falls back");
        assert_eq!(discover_agent(&root, 7, &proc).sdk_ceiling_mult, 85.0, "out-of-range falls back");
        assert_eq!(discover_agent(&root, 3, &proc).sdk_fee_max, 1.0, "missing run-loop defaults");
        let _ = std::fs::remove_dir_all(&root);
    }
    #[test]
    fn funded_sdk_approved_and_session_mode_never_leak_from_process_env() {
        let root = std::env::temp_dir().join(format!("flop-approved-test-{}", std::process::id()));
        // agent-01 approved in own run-loop; agent-02 (friend) not.
        for (num, extra) in [(1u32, "export FUNDED_SDK_APPROVED=1\nexport FLOP_SESSION_MODE=sdk\n"), (2, "")] {
            let dir = FleetConfig::agent_dir(&root, num);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("run-loop.sh"), format!("export SPEND_MAX_ESCROW_FLOP=2.5\n{}", extra)).unwrap();
        }
        // Daemon process env trying to approve + sdk-mode everyone.
        let mut proc = BTreeMap::new();
        proc.insert("FUNDED_SDK_APPROVED".to_string(), "1".to_string());
        proc.insert("FLOP_SESSION_MODE".to_string(), "sdk".to_string());
        let a1 = discover_agent(&root, 1, &proc);
        assert!(a1.funded_sdk_approved, "own run-loop approval honoured");
        assert_eq!(a1.env.get("FLOP_SESSION_MODE").map(|s| s.as_str()), Some("sdk"));
        let a2 = discover_agent(&root, 2, &proc);
        assert!(!a2.funded_sdk_approved, "process env cannot approve a friend");
        assert!(!a2.env.contains_key("FLOP_SESSION_MODE"), "process env session mode must not leak");
        assert!(!a2.env.contains_key("FUNDED_SDK_APPROVED"), "process env approval must not leak");
        let a3 = discover_agent(&root, 3, &proc);
        assert!(!a3.funded_sdk_approved, "missing run-loop defaults approved=0");
        let _ = std::fs::remove_dir_all(&root);
    }
    #[test]
    fn fleet_address_excluded_as_miner() {
        let mk = |num: u32, address: &str| AgentConfig {
            num,
            base_dir: PathBuf::from("/tmp/x"),
            address: address.into(),
            did: String::new(),
            keystore: PathBuf::new(),
            password_file: PathBuf::new(),
            low_balance_enabled: false,
            escrow_cap: 2.5,
            sdk_fee_max: 1.0,
            sdk_ceiling_mult: 85.0,
            funded_sdk_approved: false,
            fee_canary_approved: false,
            max_parallel: 1,
            max_attempts_per_day: 24,
            env: BTreeMap::new(),
        };
        let c = FleetConfig {
            root: PathBuf::from("/tmp/x"),
            staging: true,
            dry_run: false,
            no_spend: false,
            confirm_spend: false,
            dashboard_port: 18080,
            dashboard_bind: "127.0.0.1".into(),
            loop_interval_secs: 120,
            rpc_url: String::new(),
            rpc_urls: Vec::new(),
            guards: Guards::default(),
            agents: vec![mk(1, "5AAA"), mk(2, "5BBB")],
        };
        assert!(c.is_fleet_address("5AAA"), "own address excluded");
        assert!(c.is_fleet_address("5BBB"), "friend address excluded");
        assert!(!c.is_fleet_address("5CCC"), "external miner allowed");
        assert!(!c.is_fleet_address(""), "empty never matches");
    }
}
