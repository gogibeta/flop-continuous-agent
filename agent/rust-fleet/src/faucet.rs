//! Faucet state machine: pure transitions ported from claim-async-faucet.mjs
//! (parseOutcome) + faucet-loop.sh (egress/nonce/pace rules). Phase 2:
//! execution is per-agent selectable (node bridge | shadow | native Rust
//! signing+POST in faucet_native.rs); this module still only decides.
//! The receipt is a bearer token: never logged, never printed.
use crate::util::{flop_amount, iso_utc, json_f64, parse_iso};
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub const CLAIM_URL: &str = "https://faucet.flop.network/v1/testnet/agent-claims";
pub const GENESIS_HASH: &str =
    "0x918abd58fb16306b30ef3886514cfaebffecb4de43e82b6f8ec4795c43cfd800";
pub const IP_LOCK_REASONS: [&str; 4] = [
    "ip_cooldown",
    "ip_range_cooldown",
    "ip_funded",
    "ip_rate_limit",
];
pub const STATUS_URL: &str = "https://faucet.flop.network/v1/testnet/agent-claims/status";
/// Per-IP faucet budget (verified live 17 Dec 2026): 3 grants/day per
/// IP, 20/day per IP range, 10s cooldown between grants. Exhausting
/// it (`ip_daily_budget` / `ip_range_daily_budget`) is NOT an ip-lock:
/// the agent parks on the SAME nonce + SAME egress until a slot frees
/// (nextFreeAt/nextEligibleAt/retry-after). Proxy rotation to evade
/// the cap is prohibited — proxies stay claim-only egress for a
/// genuinely ip-locked direct route (ip_cooldown class above).
pub const IP_GRANTS_PER_DAY: u32 = 3;
pub const IP_RANGE_GRANTS_PER_DAY: u32 = 20;
pub const IP_GRANT_COOLDOWN_SECS: i64 = 10;
pub fn is_ip_daily_budget(reason: &str) -> bool {
    matches!(reason, "ip_daily_budget" | "ip_range_daily_budget")
}
/// Park duration for an exhausted IP budget: honour the server's
/// next-free/next-eligible instant when present, else retry-after,
/// floored at the 10s grant cooldown and capped at 24h (a daily
/// budget always frees within a day). Pure; `now` is epoch secs.
pub fn ip_budget_park_secs(o: &Outcome, now: i64) -> i64 {
    let next = [o.next_free_at.as_deref(), o.next_eligible_at.as_deref()]
        .into_iter()
        .flatten()
        .filter_map(parse_iso)
        .map(|t| t - now)
        .filter(|d| *d > 0)
        .max()
        .unwrap_or(0);
    next.max(o.retry_after_secs)
        .clamp(IP_GRANT_COOLDOWN_SECS, 86_400)
}

/// Per-agent faucet execution mode (Phase 2 feature flag).
/// Resolution: state/faucet_native_mode file (per agent, read every
/// shot so rollout/rollback needs no daemon restart) wins over env
/// FLOP_FAUCET_MODE; absent/invalid => Node (default until canary).
/// Shadow = native unlock+sign computed and hash-compared, Node bridge
/// still sends. Native = Rust signs+POSTs/polls, bridge not spawned
/// for the claim (pre-POST keystore failure falls back to Node loudly).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FaucetMode {
    Node,
    Shadow,
    Native,
}
impl FaucetMode {
    pub fn parse(s: &str) -> Option<FaucetMode> {
        match s.trim().to_lowercase().as_str() {
            "node" => Some(FaucetMode::Node),
            "shadow" => Some(FaucetMode::Shadow),
            "native" => Some(FaucetMode::Native),
            _ => None,
        }
    }
    pub fn label(&self) -> &'static str {
        match self {
            FaucetMode::Node => "node",
            FaucetMode::Shadow => "shadow",
            FaucetMode::Native => "native",
        }
    }
}
pub fn resolve_mode(flag_file: Option<&str>, env: Option<&str>) -> FaucetMode {
    flag_file
        .and_then(FaucetMode::parse)
        .or_else(|| env.and_then(FaucetMode::parse))
        .unwrap_or(FaucetMode::Node)
}

/// Bridge validStatusUrl: only the exact faucet status endpoint is
/// trusted from a response body; anything else falls back to STATUS_URL.
pub fn valid_status_url(v: Option<&str>) -> String {
    if let Some(u) = v {
        if let Some(rest) = u.strip_prefix("https://faucet.flop.network") {
            if rest == "/v1/testnet/agent-claims/status"
                || rest.starts_with("/v1/testnet/agent-claims/status?")
                || rest.starts_with("/v1/testnet/agent-claims/status#")
            {
                return u.to_string();
            }
        }
    }
    STATUS_URL.to_string()
}

/// Bridge nextAtMs: max(nextEligibleAt, nextFreeAt, now+retry).
pub fn next_at_ms(
    retry_after_secs: i64,
    next_eligible_at: Option<&str>,
    next_free_at: Option<&str>,
    now_ms: i64,
) -> i64 {
    let e = next_eligible_at.and_then(parse_iso).unwrap_or(0) * 1000;
    let f = next_free_at.and_then(parse_iso).unwrap_or(0) * 1000;
    let r = if retry_after_secs > 0 {
        now_ms + retry_after_secs * 1000
    } else {
        0
    };
    e.max(f).max(r)
}

pub fn is_ip_lock(reason: &str) -> bool {
    IP_LOCK_REASONS.contains(&reason)
}

