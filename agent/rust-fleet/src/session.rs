//! Session open via the existing Node CLI wrapper (run-settled-session.sh)
//! and reclaim via reclaim-timeout.mjs — parity bridges. No raw Substrate
//! signing in Rust yet (see README gaps). Outcome classification ported
//! from finish_spend_attempt: proven settlement only, never exit code alone.
use crate::guards::Outcome;
use serde_json::Value;
use std::collections::BTreeMap;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq)]
pub struct SessionRequest {
    pub label: String, // catalog-14b | live-pick-force | signed-offer
    pub miner: String,
    pub model: String,
    pub endpoint: String,
    pub escrow: f64,
    pub fee_estimate: f64,
    pub duration: u32,
    pub via: String, // offer | force | bare (wrapper-validated)
    pub rpc: String, // live-pick may supply its own RPC for force
    pub prompt: String, // first turn (compat)
    pub prompts: Vec<String>, // all turns, env-only to bridge (never argv)
    pub turns: usize, // effective turns: multi-turn default all agents; 1 only logged fallback/off
    pub wanted_turns: usize, // turns wanted before offer/duration/force downgrade
    pub single_fallback_reason: String, // "" if multi; else why single (force_maxTurns1/offer_max_turns/duration/off)
    pub prompt_idx: usize,
    pub sdk_path: bool, // funded SDK-direct open (per-agent ceiling <=110x #118) vs official CLI (49x gate)
    pub sizing_reason: String, // adaptive escrow audit trail (guards::adaptive_escrow)
    pub context_tokens: usize, // history trim band: short 16000; long ladder 24000/32000/36000
    pub cap_gflops: Option<f64>, // miner capGflopsPerSec when known (long gate >=1000)
    pub target_gn: f64, // auto-ladder Gn target (bridge TARGET_GN early-close); 0 = none
    pub rung: Option<usize>, // auto-ladder rung this session tests; None = explicit/off/legacy
    pub reliability_score: Option<f64>, // #98 composite mailbox reliability at pick time (record only)
    pub full_context: bool, // #99 dossier shape: context reset, 256 output tokens, tariff escrow
    pub max_tokens: u32, // per-shape output cap (256 full-context, else guard 1536)
    pub model_hash: String, // #111 exact live-offer re-verify before wrapper
    pub live_duration: i64, // #111 validated offer duration; mismatch aborts
    pub close_early: bool, // #116 coop close at turn-end, overlaps allowance wait (A/B)
    pub backlog_tier: i8, // #117 backlog/recency tier at pick: 0 pass, 1 unknown, 2 fail
    pub eff_rate: f64, // #117 reservation/cap rate at pick (0 unknown)
    pub safe_max_v: f64, // #117 adaptive-target voucher ceiling at pick
    pub fee_canary: bool, // #127 canary friend >49x (wrapper/bridge caps)
    pub probe: bool, // #131 bounded probe mode (separate ledger, escrow cap 1.26, bare floor 3.0)
}

/// Session-open mode per agent (15 Dec 2026): state/session_open_mode
/// flag file wins over env FLOP_SESSION_MODE, default cli — same
/// flag-flip rollback pattern as faucet_native_mode. Only the exact
/// value "sdk" enables the SDK-direct bridge; anything else is CLI.
/// Since 17 Dec 2026 agent.env FLOP_SESSION_MODE can only come from
/// the agent's own run-loop.sh (config.rs strips the daemon process
/// env value — it previously leaked to all 10 agents), and sdk mode
/// alone is not enough: funded-sdk also needs FUNDED_SDK_APPROVED=1
/// in the same run-loop.sh (balance_mode::resolve).
pub fn resolve_session_sdk(flag: Option<&str>, env: Option<&str>) -> bool {
    let v = flag.map(|s| s.trim()).filter(|s| !s.is_empty())
        .or_else(|| env.map(|s| s.trim()).filter(|s| !s.is_empty()));
    v == Some("sdk")
}
/// SDK path eligibility (defense-in-depth mirror of
/// balance_mode::resolve funded-sdk): approved in own run-loop.sh
/// AND session sdk mode AND balance >= 3.0 AND not low/starter.
/// Balance alone never grants SDK — a 50-FLOP friend with
/// approved=false stays CLI. Hard-off below 3.0 exactly.
pub fn sdk_path_eligible(
    approved: bool,
    sdk_mode: bool,
    balance: f64,
    low: bool,
    bootstrap_below: f64,
) -> bool {
    approved && sdk_mode && !low && balance >= bootstrap_below
}