pub const LIMITS_URL: &str = "https://faucet.flop.network/limits";
/// Parse /limits funded flag (16 Dec opt): faucet.funded bool.
/// Audit: treasury low_balance (4985/5000, funded:false) while the
/// fleet fired 13,968 shots for 0 grants. None = unreadable shape
/// (caller keeps shooting at normal pace; never invent funded).
pub fn parse_limits_funded(v: &Value) -> Option<bool> {
    v.get("faucet")
        .and_then(|f| f.get("funded"))
        .and_then(|x| x.as_bool())
}
/// /limits unreadable backoff: after 3 consecutive unreadable
/// reads (HTTP failure or unparseable shape — failures are not
/// cached, so every shot refetched and hammered a down endpoint),
/// back off 300s. A readable limits resets the count. Queued
/// receipt polls are exempt (caller).
pub const LIMITS_UNREADABLE_LIMIT: u32 = 3;
pub const LIMITS_UNREADABLE_BACKOFF_SECS: i64 = 300;
pub fn limits_unreadable_backoff(consecutive_failures: u32) -> Option<i64> {
    if consecutive_failures >= LIMITS_UNREADABLE_LIMIT {
        Some(LIMITS_UNREADABLE_BACKOFF_SECS)
    } else {
        None
    }
}
/// Per-IP grant cap is 3/day (perClient.ipGrantsPerDay): grant
/// priority is the funded-sdk-approved agents (own run-loop
/// FUNDED_SDK_APPROVED=1, discovered — never hardcoded agent
/// numbers) plus ONE rotating non-approved agent per UTC day,
/// chosen from the discovered fleet. Fleet-agnostic: works
/// for 1..N agents, contiguous or not; total priority slots
/// never exceed the 3/day IP cap (approved list is truncated
/// to 2 when a rotating slot exists, else 3). Everyone else
/// shoots slower instead of racing the same IP cap. Proxy
/// rotation is NOT used to multiply grants — only when the
/// direct egress is ip-locked (existing decide() rule).
pub fn priority_agents(day_number: i64, approved: &[u32], all: &[u32]) -> Vec<u32> {
    let mut approved_sorted: Vec<u32> = approved
        .iter()
        .copied()
        .filter(|n| all.contains(n))
        .collect();
    approved_sorted.sort_unstable();
    approved_sorted.dedup();
    let others: Vec<u32> = all
        .iter()
        .copied()
        .filter(|n| !approved_sorted.contains(n))
        .collect();
    let mut out: Vec<u32> = approved_sorted.iter().take(2).copied().collect();
    if !others.is_empty() {
        let idx = day_number.rem_euclid(others.len() as i64) as usize;
        out.push(others[idx]);
    } else {
        out.extend(approved_sorted.iter().skip(2).take(1).copied());
    }
    out.truncate(3);
    out
}
pub fn faucet_priority(agent_num: u32, day_number: i64, approved: &[u32], all: &[u32]) -> bool {
    priority_agents(day_number, approved, all).contains(&agent_num)
}
/// Priority rank (0-based) for stagger/pacing, None = not priority.
pub fn faucet_priority_rank(
    agent_num: u32,
    day_number: i64,
    approved: &[u32],
    all: &[u32],
) -> Option<usize> {
    priority_agents(day_number, approved, all)
        .iter()
        .position(|n| *n == agent_num)
}
/// Minimum seconds between shots per agent when funded: priority
/// staggered by rank (30/45/60s), others 30 min. When
/// funded:false the caller backs off 5 min fleet-wide.
pub fn faucet_min_interval_secs(
    agent_num: u32,
    day_number: i64,
    approved: &[u32],
    all: &[u32],
) -> i64 {
    match faucet_priority_rank(agent_num, day_number, approved, all) {
        Some(0) => 30,
        Some(1) => 45,
        Some(_) => 60,
        None => 180, // #139 was 600 (#127: 1800): busy admission is a lottery, eligible non-priority starved
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ClaimKind {
    Queued,
    Granted,
    Refused,
    Unknown,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub kind: ClaimKind,
    pub http_status: i64,
    pub reason: String,
    pub reason_code: String,
    pub queue: String,
    pub action: String,
    pub retry_after_secs: i64,
    pub next_eligible_at: Option<String>,
    pub next_free_at: Option<String>,
    pub reusable: bool,
    pub receipt: Option<String>,
    pub amount_flop: Option<f64>,
    pub tx_hash: Option<String>,
}
impl Outcome {
    /// Public JSON shape the shell loop parses (no receipt/signature).
    pub fn public_json(&self, claim_status: &str) -> Value {
        json!({
            "ok": self.kind == ClaimKind::Granted,
            "status": if self.kind == ClaimKind::Granted { 200 } else { self.http_status },
            "reason": if self.kind == ClaimKind::Granted { "grant".to_string() } else { self.reason.clone() },
            "reasonCode": self.reason_code,
            "queue": self.queue,
            "action": self.action,
            "amount_flop": self.amount_flop.map(|a| json!(a)).unwrap_or(json!("")),
            "retry_after_seconds": self.retry_after_secs,
            "claim_status": claim_status,
            "reusable": self.reusable,
            "next_eligible_at": self.next_eligible_at.clone().unwrap_or_default(),
            "next_free_at": self.next_free_at.clone().unwrap_or_default(),
        })
    }
}

pub fn valid_receipt(v: &str) -> bool {
    (8..=256).contains(&v.len()) && !v.chars().any(|c| c.is_whitespace())
}
fn normalize_reason(v: Option<&Value>) -> String {
    let s = match v.and_then(|x| x.as_str()) {
        Some(s) => s.trim().to_lowercase().replace([' ', '-'], "_"),
        None => return String::new(),
    };
    if !s.is_empty()
        && s.len() <= 80
        && s.chars().next().map(|c| c.is_ascii_lowercase()).unwrap_or(false)
        && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    {
        s
    } else {
        String::new()
    }
}
fn first<'a>(vals: &[Option<&'a Value>]) -> Option<&'a Value> {
    vals.iter()
        .copied()
        .flatten()
        .find(|v| !v.is_null() && v.as_str().map(|s| !s.is_empty()).unwrap_or(true))
}
fn iso_or_null(v: Option<&Value>) -> Option<String> {
    match v {
        Some(Value::Number(n)) => {
            let n = n.as_f64()?;
            let secs = if n > 1e12 { (n / 1000.0) as i64 } else { n as i64 };
            Some(iso_utc(secs))
        }
        Some(Value::String(s)) => parse_iso(s).map(iso_utc),
        _ => None,
    }
}

/// Port of parseOutcome(res, isPoll, savedReceipt).
pub fn parse_outcome(
    http_status: i64,
    data: &Value,
    retry_after_header: i64,
    is_poll: bool,
    saved_receipt: Option<&str>,
) -> Outcome {
    let d = if data.is_object() { data } else { &Value::Null };
    let details = d.get("details").filter(|v| v.is_object()).cloned().unwrap_or(json!({}));
    let error_obj = d.get("error").filter(|v| v.is_object()).cloned().unwrap_or(json!({}));
    let retry_raw = first(&[
        d.get("retryAfterSeconds"),
        d.get("retry_after_seconds"),
        d.get("retryAfter"),
        d.get("retry_after"),
        details.get("retryAfterSeconds"),
        details.get("retry_after_seconds"),
        details.get("retryAfter"),
        details.get("retry_after"),
        error_obj.get("retryAfterSeconds"),
        error_obj.get("retry_after_seconds"),
    ])
    .and_then(json_f64)
    .unwrap_or(0.0) as i64;
    let mut retry = retry_after_header.max(retry_raw);
    let next_eligible_at = iso_or_null(first(&[
        d.get("nextEligibleAt"),
        d.get("next_eligible_at"),
        details.get("nextEligibleAt"),
        details.get("next_eligible_at"),
        error_obj.get("nextEligibleAt"),
        error_obj.get("next_eligible_at"),
    ]));
    let next_free_at = iso_or_null(first(&[
        d.get("nextFreeAt"),
        d.get("next_free_at"),
        details.get("nextFreeAt"),
        details.get("next_free_at"),
        error_obj.get("nextFreeAt"),
        error_obj.get("next_free_at"),
    ]));
    let error_str = d.get("error").filter(|v| v.is_string());
    let reason_code = normalize_reason(first(&[
        d.get("reasonCode"),
        d.get("reason_code"),
        d.get("reason"),
        d.get("code"),
        details.get("reasonCode"),
        details.get("reason_code"),
        details.get("reason"),
        details.get("code"),
        error_obj.get("reasonCode"),
        error_obj.get("reason_code"),
        error_obj.get("reason"),
        error_obj.get("code"),
        error_str,
    ]));
    let reason = if reason_code.is_empty() {
        "unknown".to_string()
    } else {
        reason_code.clone()
    };
    let queue = first(&[d.get("queue"), details.get("queue"), error_obj.get("queue")])
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let action = first(&[d.get("action"), details.get("action"), error_obj.get("action")])
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let status = first(&[d.get("status"), d.get("state"), details.get("status")])
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_lowercase();
    let receipt = first(&[
        d.get("receipt"),
        d.get("receiptToken"),
        d.get("receipt_token"),
        details.get("receipt"),
    ])
    .and_then(|v| v.as_str())
    .filter(|r| valid_receipt(r))
    .map(String::from);
    let amount = first(&[
        d.get("amount"),
        d.get("amountFlop"),
        d.get("grantFlop"),
        details.get("amount"),
    ])
    .and_then(flop_amount);
    let tx_hash = first(&[
        d.get("txHash"),
        d.get("tx_hash"),
        d.get("hash"),
        details.get("txHash"),
        details.get("tx_hash"),
    ])
    .and_then(|v| v.as_str())
    .map(String::from);

    let base = |kind: ClaimKind, reusable: bool, retry: i64, receipt: Option<String>| Outcome {
        kind,
        http_status,
        reason: reason.clone(),
        reason_code: reason_code.clone(),
        queue: queue.clone(),
        action: action.clone(),
        retry_after_secs: retry,
        next_eligible_at: next_eligible_at.clone(),
        next_free_at: next_free_at.clone(),
        reusable,
        receipt,
        amount_flop: amount,
        tx_hash: tx_hash.clone(),
    };

    if receipt.is_some()
        && (http_status == 202
            || status == "queued"
            || status == "pending"
            || reason_code == "already_queued")
    {
        return base(ClaimKind::Queued, false, if retry == 0 { 30 } else { retry }, receipt);
    }
    if is_poll
        && saved_receipt.map(valid_receipt).unwrap_or(false)
        && (status == "queued" || status == "pending" || reason_code == "already_queued")
    {
        return base(
            ClaimKind::Queued,
            false,
            if retry == 0 { 30 } else { retry },
            saved_receipt.map(String::from),
        );
    }
    if http_status == 200
        && (d.get("success").and_then(|v| v.as_bool()) == Some(true)
            || ["included", "finalized", "finalised", "grant", "granted", "paid"].contains(&status.as_str()))
    {
        let mut o = base(ClaimKind::Granted, false, 0, None);
        o.reason = "grant".to_string();
        return o;
    }
    if is_poll
        && saved_receipt.map(valid_receipt).unwrap_or(false)
        && (http_status == 429 || (http_status == 503 && queue == "busy"))
    {
        return base(
            ClaimKind::Queued,
            false,
            if retry == 0 { 30 } else { retry },
            saved_receipt.map(String::from),
        );
    }
    // #139 poll with a live receipt: SDK keeps reconciling on every
    // error except definitive refusals. A transient CF 401/403/404 on
    // /status must not delete a queued receipt (double-claim risk).
    if is_poll && saved_receipt.map(valid_receipt).unwrap_or(false) {
        let definitive = ["agent_spend_missing","nonce_reused","transfer_failed",
            "transfer_preparation_failed","invalid_signature","signature_invalid",
            "invalid_address","address_invalid","not_eligible","ineligible"]
            .contains(&reason_code.as_str());
        if !definitive {
            return base(ClaimKind::Unknown, true, if retry==0 {30} else {retry},
                saved_receipt.map(String::from));
        }
    }
    let reusable = (reason_code == "faucet_busy" && queue == "busy")
        || reason_code == "daily_cap"
        || reason_code == "agent_daily_cap"
        || http_status == 429
        || ["ip_cooldown", "ip_range_cooldown", "ip_funded", "addr_rate_limit"]
            .contains(&reason_code.as_str())
        || is_ip_daily_budget(&reason_code);
    let terminal_reasons = [
        "agent_spend_missing",
        "ip_daily_budget",
        "ip_range_daily_budget",
        "daily_cap",
        "agent_daily_cap",
        "nonce_reused",
        "transfer_failed",
        "transfer_preparation_failed",
        "signing_held",
        "invalid_signature",
        "signature_invalid",
        "invalid_address",
        "address_invalid",
        "not_eligible",
        "ineligible",
    ];
    let is_terminal = terminal_reasons.contains(&reason_code.as_str())
        || reason_code == "faucet_busy"
        || http_status == 429
        || ((400..500).contains(&http_status) && http_status != 408)
        || (http_status == 502 && reason_code == "transfer_failed");
    if is_terminal {
        if retry == 0 {
            retry = match reason_code.as_str() {
                "agent_spend_missing" => 300,
                "agent_daily_cap" => {
                    if next_eligible_at.is_some() {
                        30
                    } else {
                        3600
                    }
                }
                "daily_cap" => {
                    if next_free_at.is_some() {
                        30
                    } else {
                        300
                    }
                }
                // IP budget exhausted: park until the slot frees;
                // nextAt (nextFree/nextEligible) carries the instant,
                // retry is only the wake cadence floor.
                "ip_daily_budget" | "ip_range_daily_budget" => {
                    if next_free_at.is_some() || next_eligible_at.is_some() {
                        30
                    } else {
                        3600
                    }
                }
                _ if http_status == 401 => 3600,
                _ if http_status == 429 => 60,
                _ => 30,
            };
        }
        return base(ClaimKind::Refused, reusable, retry, None);
    }
    if retry == 0 {
        retry = match reason_code.as_str() {
            "low_balance" => 300,
            "signing_held" | "transfer_preparation_failed" | "indexer_unavailable" => 60,
            _ => 30,
        };
    }
    base(ClaimKind::Unknown, true, retry, receipt)
}