pub fn classify_error(stderr: &str, channel: &str) -> &'static str {
    let err = stderr.to_lowercase();
    // Only a proven ceiling refusal: the bridge success line
    // "chain fee multiplier 100.00x within 100x ceiling" must NOT
    // classify fee_ceiling (16 Dec: agent-01 opened escrow 5,
    // wrapper timed out, bogus fee_ceiling + empty channel =>
    // Preopen attempt refund for a real spend).
    // Never-ack (17 Dec): miner never accepted the channel. Checked
    // first — these strings can ride along with a channel id, and the
    // 6h persistent cooldown must not be masked as plain "opened".
    if err.contains("ack_timeout") || err.contains("ack timeout")
        || err.contains("pendingack") && err.contains("timeout")
    {
        "ack_timeout"
    } else if err.contains("force_open_expired") || err.contains("force open expired")
        || err.contains("forceopenexpired")
    {
        "force_open_expired"
    } else if err.contains("runtime_incompatible") || err.contains("runtime incompatible")
        || err.contains("spec version") && err.contains("incompatible")
    {
        "runtime_incompatible"
    } else if err.contains("genesis_mismatch") || err.contains("genesis mismatch")
        || err.contains("genesis hash") && err.contains("mismatch")
    {
        "genesis_mismatch"
    } else if err.contains("broken_da") || err.contains("da register") || err.contains("da upload")
        || err.contains("transcript blob") || err.contains("blob upload") || err.contains("blob register")
    {
        // #117 broken DA: transcript/DA retirement failed.
        "broken_da"
    } else if err.contains("signer") || err.contains("signature invalid")
        || err.contains("signature mismatch") || err.contains("invalid signature")
    {
        // #117 signer: enclave/checkpoint signature failure.
        "signer"
    } else if err.contains("gpu_busy") || err.contains("gpu busy") {
        // #112: miner accepted open then 429 gpu_busy on turn —
        // provider capacity, not RPC rate limit / generic opened.
        "gpu_busy"
    } else if err.contains("rpc_429") || err.contains("429") && (err.contains("rps limit") || err.contains("too many connections") || err.contains("rate limit") || err.contains("getblock")) {
        "rpc_429"
    } else if err.contains("rpc connect failed") || err.contains("rpc_failed") || err.contains("fee multiplier unreadable") {
        "rpc_failed"
    } else if err.contains("exceeds ceiling") {
        "fee_ceiling"
    } else if err.contains("min_escrow") || err.contains("minescrow")
        || err.contains("minimum escrow") || err.contains("escrow below")
        || err.contains("escrow too low")
    {
        "min_escrow"
    } else if err.contains("insufficient_balance") || err.contains("insufficient balance")
        || err.contains("insufficient funds") || err.contains("insufficientbalance")
    {
        "insufficient_balance"
    } else if err.contains("http 402") || err.contains("status 402")
        || err.contains("402 payment required") || err.contains("payment required")
    {
        "http_402"
    } else if err.contains("priority is too low") {
        // #128 pool rejected the open tx (same-nonce tx already
        // pooled): this tx never entered the pool, no fee/escrow
        // debited, predicted channel id is not a real channel.
        // Proven pre-open zero-burn; wrapper clears the channel.
        "pool_priority"
    } else if err.contains("dispatch_failed") {
        // #124 finalized dispatch failure: fee burned, escrow
        // not locked, no channel — never "opened"/Unknown and
        // never preopen-refunded (the fee is real).
        if err.replace(' ', "").contains("offernonceused") {
            "dispatch_nonce_used"
        } else {
            "dispatch_failed"
        }
    } else if err.contains("offer discovery http 503") || err.contains("session offer discovery") {
        "discovery_503"
    } else if err.replace(' ', "").contains("offernonceused")
        || (err.contains("nonce") && err.contains("used"))
    {
        "nonce_used"
    } else if err.contains("no live signed offer") || err.contains("no live offer") || err.contains("no offers") {
        "no_live_offer"
    } else if !channel.is_empty() {
        "opened"
    } else {
        ""
    }
}