/// Persisted claim row (state/faucet_claim.json), same field names as master.
/// Receipt lives only here (mode 600), never in logs.
#[derive(Debug, Clone, PartialEq)]
pub struct ClaimState {
    pub address: String,
    pub nonce: String,
    pub status: String, // queued|refused|unknown|submitted_unknown
    pub reason: String,
    pub reusable: bool,
    pub receipt: Option<String>,
    pub next_at_epoch: Option<i64>,
    pub retry_after_secs: i64,
}
impl ClaimState {
    pub fn from_json(v: &Value) -> Option<ClaimState> {
        if !v.is_object() {
            return None;
        }
        Some(ClaimState {
            address: v.get("address").and_then(|x| x.as_str()).unwrap_or("").into(),
            nonce: v
                .get("nonce")
                .map(|x| match x {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                })
                .unwrap_or_default(),
            status: v.get("status").and_then(|x| x.as_str()).unwrap_or("").into(),
            reason: v.get("reason").and_then(|x| x.as_str()).unwrap_or("").into(),
            reusable: v.get("reusable").and_then(|x| x.as_bool()).unwrap_or(false),
            receipt: v
                .get("receipt")
                .and_then(|x| x.as_str())
                .filter(|r| valid_receipt(r))
                .map(String::from),
            next_at_epoch: v
                .get("nextAt")
                .and_then(|x| x.as_str())
                .and_then(parse_iso),
            retry_after_secs: v
                .get("retryAfterSeconds")
                .and_then(json_f64)
                .unwrap_or(30.0) as i64,
        })
    }
    pub fn in_flight(&self) -> bool {
        self.status == "queued"
            || (self.status == "refused" && self.reusable && !self.nonce.is_empty())
            || ((self.status == "unknown" || self.status == "submitted_unknown")
                && !self.nonce.is_empty())
    }
    pub fn nonce_to_reuse(&self) -> Option<&str> {
        if (self.status == "refused" && self.reusable)
            || self.status == "unknown"
            || self.status == "submitted_unknown"
        {
            if self.nonce.is_empty() {
                None
            } else {
                Some(&self.nonce)
            }
        } else {
            None
        }
    }
}

/// Next nonce: ms epoch, strictly greater than previous (persisted before POST).
pub fn next_nonce(now_ms: i64, prev: Option<i64>) -> i64 {
    match prev {
        Some(p) if now_ms <= p => p + 1,
        _ => now_ms,
    }
}

/// What the faucet loop should do next, given claim state + egress state.
/// Pure: no I/O, no sleeping — the driver executes and paces (>=30s floor).
#[derive(Debug, Clone, PartialEq)]
pub enum FaucetAction {
    Wait { secs: i64, why: String },
    PollReceipt { egress: String },
    Submit { nonce: String, egress: String, reuse: bool },
}
#[derive(Debug, Clone, Default)]
pub struct EgressState {
    pub sticky_key: String, // "direct" or "host:port" or ""
    pub direct_blocked_until: i64,
    pub blocked_until: i64, // faucet_blocked_until (grant/spend-missing/401)
}
pub fn decide(
    claim: Option<&ClaimState>,
    egress: &EgressState,
    proxy_cooled: &dyn Fn(&str) -> bool,
    proxy_available: bool, // a random non-cooled proxy exists
    fresh_nonce: &str,
    now: i64,
) -> FaucetAction {
    if egress.blocked_until > now {
        // Full backoff (was capped 60s): spend-missing locked agents
        // cannot grant until they settle, so re-shooting the Node
        // claim bridge every ~90s was the fleet's dominant CPU sink.
        // Driver wakes early if refill flips unlocked (settle proof).
        return FaucetAction::Wait {
            secs: (egress.blocked_until - now).min(300),
            why: "faucet backoff".into(),
        };
    }
    if let Some(c) = claim {
        if let Some(next) = c.next_at_epoch {
            if next > now {
                return FaucetAction::Wait {
                    secs: (next - now).min(300),
                    why: "claim nextAt".into(),
                };
            }
        }
    }
    let in_flight = claim.map(|c| c.in_flight()).unwrap_or(false);
    let direct_locked = egress.direct_blocked_until > now;
    // Sticky egress is absolute for in-flight/reusable claims: wait for the
    // same egress rather than breaking same-nonce+same-egress.
    let mut chosen_egress = "direct".to_string();
    if in_flight && !egress.sticky_key.is_empty() {
        if egress.sticky_key != "direct" {
            if proxy_cooled(&egress.sticky_key) {
                return FaucetAction::Wait {
                    secs: 60,
                    why: format!("sticky proxy {} cooled — waiting for same egress", egress.sticky_key),
                };
            }
            chosen_egress = egress.sticky_key.clone();
        } else if direct_locked {
            return FaucetAction::Wait {
                secs: 60,
                why: "sticky direct egress ip-locked — waiting for same egress".into(),
            };
        }
    } else if direct_locked {
        if !proxy_available {
            return FaucetAction::Wait {
                secs: (egress.direct_blocked_until - now).clamp(1, 300),
                why: "direct IP locked and all proxies cooled".into(),
            };
        }
        chosen_egress = "proxy-random".to_string(); // driver resolves to host:port
    }
    if let Some(c) = claim {
        if c.status == "queued" {
            return FaucetAction::PollReceipt { egress: chosen_egress };
        }
        if let Some(nonce) = c.nonce_to_reuse() {
            return FaucetAction::Submit {
                nonce: nonce.to_string(),
                egress: chosen_egress,
                reuse: true,
            };
        }
    }
    FaucetAction::Submit {
        nonce: fresh_nonce.to_string(),
        egress: chosen_egress,
        reuse: false,
    }
}

/// Post-shot bookkeeping decision (faucet-loop.sh tail). Pure.
#[derive(Debug, Clone, PartialEq)]
pub struct PostShot {
    pub wait_secs: i64, // pace floor applied by caller (>=30 + jitter)
    pub cool_egress_secs: Option<i64>, // ip_* 429 only
    pub block_direct_secs: Option<i64>,
    pub blocked_until_delta: Option<i64>, // faucet_blocked_until = now+delta
    pub needs_spend: bool,
    pub release_sticky: bool,
    pub grant: bool,
    pub ip_daily_budget: bool, // park same nonce+egress; never rotate
}
pub fn post_shot(o: &Outcome, via_proxy: bool) -> PostShot {
    let mut p = PostShot {
        wait_secs: 30,
        cool_egress_secs: None,
        block_direct_secs: None,
        blocked_until_delta: None,
        needs_spend: false,
        release_sticky: false,
        grant: false,
        ip_daily_budget: false,
    };
    if o.kind == ClaimKind::Granted && o.http_status == 200 {
        p.grant = true;
        p.release_sticky = true;
        p.wait_secs = 300;
        // Per-agent cooldown is 86,400s: park the faucet for the
        // full day. Parking only 300s (pre-#84) let a just-granted
        // agent re-compete for the shared 3-grants/IP/day budget
        // against priority agents still waiting for their first
        // grant of the day (live 17 Dec: agent-01 granted 03:28Z,
        // resubmitting from 03:33Z while 06/10 were faucet_busy).
        p.blocked_until_delta = Some(86_400);
        return p;
    }
    // Terminal non-reusable refusals release sticky egress.
    if o.kind == ClaimKind::Refused && !o.reusable {
        p.release_sticky = true;
    }
    // Local/unknown errors (status 0): never cool proxy, keep egress.
    if o.http_status == 0 {
        p.release_sticky = false;
        p.wait_secs = 30;
        return p;
    }
    let retry = if o.retry_after_secs > 0 { o.retry_after_secs } else { 30 };
    if is_ip_daily_budget(&o.reason_code) {
        // Distinct from ip_cooldown: budget exhaustion must NOT cool
        // the egress, block direct, or release sticky (all three would
        // rotate to a proxy = evading the per-IP cap). Park this
        // agent on same nonce + same egress until a slot frees;
        // engine sets blocked_until from ip_budget_park_secs.
        p.ip_daily_budget = true;
        p.release_sticky = false;
        p.wait_secs = retry.clamp(30, 300);
        return p;
    }
    if o.http_status == 429 {
        if is_ip_lock(&o.reason_code) {
            let cd = retry.clamp(30, 86_400);
            if via_proxy {
                p.cool_egress_secs = Some(cd);
            } else {
                p.block_direct_secs = Some(cd);
            }
            p.release_sticky = true;
            p.wait_secs = 30;
        } else {
            // addr/shared/wallet cap: same nonce+egress, honour retry (cap 300)
            p.wait_secs = retry.clamp(30, 300);
        }
        return p;
    }
    if o.reason_code == "agent_spend_missing" {
        let wait = retry.max(300);
        p.blocked_until_delta = Some(wait);
        p.needs_spend = true;
        p.wait_secs = 30;
        return p;
    }
    if o.http_status == 403 {
        if !o.reusable {
            // Terminal 403: hard backoff (16 Dec opt) — re-shooting
            // a non-reusable refusal only burns the shared IP budget.
            p.blocked_until_delta = Some(retry.max(3600));
            p.wait_secs = 300;
        } else {
            p.wait_secs = retry;
        }
        return p;
    }
    if o.http_status == 401 {
        p.blocked_until_delta = Some(3600);
        p.wait_secs = 30;
        return p;
    }
    if o.http_status == 503 || o.reason_code == "faucet_busy" {
        p.wait_secs = retry.clamp(30, 300);
        return p;
    }
    p.wait_secs = retry;
    p
}

/// Seconds left in the per-agent 24h grant cooldown, if any.
/// Covers grants recorded before the post_shot park existed
/// (last_grant state), so a deploy parks a just-granted agent
/// immediately instead of only after its next grant.
pub fn grant_cooldown_remaining(last_grant: i64, now: i64) -> Option<i64> {
    if last_grant > 0 && last_grant <= now && now - last_grant < 86_400 {
        Some(86_400 - (now - last_grant))
    } else {
        None
    }
}

/// Spend-missing park (#120): agent_spend_missing means no settled
/// miner-paid spend >=0.425 since the last grant, so NO claim can
/// grant until a session settles. Settling clears
/// state/faucet_needs_spend (state.rs save_fail_tracker), so park
/// shots while the flag is fresh instead of hammering faucet_busy
/// every ~35s (agent-10: 965 busy shots 20 Dec). Bounded 6h
/// recheck so an externally-settled spend is still discovered.
pub const NEEDS_SPEND_PARK_SECS: i64 = 21_600;
pub fn needs_spend_park_remaining(needs_spend_at: i64, now: i64) -> Option<i64> {
    if needs_spend_at > 0 && needs_spend_at <= now && now - needs_spend_at < NEEDS_SPEND_PARK_SECS {
        Some(NEEDS_SPEND_PARK_SECS - (now - needs_spend_at))
    } else {
        None
    }
}

/// Grant verification: strict ok+200 already checked; require balance delta
/// evidence (amount>=half present, or +0.1 delta, or unknown pre + positive).
pub fn grant_verified(pre_balance: Option<f64>, free_now: Option<f64>, amount: Option<f64>) -> bool {
    // #131: unreadable = unknown, never verified (phantom park);
    // unknown pre-balance cannot verify on absolute balance
    // (already-funded wallet passes with no grant). Delta only.
    let (pre, free) = match (pre_balance, free_now) {
        (Some(pre), Some(free)) if pre.is_finite() && free.is_finite() => (pre, free),
        _ => return false,
    };
    free - pre >= amount.map(|a| (a * 0.5).max(0.1)).unwrap_or(0.1)
}
/// #131 pending-verification reconciliation bound: keep verifying
/// a reported grant for up to 1h; no fresh claim meanwhile. After
/// expiry with a readable balance and no delta, proven-not-granted
/// (bounded) and a fresh claim may proceed.
pub const GRANT_VERIFY_PENDING_SECS: i64 = 3600;
pub fn grant_verify_expired(since: i64, now: i64) -> bool {
    since > 0 && now - since >= GRANT_VERIFY_PENDING_SECS
}