/// 64-hex ids within 60 chars of the word "channel" only (wrapper rule:
/// bare tx/block hashes must not pollute known_channels.json).
pub fn extract_channel_ids(text: &str) -> Vec<String> {
    // #131 ASCII-only search: lowercasing can change byte length
    // (e.g. İ) so original offsets sliced the lowered string at
    // non-boundaries and panicked under panic=abort.
    let bytes = text.as_bytes();
    let has_channel = |lo: usize, hi: usize| -> bool {
        bytes[lo..hi].windows(7).any(|w| w.eq_ignore_ascii_case(b"channel"))
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i + 66 <= bytes.len() {
        if &bytes[i..i + 2] == b"0x"
            && bytes[i + 2..i + 66]
                .iter()
                .all(|b| b.is_ascii_hexdigit())
        {
            let start = i.saturating_sub(60);
            let end = (i + 66 + 60).min(bytes.len());
            if has_channel(start, end) {
                let id = text[i..i + 66].to_string();
                if !out.contains(&id) {
                    out.push(id);
                }
            }
            i += 66;
        } else {
            i += 1;
        }
    }
    out
}

/// True when last_session predates this attempt (finished_at <
/// started_at): it describes an earlier session and must be rejected
/// entirely — its channel/error/cooperative fields prove nothing
/// about this attempt. Missing finished_at is not stale by this
/// rule (legacy rows), but cooperative proof still needs a fresh
/// finished_at (see classify_outcome).
pub fn last_session_stale(snapshot: &Value, last_session: &Value) -> bool {
    let started = snapshot.get("started_at").and_then(crate::util::json_f64).unwrap_or(0.0);
    match last_session.get("finished_at").and_then(crate::util::json_f64) {
        Some(finished) => started > 0.0 && finished < started,
        None => false,
    }
}

/// Error classes proven pre-open when no channel was opened: no
/// breaker count, no blacklist/demotion, no never-ack cooldown.
/// ack_timeout/force_open_expired only qualify with an EMPTY
/// channel (with a channel the miner stranded escrow: never-ack
/// handling in the engine still applies).
pub const PREOPEN_ERROR_CLASSES: [&str; 14] = [
    "fee_ceiling", "discovery_503", "no_live_offer", "nonce_used",
    "runtime_incompatible", "genesis_mismatch",
    "ack_timeout", "force_open_expired",
    "min_escrow", "insufficient_balance", "http_402",
    "rpc_429", "rpc_failed", "pool_priority",
];
pub fn is_preopen_error(error_class: &str, channel: &str) -> bool {
    // Wrapper preflight failures (preflight_*: balance unknown /
    // insufficient, before any open) are likewise not miner fault.
    channel.is_empty()
        && (PREOPEN_ERROR_CLASSES.contains(&error_class)
            || error_class.starts_with("preflight_"))
}

/// Cooperative-only settle proof: cooperative==true on a fresh
/// last_session but the same-source MintFleet voucher delta is
/// known and did NOT move. Residual outcome-labelling bug
/// (repo-owner report §4.1): coop-only was labelled Settled and
/// reset the regime breaker / fed sizing even though no voucher
/// mint was proven. Downgrade to Unknown for breaker/miner/
/// sizing; a later mint still resolves via sizing-pending.
pub fn coop_only_unproven(
    snapshot: &Value,
    last_session: &Value,
    mintfleet_vouchers_after: Option<f64>,
) -> bool {
    let started = snapshot.get("started_at").and_then(crate::util::json_f64).unwrap_or(0.0);
    let finished = last_session.get("finished_at").and_then(crate::util::json_f64).unwrap_or(0.0);
    let coop = started > 0.0
        && finished >= started
        && last_session.get("cooperative").and_then(|v| v.as_bool()).unwrap_or(false);
    if !coop {
        return false;
    }
    let before = snapshot
        .get("mintfleet_vouchers_before")
        .and_then(crate::util::json_f64)
        .filter(|v| v.is_finite() && *v >= 0.0);
    let after = mintfleet_vouchers_after.filter(|v| v.is_finite() && *v >= 0.0);
    match (before, after) {
        (Some(b), Some(a)) => a - b <= 0.000001,
        _ => false, // delta unknown: coop proof stands
    }
}

/// Proven zero-cost Unknown: no channel opened and free balance
/// identical before/after (both known). Such attempts debited
/// nothing (repo-owner report §4.3/§4.6) and must not count
/// toward the consecutive-failure pause, miner demotion or the
/// fee-loss ledger. Unknown balance/channel never qualifies.
pub fn zero_cost_unknown(
    channel: &str,
    balance_before: Option<f64>,
    balance_after: Option<f64>,
) -> bool {
    channel.is_empty()
        && match (balance_before, balance_after) {
            // Balance reads round to 4dp (67.985877 -> 67.9859 =
            // 2.3e-5 diff); 1e-6 tolerance missed proven zero-cost
            // RPC-timeout opens and burned the attempt (19 Dec
            // proof, MISTAKES #100). Real fee is >=0.01.
            (Some(b), Some(a)) => (b - a).abs() <= 0.001,
            _ => false,
        }
}

/// finish_spend_attempt classification. Settled requires proof:
/// cooperative==true on a fresh last_session (unless the known
/// voucher delta contradicts it — coop-only downgrade above),
/// OR a same-source MintFleet voucher delta. A bare settle_tx
/// with cooperative=false/absent is NOT settled (timeout/
/// finalize txs look identical), and a refill-unlocked flip
/// alone is NOT settled.
pub fn classify_outcome(
    snapshot: &Value,
    last_session: &Value,
    wrapper_rc: i32,
    mintfleet_vouchers_after: Option<f64>,
) -> Outcome {
    classify_outcome_batch(snapshot, last_session, wrapper_rc, mintfleet_vouchers_after, 1)
}

/// Batch-aware classification (17 Dec live): Settled REQUIRES a
/// channel plus per-channel proof (cooperative close, or
/// verified_turns>0 with a settle_tx, or — single-session batch
/// only — a same-source voucher delta). A voucher delta with an
/// empty channel is a parallel sibling's mint (agent-06
/// Settled/no_live_offer anomaly), never this attempt's settle;
/// preopen error classes with empty channel win over any delta.
/// In a parallel batch the shared balance/voucher delta cannot
/// attribute a settle to one record, so delta-only proof is
/// downgraded to Unknown (batch total recorded separately).
pub fn classify_outcome_batch(
    snapshot: &Value,
    last_session: &Value,
    wrapper_rc: i32,
    mintfleet_vouchers_after: Option<f64>,
    batch_size: usize,
) -> Outcome {
    let started = snapshot.get("started_at").and_then(crate::util::json_f64).unwrap_or(0.0);
    let empty = Value::Object(Default::default());
    let last_session = if last_session_stale(snapshot, last_session) {
        &empty
    } else {
        last_session
    };
    let error_class = last_session.get("error_class").and_then(|v| v.as_str()).unwrap_or("");
    let channel = last_session.get("channel").and_then(|v| v.as_str()).unwrap_or("");
    if is_preopen_error(error_class, channel) {
        return Outcome::Preopen;
    }
    let finished = last_session.get("finished_at").and_then(crate::util::json_f64).unwrap_or(0.0);
    let fresh = started > 0.0 && finished >= started;
    if fresh && !channel.is_empty() {
        let coop = last_session.get("cooperative").and_then(|v| v.as_bool()).unwrap_or(false);
        if coop {
            if coop_only_unproven(snapshot, last_session, mintfleet_vouchers_after) {
                return Outcome::Unknown;
            }
            return Outcome::Settled;
        }
        let verified = last_session.get("verified_turns").and_then(crate::util::json_f64).unwrap_or(0.0);
        let settle_tx = last_session.get("settle_tx").and_then(|v| v.as_str()).unwrap_or("");
        let force_posted = last_session.get("force_posted").and_then(|v| v.as_bool()).unwrap_or(false);
        if verified > 0.0 && !settle_tx.is_empty() && !force_posted {
            return Outcome::Settled;
        }
    }
    if batch_size <= 1 && !channel.is_empty() {
        let before = snapshot.get("mintfleet_vouchers_before").and_then(crate::util::json_f64)
            .filter(|v| v.is_finite() && *v >= 0.0);
        let after = mintfleet_vouchers_after.filter(|v| v.is_finite() && *v >= 0.0);
        if let (Some(b), Some(a)) = (before, after) {
            if a - b > 0.000001 {
                return Outcome::Settled;
            }
        }
    }
    if matches!(error_class, "opened" | "toploc_evidence_missing" | "coop_close_stalled" | "ack_401") {
        return Outcome::Unknown;
    }
    if wrapper_rc == 0 {
        Outcome::Unknown
    } else if wrapper_rc == 124 && !channel.is_empty() {
        Outcome::Unknown
    } else {
        Outcome::Failed
    }
}

/// Last lines of stderr for session records/logs (diagnostics:
/// wrapper failures were previously invisible beyond rc).
pub fn stderr_tail(stderr: &str, max_lines: usize, max_chars: usize) -> String {
    let lines: Vec<&str> = stderr.lines().collect();
    let tail = lines[lines.len().saturating_sub(max_lines)..].join("\n");
    if tail.chars().count() > max_chars {
        tail.chars().skip(tail.chars().count() - max_chars).collect()
    } else {
        tail
    }
}

/// #131 bounded pipe drain: keep at most `cap` bytes (head),
/// discard the rest while still draining so the child never
/// blocks on a full pipe. Oversize is flagged in-band.
pub const MAX_COMMAND_OUTPUT: usize = 4 * 1024 * 1024;
pub fn read_capped<R: std::io::Read>(mut r: R, cap: usize) -> Vec<u8> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    let mut oversize = false;
    loop {
        match r.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                if buf.len() < cap {
                    let take = n.min(cap - buf.len());
                    buf.extend_from_slice(&chunk[..take]);
                    if take < n { oversize = true; }
                } else { oversize = true; }
            }
            Err(_) => break,
        }
    }
    if oversize {
        buf.extend_from_slice(b"\n[output truncated: oversize cap]\n");
    }
    buf
}
pub struct CommandResult {
    pub rc: i32,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
}
/// Run a command with env + hard timeout, capturing output. Used for the
/// wrapper (1800s), claim bridge (180s), reclaim (180s), CLI offers (90s).
pub fn run_with_timeout(
    program: &str,
    args: &[String],
    env: &BTreeMap<String, String>,
    cwd: Option<&std::path::Path>,
    timeout: Duration,
) -> CommandResult {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .envs(env.iter())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(d) = cwd {
        cmd.current_dir(d);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return CommandResult {
                rc: 127,
                stdout: String::new(),
                stderr: format!("spawn failed: {}", e),
                timed_out: false,
            }
        }
    };
    // Drain both pipes concurrently: verbose wrapper/CLI output can
    // exceed the 64KB pipe buffer; polling try_wait without reading
    // blocks the child until the timeout kill (wasted CPU + lost
    // output). rc=124-on-timeout semantics preserved.
    let drain = |pipe: Option<std::process::ChildStdout>| {
        std::thread::spawn(move || {
            use std::io::Read;
            match pipe {
                Some(p) => read_capped(p, MAX_COMMAND_OUTPUT),
                None => Vec::new(),
            }
        })
    };
    let out_reader = drain(child.stdout.take());
    let err_reader = std::thread::spawn({
        let mut pipe = child.stderr.take();
        move || {
            use std::io::Read;
            match pipe {
                Some(p) => read_capped(p, MAX_COMMAND_OUTPUT),
                None => Vec::new(),
            }
        }
    });
    let deadline = Instant::now() + timeout;
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {
                if Instant::now() > deadline {
                    timed_out = true;
                    let _ = child.kill();
                    break child.wait().ok();
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => break None,
        }
    };
    let stdout = out_reader.join().unwrap_or_default();
    let stderr = err_reader.join().unwrap_or_default();
    CommandResult {
        rc: if timed_out {
            124
        } else {
            status.and_then(|s| s.code()).unwrap_or(1)
        },
        stdout: String::from_utf8_lossy(&stdout).to_string(),
        stderr: String::from_utf8_lossy(&stderr).to_string(),
        timed_out,
    }
}

/// Reclaim safeguards (pure): which action, if any, for a channel snapshot.
/// Mirrors reclaim-timeout.mjs: own agent only, state-specific calls,
/// head past deadline, fee budget min(1.0, 0.85*free), max 3/run (caller).
#[derive(Debug, Clone, PartialEq)]
pub enum ReclaimAction {
    Timeout,
    ExpireForceOpen,
    Finalize,
    Skip(String),
    Remove, // already closed/not ours handled by caller logging
}
pub fn reclaim_decision(
    channel: &Value,
    our_address: &str,
    head: i64,
    fee_flop: Option<f64>,
    free_balance: Option<f64>,
    fees_spent: f64,
    live: bool,
) -> ReclaimAction {
    let agent = channel.get("agent").and_then(|v| v.as_str()).unwrap_or("");
    if agent != our_address {
        return ReclaimAction::Skip("not our channel".into());
    }
    let state = channel
        .get("state")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_lowercase();
    let budget_ok = |fee: Option<f64>| -> bool {
        match (fee, free_balance) {
            (Some(f), Some(free)) if f > 0.0 => {
                if !live {
                    true // dry-run quotes only
                } else {
                    fees_spent + f <= 1.0f64.min(free * 0.85)
                }
            }
            _ => false,
        }
    };
    match state.as_str() {
        "open" => {
            let opened = channel.get("openedAt").and_then(crate::util::json_f64).unwrap_or(0.0) as i64;
            let max_dur = channel
                .get("sla")
                .and_then(|s| s.get("maxDuration"))
                .and_then(crate::util::json_f64)
                .unwrap_or(0.0) as i64;
            if head <= opened + max_dur {
                return ReclaimAction::Skip(format!(
                    "not past timeout yet (head {} <= {})",
                    head,
                    opened + max_dur
                ));
            }
            if !budget_ok(fee_flop) {
                return ReclaimAction::Skip("waiting for fee dip: timeout fee > budget".into());
            }
            ReclaimAction::Timeout
        }
        "pendingack" | "pending_ack" => {
            let dl = channel
                .get("ackDeadline")
                .and_then(crate::util::json_f64)
                .unwrap_or(0.0) as i64;
            if head <= dl {
                return ReclaimAction::Skip("ack deadline not passed".into());
            }
            if !budget_ok(fee_flop) {
                return ReclaimAction::Skip("waiting for fee dip: expireForceOpen fee > budget".into());
            }
            ReclaimAction::ExpireForceOpen
        }
        "challenged" | "challenge" => {
            let end = channel
                .get("challengeEnd")
                .and_then(crate::util::json_f64)
                .unwrap_or(0.0) as i64;
            if head <= end {
                return ReclaimAction::Skip("challenge not ended".into());
            }
            if !budget_ok(fee_flop) {
                return ReclaimAction::Skip("waiting for fee dip: finalize fee > budget".into());
            }
            ReclaimAction::Finalize
        }
        "closed" | "settled" | "finalized" | "timedout" | "timeout" => ReclaimAction::Remove,
        _ => ReclaimAction::Skip(format!("unknown state {}", state)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn session_mode_flag_and_eligibility() {
        assert!(resolve_session_sdk(Some("sdk\n"), None));
        assert!(!resolve_session_sdk(Some("cli"), Some("sdk")), "flag wins: rollback");
        assert!(resolve_session_sdk(None, Some("sdk")));
        assert!(!resolve_session_sdk(None, None), "default cli");
        assert!(!resolve_session_sdk(Some("SDK"), None), "exact value only");
        assert!(sdk_path_eligible(true, true, 74.58, false, 3.0));
        assert!(sdk_path_eligible(true, true, 3.0, false, 3.0));
        assert!(!sdk_path_eligible(true, true, 2.999999, false, 3.0), "hard-off below 3.0 exactly");
        assert!(!sdk_path_eligible(true, true, 0.85, true, 3.0), "low-balance never SDK");
        assert!(!sdk_path_eligible(true, false, 74.58, false, 3.0));
        assert!(!sdk_path_eligible(false, true, 50.0, false, 3.0), "friend bal50 approved=0 never SDK");
        assert_eq!(
            classify_error("direct session open refused: chain fee multiplier 99.9x exceeds ceiling 85x", ""),
            "fee_ceiling"
        );
    }
    #[test]
    fn error_classes() {
        assert_eq!(classify_error("open exceeds ceiling 50x", ""), "fee_ceiling");
        // Bridge success line must never classify as a refusal.
        assert_eq!(classify_error("sdk bridge: chain fee multiplier 100.00x within 100x ceiling; opening via=offer escrow=5.000000", ""), "");
        assert_eq!(classify_error("sdk bridge: chain fee multiplier 100.00x within 100x ceiling", "0xabc"), "opened");
        assert_eq!(classify_error("offer discovery HTTP 503", ""), "discovery_503");
        assert_eq!(classify_error("OfferNonceUsed", ""), "nonce_used");
        assert_eq!(classify_error("429 {\"error\":\"gpu_busy\"}", "0xabc"), "gpu_busy");
        assert_eq!(classify_error("", "0xabc"), "opened");
        // Never-ack wins over channel presence (6h cooldown, 17 Dec).
        assert_eq!(classify_error("ACK_TIMEOUT channel 0xabc", "0xabc"), "ack_timeout");
        assert_eq!(classify_error("FORCE_OPEN_EXPIRED", "0xabc"), "force_open_expired");
        assert_eq!(classify_error("PendingAck timeout", "0xabc"), "ack_timeout");
        assert_eq!(classify_error("RUNTIME_INCOMPATIBLE spec 1014058", ""), "runtime_incompatible");
        assert_eq!(classify_error("GENESIS_MISMATCH", ""), "genesis_mismatch");
        // #124 dispatch failure: real error name, not opened/preopen.
        assert_eq!(classify_error("dispatch_failed computeChannel.OfferNonceUsed: already accepted; no channel opened", ""), "dispatch_nonce_used");
        assert_eq!(classify_error("dispatch_failed computeChannel.MinerCapacityFullyReserved", ""), "dispatch_failed");
        assert!(!is_preopen_error("dispatch_nonce_used", ""));
        // #128 pool priority rejection: proven not-submitted.
        assert_eq!(classify_error("1014: Priority is too low: (321 vs 321): The transaction has too low priority to replace another transaction already in the pool.", "0xabc"), "pool_priority");
        assert!(is_preopen_error("pool_priority", ""));
        assert!(!is_preopen_error("pool_priority", "0x1"));
    }
    #[test]
    fn channel_extraction_near_word_only() {
        let id = format!("0x{}", "a".repeat(64));
        assert_eq!(extract_channel_ids(&format!("channel {} opened", id)), vec![id.clone()]);
        assert!(extract_channel_ids(&format!("tx hash {}", id)).is_empty());
    }
    #[test]
    fn outcome_proof_rules() {
        let snap = json!({"started_at":1000,"mintfleet_vouchers_before":"8.47","refill_before":"false"});
        // exit 0 without proof = unknown, not settled
        assert_eq!(classify_outcome(&snap, &json!({}), 0, Some(8.47)), Outcome::Unknown);
        // same-source MintFleet voucher delta = settled even on timeout
        assert_eq!(classify_outcome(&snap, &json!({"channel":"0x1"}), 124, Some(9.0)), Outcome::Settled);
        // timeout with channel, no proof = unknown
        assert_eq!(classify_outcome(&snap, &json!({"channel":"0x1"}), 124, Some(8.47)), Outcome::Unknown);
        // preopen: attempt counted, miner not blamed
        assert_eq!(
            classify_outcome(&snap, &json!({"error_class":"fee_ceiling"}), 1, Some(8.47)),
            Outcome::Preopen
        );
        // plain failure
        assert_eq!(classify_outcome(&snap, &json!({}), 1, Some(8.47)), Outcome::Failed);
        // stale proof from before attempt window does not count
        let last = json!({"settle_tx":"0xabc","cooperative":true,"finished_at":500});
        assert_eq!(classify_outcome(&snap, &last, 0, Some(8.47)), Outcome::Unknown);
        assert!(last_session_stale(&snap, &last));
        assert!(!last_session_stale(&snap, &json!({"finished_at":1000})));
        // bare settle_tx, cooperative=false: NOT settled
        let last = json!({"settle_tx":"0xabc","cooperative":false,"finished_at":1500,"channel":"0x1"});
        assert_eq!(classify_outcome(&snap, &last, 0, Some(8.47)), Outcome::Unknown);
        // bare settle_tx, cooperative absent: NOT settled
        let last = json!({"settle_tx":"0xabc","finished_at":1500,"channel":"0x1"});
        assert_eq!(classify_outcome(&snap, &last, 0, Some(8.47)), Outcome::Unknown);
        // cooperative=true fresh but known voucher delta did not
        // move: coop-only downgrade to Unknown (breaker counts it)
        let last = json!({"cooperative":true,"finished_at":1500,"channel":"0x1"});
        assert_eq!(classify_outcome(&snap, &last, 1, Some(8.47)), Outcome::Unknown);
        assert!(coop_only_unproven(&snap, &last, Some(8.47)));
        // coop + voucher delta: settled
        assert_eq!(classify_outcome(&snap, &last, 1, Some(8.471)), Outcome::Settled);
        // coop + delta unknown (mintfleet read failed): coop stands
        assert_eq!(classify_outcome(&snap, &last, 1, None), Outcome::Settled);
        // zero-cost unknown: no channel + identical balance
        assert!(zero_cost_unknown("", Some(1.0), Some(1.0)));
        assert!(!zero_cost_unknown("0x1", Some(1.0), Some(1.0)));
        assert!(!zero_cost_unknown("", Some(1.0), Some(0.9)));
        assert!(!zero_cost_unknown("", None, Some(1.0)));
        // refill flip alone (refill_before=false, no delta/coop): NOT settled
        assert_eq!(classify_outcome(&snap, &json!({"channel":"0x1","finished_at":1500}), 0, Some(8.47)), Outcome::Unknown);
        // error_class=opened + rc!=0: Unknown, never Failed
        let last = json!({"error_class":"opened","channel":"0x1","finished_at":1500});
        assert_eq!(classify_outcome(&snap, &last, 1, Some(8.47)), Outcome::Unknown);
        assert_eq!(classify_outcome(&snap, &last, 124, Some(8.47)), Outcome::Unknown);
        // stale last_session rejected entirely: its preopen class and
        // channel do not leak into this attempt (rc=1 => Failed)
        let last = json!({"error_class":"fee_ceiling","channel":"","finished_at":999});
        assert_eq!(classify_outcome(&snap, &last, 1, Some(8.47)), Outcome::Failed);
        // negative voucher reads are unknown, never a delta
        assert_eq!(classify_outcome(&snap, &json!({}), 0, Some(-1.0)), Outcome::Unknown);
    }
    #[test]
    fn preopen_allowlist_extended() {
        let snap = json!({"started_at":1000,"mintfleet_vouchers_before":"8.47"});
        for ec in ["ack_timeout", "force_open_expired", "min_escrow",
                   "insufficient_balance", "http_402"] {
            // empty channel -> Preopen (no breaker/blacklist)
            let last = json!({"error_class":ec,"channel":"","finished_at":1500});
            assert_eq!(classify_outcome(&snap, &last, 1, Some(8.47)), Outcome::Preopen, "{ec}");
            assert!(is_preopen_error(ec, ""));
            // with a channel it is NOT preopen
            assert!(!is_preopen_error(ec, "0x1"), "{ec} with channel");
        }
        // wrapper preflight failure: Preopen, miner not blamed
        let last = json!({"error_class":"preflight_balance_unknown","channel":"","finished_at":1500});
        assert_eq!(classify_outcome(&snap, &last, 1, Some(8.47)), Outcome::Preopen);
        // ack_timeout WITH channel: never-ack path (Failed on rc!=0)
        let last = json!({"error_class":"ack_timeout","channel":"0x1","finished_at":1500});
        assert_eq!(classify_outcome(&snap, &last, 1, Some(8.47)), Outcome::Failed);
        // classify_error produces the new classes
        assert_eq!(classify_error("escrow below min_escrow 0.98", ""), "min_escrow");
        assert_eq!(classify_error("minimum escrow not met", ""), "min_escrow");
        assert_eq!(classify_error("InsufficientBalance", ""), "insufficient_balance");
        assert_eq!(classify_error("insufficient funds for fee", ""), "insufficient_balance");
        assert_eq!(classify_error("offer discovery HTTP 402 Payment Required", ""), "http_402");
        // channel present still classifies (outcome gate decides preopen)
        assert_eq!(classify_error("insufficient balance", "0xabc"), "insufficient_balance");
    }
    #[test]
    fn settled_requires_channel_and_proof() {
        let snap = json!({"started_at":1000,"mintfleet_vouchers_before":"8.47"});
        // empty channel + voucher delta (parallel sibling mint): Preopen class wins
        let last = json!({"error_class":"no_live_offer","channel":"","finished_at":1500});
        assert_eq!(classify_outcome(&snap,&last,1,Some(9.0)), Outcome::Preopen);
        let last = json!({"error_class":"discovery_503","channel":"","finished_at":1500});
        assert_eq!(classify_outcome(&snap,&last,1,Some(9.0)), Outcome::Preopen);
        // empty channel, no class, delta: never Settled
        assert_ne!(classify_outcome(&snap,&json!({"finished_at":1500}),0,Some(9.0)), Outcome::Settled);
        // parallel batch delta-only with channel: Unknown (batch total separate)
        let last = json!({"error_class":"opened","channel":"0x1","finished_at":1500});
        assert_eq!(classify_outcome_batch(&snap,&last,1,Some(9.0),3), Outcome::Unknown);
        // verified turns + settle_tx + channel: Settled even in batch / delta zero
        let last = json!({"channel":"0x1","finished_at":1500,"verified_turns":2,"settle_tx":"0xabc","cooperative":false});
        assert_eq!(classify_outcome_batch(&snap,&last,0,Some(8.47),3), Outcome::Settled);
        // rpc classes preopen empty channel
        assert_eq!(classify_error("RPC_429 GetBlock RPS limit 429",""),"rpc_429");
        assert!(is_preopen_error("rpc_429",""));
        assert!(is_preopen_error("rpc_failed",""));
        assert!(!is_preopen_error("rpc_429","0x1"));
    }
    #[test]
    fn stderr_tail_bounds() {
        assert_eq!(stderr_tail("a\nb\nc", 2, 100), "b\nc");
        assert_eq!(stderr_tail("", 20, 100), "");
        assert_eq!(stderr_tail("0123456789", 20, 4), "6789");
    }
    #[test]
    fn run_with_timeout_drains_large_output() {
        // >64KB pipe buffer on both streams must not deadlock to timeout.
        let res = run_with_timeout(
            "python3",
            &["-c".into(), "import sys; sys.stdout.write('x'*300000); sys.stderr.write('y'*300000)".into()],
            &BTreeMap::new(),
            None,
            Duration::from_secs(20),
        );
        assert_eq!(res.rc, 0);
        assert_eq!(res.stdout.len(), 300_000);
        assert_eq!(res.stderr.len(), 300_000);
        assert!(!res.timed_out);
    }
    #[test]
    fn channel_extract_multibyte_and_capped_read() {
        // #131 İ lowercases to longer bytes; ASCII search must not panic
        let id = format!("0x{}", "ab".repeat(32));
        let text = format!("İİİ channel {} İ", id);
        assert_eq!(extract_channel_ids(&text), vec![id.clone()]);
        assert!(extract_channel_ids(&format!("İ {}", id)).is_empty(), "no channel word");
        let buf = read_capped(std::io::Cursor::new(vec![b'x'; 100_000]), 1024);
        assert!(buf.len() < 1200 && String::from_utf8_lossy(&buf).contains("oversize"));
    }
    #[test]
    fn reclaim_safeguards() {
        let ch = json!({"agent":"me","state":"Open","openedAt":100,"sla":{"maxDuration":1200}});
        assert_eq!(
            reclaim_decision(&ch, "me", 1301, Some(0.014), Some(5.0), 0.0, true),
            ReclaimAction::Timeout
        );
        assert!(matches!(
            reclaim_decision(&ch, "me", 1300, Some(0.014), Some(5.0), 0.0, true),
            ReclaimAction::Skip(_)
        ));
        assert!(matches!(
            reclaim_decision(&ch, "other", 9999, Some(0.014), Some(5.0), 0.0, true),
            ReclaimAction::Skip(_)
        ));
        // fee budget: min(1, 0.85*0.08=0.068); fee 0.1 too high live, ok dry
        assert!(matches!(
            reclaim_decision(&ch, "me", 1301, Some(0.1), Some(0.08), 0.0, true),
            ReclaimAction::Skip(_)
        ));
        assert_eq!(
            reclaim_decision(&ch, "me", 1301, Some(0.1), Some(0.08), 0.0, false),
            ReclaimAction::Timeout
        );
    }
}