/// Random non-cooled proxy choice (claim-only). Cooldown keys are host:port.
pub fn choose_proxy(
    proxies: &[String],
    cooldowns: &BTreeMap<String, i64>,
    now: i64,
    rand_idx: usize,
) -> Option<String> {
    let avail: Vec<&String> = proxies
        .iter()
        .filter(|p| {
            let key = p.rsplit('@').next().unwrap_or(p);
            cooldowns.get(key).map(|u| *u <= now).unwrap_or(true)
        })
        .collect();
    if avail.is_empty() {
        None
    } else {
        Some(avail[rand_idx % avail.len()].clone())
    }
}
pub fn proxy_key(proxy: &str) -> &str {
    proxy.rsplit('@').next().unwrap_or(proxy)
}
/// Backoff on repeated faucet_busy. #123 exponential to 600s
/// stopped 35s hammering but #127 audit: queue slots go to
/// whoever retries at the server Retry-After hint (~30-45s);
/// at 600s our eligible agents retried ~15x slower than the
/// hint and grants landed for others for days (streaks 27-84,
/// pendingGrants draining/regrowing, usedFlop rising). Cap at
/// 90s: hint honoured, >=30s cadence floor kept, no hammering.
pub fn faucet_busy_backoff_secs(streak: u32, retry_hint_secs: i64) -> i64 {
    if streak == 0 {
        return retry_hint_secs.clamp(30, 60);
    }
    let base = retry_hint_secs.max(30); // #139 honour hint (was 45 floor, lost slots)
    let shift = (streak - 1).min(10);
    base.saturating_mul(1i64 << shift).clamp(30, 60)
}
pub fn is_faucet_busy(o: &Outcome) -> bool {
    o.http_status == 503 || o.reason_code == "faucet_busy"
}

/// Pace: never faster than 30s, jitter only lengthens.
/// Thread sleep between faucet shots: honour the computed wait
/// (backoff/retry-after) with the 30s pace floor, capped at 300s so
/// heartbeat/state re-decision stays fresh on long caps.
pub fn sleep_secs(wait_secs: i64) -> u64 {
    // Cap 600s (#123) so faucet_busy exponential backoff can
    // actually reach its 10-min ceiling; refill-unlock wake in
    // main.rs still interrupts long sleeps.
    wait_secs.clamp(30, 600) as u64
}
pub fn pace_secs(requested: i64, jitter: i64) -> i64 {
    requested.max(30) + jitter.clamp(0, 10)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn outcome(status: i64, body: Value) -> Outcome {
        parse_outcome(status, &body, 0, false, None)
    }
    #[test]
    fn faucet_busy_exponential_backoff() {
        // #127: 45 -> 90 cap (was 600: lost queue slots vs hint)
        assert_eq!(faucet_busy_backoff_secs(1, 45), 45);
        assert_eq!(faucet_busy_backoff_secs(2, 45), 60);
        assert_eq!(faucet_busy_backoff_secs(3, 45), 60);
        assert_eq!(faucet_busy_backoff_secs(99, 45), 60);
        assert_eq!(faucet_busy_backoff_secs(1, 0), 30, "floor when hint missing");
        assert_eq!(faucet_busy_backoff_secs(1, 30), 30, "#139 hint honoured");
        let busy = outcome(503, json!({"reason":"faucet_busy","queue":"busy","retryAfterSeconds":45}));
        assert!(is_faucet_busy(&busy));
        // #139 signing_held / transfer_preparation_failed are definitive
        // refusals (SDK faucet.js): fresh nonce next, not same-nonce loop
        for r in ["signing_held","transfer_preparation_failed"] {
            let o = outcome(503, json!({"reason":r}));
            assert_eq!(o.kind, ClaimKind::Refused, "{r}");
            assert!(!o.reusable, "{r} fresh nonce");
        }
        // #139 poll transient 403 keeps receipt; definitive poll refusal drops it
        let o = parse_outcome(403, &json!({"reason":"forbidden"}), 0, true, Some("rcpt-12345678"));
        assert_eq!(o.kind, ClaimKind::Unknown);
        assert_eq!(o.receipt.as_deref(), Some("rcpt-12345678"));
        let o = parse_outcome(403, &json!({"reason":"agent_spend_missing"}), 0, true, Some("rcpt-12345678"));
        assert_eq!(o.kind, ClaimKind::Refused);
        let ok = outcome(200, json!({"success":true}));
        assert!(!is_faucet_busy(&ok));
    }
    #[test]
    fn grant_verified_unknown_never_verified() {
        assert!(!grant_verified(Some(5.0), None, Some(10.0)), "unreadable != verified");
        assert!(!grant_verified(None, Some(100.0), Some(10.0)), "unknown pre, absolute balance");
        assert!(!grant_verified(Some(5.0), Some(5.0), Some(10.0)), "phantom no movement");
        assert!(grant_verified(Some(5.0), Some(15.0), Some(10.0)));
        assert!(grant_verify_expired(1000, 1000 + 3600));
        assert!(!grant_verify_expired(1000, 1000 + 3599));
    }
    #[test]
    fn needs_spend_park_bounds() {
        assert_eq!(needs_spend_park_remaining(0, 1000), None);
        assert_eq!(needs_spend_park_remaining(1000, 1000), Some(21_600));
        assert_eq!(needs_spend_park_remaining(1000, 1000 + 21_599), Some(1));
        assert_eq!(needs_spend_park_remaining(1000, 1000 + 21_600), None, "6h recheck shot allowed");
        assert_eq!(needs_spend_park_remaining(2000, 1000), None, "future ts ignored");
    }
    #[test]
    fn mode_flag_resolution() {
        assert_eq!(resolve_mode(None, None), FaucetMode::Node, "default node");
        assert_eq!(resolve_mode(Some("native\n"), None), FaucetMode::Native);
        assert_eq!(resolve_mode(Some("shadow"), Some("native")), FaucetMode::Shadow, "file wins");
        assert_eq!(resolve_mode(None, Some("native")), FaucetMode::Native);
        assert_eq!(resolve_mode(Some("garbage"), Some("shadow")), FaucetMode::Shadow);
        assert_eq!(resolve_mode(Some(""), Some("")), FaucetMode::Node);
        assert_eq!(FaucetMode::parse("NATIVE"), Some(FaucetMode::Native));
    }
    #[test]
    fn status_url_and_next_at() {
        assert_eq!(valid_status_url(None), STATUS_URL);
        assert_eq!(
            valid_status_url(Some("https://evil.example/v1/testnet/agent-claims/status")),
            STATUS_URL
        );
        assert_eq!(
            valid_status_url(Some("https://faucet.flop.network/v1/testnet/agent-claims/status?x=1")),
            "https://faucet.flop.network/v1/testnet/agent-claims/status?x=1"
        );
        assert_eq!(
            valid_status_url(Some("http://faucet.flop.network/v1/testnet/agent-claims/status")),
            STATUS_URL
        );
        let now = 1_765_000_000_000i64;
        assert_eq!(next_at_ms(30, None, None, now), now + 30_000);
        assert_eq!(
            next_at_ms(30, Some("2026-12-15T00:00:00Z"), None, now),
            parse_iso("2026-12-15T00:00:00Z").unwrap() * 1000
        );
        assert_eq!(next_at_ms(0, None, None, now), 0);
    }
    #[test]
    fn queue_busy_reusable_same_nonce() {
        let o = outcome(503, json!({"reason":"faucet_busy","queue":"busy","retryAfterSeconds":45}));
        assert_eq!(o.kind, ClaimKind::Refused);
        assert!(o.reusable, "queue busy -> resend unchanged");
        let o2 = outcome(503, json!({"reason":"faucet_busy","retryAfterSeconds":45}));
        assert!(!o2.reusable, "busy without queue -> higher nonce");
    }
    #[test]
    fn daily_cap_keep_nonce_terminal_fresh() {
        let o = outcome(429, json!({"reasonCode":"daily_cap","nextFreeAt":"2026-12-15T00:00:00Z"}));
        assert!(o.reusable);
        let o = outcome(400, json!({"reason":"nonce_reused"}));
        assert_eq!(o.kind, ClaimKind::Refused);
        assert!(!o.reusable);
        let o = outcome(403, json!({"reason":"agent_spend_missing"}));
        assert!(!o.reusable);
        assert_eq!(o.retry_after_secs, 300);
        let p = post_shot(&o, false);
        assert!(p.needs_spend);
        assert_eq!(p.blocked_until_delta, Some(300));
    }
    #[test]
    fn receipt_poll_and_grant() {
        let o = outcome(202, json!({"status":"queued","receipt":"rcpt-12345678"}));
        assert_eq!(o.kind, ClaimKind::Queued);
        // poll still pending keeps receipt even without receipt in body
        let o = parse_outcome(200, &json!({"status":"pending"}), 0, true, Some("rcpt-12345678"));
        assert_eq!(o.kind, ClaimKind::Queued);
        assert_eq!(o.receipt.as_deref(), Some("rcpt-12345678"));
        // poll 429 keeps receipt
        let o = parse_outcome(429, &json!({"reason":"addr_rate_limit"}), 0, true, Some("rcpt-12345678"));
        assert_eq!(o.kind, ClaimKind::Queued);
        let o = outcome(200, json!({"success":true,"amount":10}));
        assert_eq!(o.kind, ClaimKind::Granted);
        assert_eq!(o.amount_flop, Some(10.0));
        // grant parks faucet for the full per-agent 24h cooldown
        let p = post_shot(&o, false);
        assert!(p.grant);
        assert_eq!(p.blocked_until_delta, Some(86_400));
        assert_eq!(grant_cooldown_remaining(1000, 1000), Some(86_400));
        assert_eq!(grant_cooldown_remaining(1000, 1000 + 86_399), Some(1));
        assert_eq!(grant_cooldown_remaining(1000, 1000 + 86_400), None);
        assert_eq!(grant_cooldown_remaining(0, 1000), None);
        assert_eq!(grant_cooldown_remaining(2000, 1000), None, "future ts ignored");
        // planck amount normalised
        let o = outcome(200, json!({"success":true,"amount":"10000000000000000000"}));
        assert_eq!(o.amount_flop, Some(10.0));
    }
    #[test]
    fn ip_429_rotates_agent_429_does_not() {
        let o = outcome(429, json!({"reason":"ip_cooldown","retryAfterSeconds":900}));
        let p = post_shot(&o, true);
        assert_eq!(p.cool_egress_secs, Some(900));
        assert!(p.release_sticky);
        let p = post_shot(&o, false);
        assert_eq!(p.block_direct_secs, Some(900));
        let o = outcome(429, json!({"reason":"agent_daily_cap","retryAfterSeconds":900}));
        let p = post_shot(&o, true);
        assert_eq!(p.cool_egress_secs, None, "agent cap must not burn proxies");
        assert_eq!(p.wait_secs, 300);
        // status 0 local error: no cooling, keep egress
        let o = outcome(0, json!({"reason":"claim_lock_busy"}));
        let p = post_shot(&o, true);
        assert_eq!(p.cool_egress_secs, None);
        assert!(!p.release_sticky);
    }
    #[test]
    fn decide_sticky_and_reuse() {
        let claim = ClaimState::from_json(&json!({
            "address":"a","nonce":"123","status":"refused","reusable":true,
            "reason":"faucet_busy","nextAt":"2020-01-01T00:00:00Z"
        }))
        .unwrap();
        let egress = EgressState { sticky_key: "1.2.3.4:8080".into(), ..Default::default() };
        // sticky cooled -> wait, no fallthrough
        match decide(Some(&claim), &egress, &|_| true, true, "999", 1_765_000_000) {
            FaucetAction::Wait { .. } => {}
            other => panic!("expected wait, got {:?}", other),
        }
        // sticky available -> same nonce, same egress
        match decide(Some(&claim), &egress, &|_| false, true, "999", 1_765_000_000) {
            FaucetAction::Submit { nonce, egress, reuse } => {
                assert_eq!(nonce, "123");
                assert_eq!(egress, "1.2.3.4:8080");
                assert!(reuse);
            }
            other => panic!("{:?}", other),
        }
        // terminal claim -> fresh nonce
        let term = ClaimState::from_json(&json!({
            "address":"a","nonce":"123","status":"refused","reusable":false
        }))
        .unwrap();
        match decide(Some(&term), &EgressState::default(), &|_| false, false, "999", 1_765_000_000) {
            FaucetAction::Submit { nonce, reuse, .. } => {
                assert_eq!(nonce, "999");
                assert!(!reuse);
            }
            other => panic!("{:?}", other),
        }
        // queued -> poll
        let q = ClaimState::from_json(&json!({
            "address":"a","nonce":"123","status":"queued","receipt":"rcpt-12345678"
        }))
        .unwrap();
        assert!(matches!(
            decide(Some(&q), &EgressState::default(), &|_| false, false, "999", 1_765_000_000),
            FaucetAction::PollReceipt { .. }
        ));
    }
    #[test]
    fn grant_verify_and_proxy_and_pace() {
        assert!(grant_verified(Some(0.85), Some(10.85), Some(10.0)));
        assert!(!grant_verified(Some(0.85), Some(0.85), Some(10.0)), "phantom grant");
        assert!(!grant_verified(None, Some(1.0), None), "#131 unknown pre never verified");
        assert!(!grant_verified(Some(0.85), None, Some(10.0)), "#131 unreadable never verified");
        let proxies = vec!["u:p@1.1.1.1:80".to_string(), "u:p@2.2.2.2:80".to_string()];
        let mut cd = BTreeMap::new();
        cd.insert("1.1.1.1:80".to_string(), 2000i64);
        assert_eq!(choose_proxy(&proxies, &cd, 1000, 0).unwrap(), "u:p@2.2.2.2:80");
        cd.insert("2.2.2.2:80".to_string(), 2000i64);
        assert!(choose_proxy(&proxies, &cd, 1000, 0).is_none());
        assert_eq!(pace_secs(5, 0), 30);
        assert_eq!(sleep_secs(5), 30);
        assert_eq!(sleep_secs(120), 120);
        assert_eq!(sleep_secs(86_400), 600);
        assert_eq!(pace_secs(45, 10), 55);
        assert_eq!(next_nonce(100, Some(100)), 101);
        assert_eq!(next_nonce(200, Some(100)), 200);
    }
    #[test]
    fn limits_funded_priority_and_403_backoff() {
        assert_eq!(parse_limits_funded(&json!({"faucet":{"funded":false,"status":"low_balance"}})), Some(false));
        assert_eq!(parse_limits_funded(&json!({"faucet":{"funded":true}})), Some(true));
        assert_eq!(parse_limits_funded(&json!({"faucet":{}})), None);
        assert_eq!(parse_limits_funded(&json!({})), None);
        // unreadable backoff: 300s after 3 consecutive failures only
        assert_eq!(limits_unreadable_backoff(0), None);
        assert_eq!(limits_unreadable_backoff(2), None);
        assert_eq!(limits_unreadable_backoff(3), Some(300));
        assert_eq!(limits_unreadable_backoff(9), Some(300));
        // exactly 3 priority agents/day (per-IP cap): approved
        // agents + 1 rotating other, fleet-agnostic (no hardcodes)
        let all10: Vec<u32> = (1..=10).collect();
        let approved = vec![1, 6];
        for day in 0..16i64 {
            let pri = priority_agents(day, &approved, &all10);
            assert_eq!(pri.len(), 3, "day {day}");
            assert!(pri.contains(&1) && pri.contains(&6));
        }
        assert_ne!(priority_agents(0, &approved, &all10)[2], priority_agents(1, &approved, &all10)[2], "rotating slot rotates");
        assert_eq!(faucet_min_interval_secs(1, 0, &approved, &all10), 30);
        assert_eq!(faucet_min_interval_secs(6, 0, &approved, &all10), 45);
        assert_eq!(faucet_min_interval_secs(priority_agents(0, &approved, &all10)[2], 0, &approved, &all10), 60);
        let other = (1..=10).find(|n| !faucet_priority(*n, 0, &approved, &all10)).unwrap();
        assert_eq!(faucet_min_interval_secs(other, 0, &approved, &all10), 180); // #139
        // 5-agent and 7-agent fleets: same rule, no phantom numbers
        let all5 = vec![1, 6, 7, 8, 10];
        assert_eq!(priority_agents(0, &approved, &all5).len(), 3);
        let all7: Vec<u32> = (1..=7).collect();
        assert_eq!(priority_agents(0, &[1], &all7).len(), 2, "1 approved + 1 rotating");
        assert_eq!(priority_agents(0, &[], &all7).len(), 1, "no approved: rotating only");
        assert_eq!(priority_agents(0, &[1, 2, 3, 4], &all7).len(), 3, "IP cap truncates");
        // #101 eligible-only priority: caller passes only agents
        // not in grant cooldown / not parked. 19 Dec shape:
        // eligible [6,7,10] (01+08 cooldown), approved [1,6] ->
        // 06 plus one rotating friend shoot fast, nobody starves
        // behind a cooldown agent's idle slot.
        let eligible = vec![6, 7, 10];
        let pri = priority_agents(20_806, &approved, &eligible);
        assert_eq!(pri.len(), 2);
        assert!(pri.contains(&6));
        assert!(pri.contains(&7) || pri.contains(&10));
        assert_eq!(faucet_min_interval_secs(6, 20_806, &approved, &eligible), 30);
        // terminal 403 hard backoff; reusable 403 keeps retry pace
        let o = outcome(403, json!({"reason":"forbidden_terminal","retryAfterSeconds":60}));
        assert!(!o.reusable);
        let p = post_shot(&o, false);
        assert_eq!(p.blocked_until_delta, Some(3600));
        assert!(p.release_sticky);
    }
    #[test]
    fn ip_daily_budget_parks_same_nonce_egress_no_rotation() {
        // 429 budget shape: reusable (same nonce), NOT an ip-lock.
        let o = outcome(429, json!({"reasonCode":"ip_daily_budget","retryAfterSeconds":7200,
            "nextFreeAt":"2026-12-18T00:00:00Z"}));
        assert!(o.reusable, "same nonce kept");
        assert!(!is_ip_lock(&o.reason_code), "budget is not ip-lock rotation class");
        for via_proxy in [false, true] {
            let p = post_shot(&o, via_proxy);
            assert!(p.ip_daily_budget);
            assert_eq!(p.cool_egress_secs, None, "never cool egress (would rotate)");
            assert_eq!(p.block_direct_secs, None, "never block direct (would rotate)");
            assert!(!p.release_sticky, "sticky egress kept");
            assert_eq!(p.wait_secs, 300, "wake cadence capped, park is blocked_until");
        }
        // Park honours nextFreeAt over retry-after, capped 24h, floored 10s.
        let now = parse_iso("2026-12-17T12:00:00Z").unwrap();
        assert_eq!(ip_budget_park_secs(&o, now), 43_200);
        let o2 = outcome(403, json!({"reasonCode":"ip_range_daily_budget","retryAfterSeconds":900}));
        assert!(o2.reusable && post_shot(&o2, false).ip_daily_budget);
        assert_eq!(ip_budget_park_secs(&o2, now), 900);
        let o3 = outcome(429, json!({"reasonCode":"ip_daily_budget"}));
        assert_eq!(o3.retry_after_secs, 3600, "no instant given: hourly recheck");
        assert_eq!(IP_GRANTS_PER_DAY, 3);
        assert_eq!(IP_RANGE_GRANTS_PER_DAY, 20);
        // Claim queue stays <=3/egress/day: exactly 3 priority agents.
        let all10: Vec<u32> = (1..=10).collect();
        for day in 0..8i64 {
            assert_eq!(priority_agents(day, &[1, 6], &all10).len(), 3);
        }
    }
}

