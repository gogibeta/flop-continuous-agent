//! Native faucet execution (Phase 2): Rust unlock+sign+POST / receipt
//! poll, a line-for-line port of claim-async-faucet.mjs execution
//! (decisions stay in faucet.rs). Invariants preserved exactly:
//! - claim lock file (O_EXCL, 180s stale, 10s wait) shared with the
//!   Node bridge, so native/node/shell never double-submit;
//! - nonce persisted (submitted_unknown row, mode 600) BEFORE unlock
//!   and POST; transport failure preserves nonce+receipt for retry;
//! - queue-busy/daily-cap/agent-cap/429 keep nonce (mustReuseExisting),
//!   terminal outcomes mint fresh (engine decide + this row agree);
//! - queued receipt is never overwritten by a fresh submit; poll only;
//! - derived address must match .identity address or the native path
//!   refuses and falls back to the Node bridge (loud log by caller),
//!   which then writes the same keystore_address_mismatch refusal;
//! - pre-POST keystore/password failure falls back to Node; anything
//!   after the POST is sent NEVER falls back (claim may be accepted).
//! Receipt/signature/password never logged; signature travels in the
//! curl stdin body, receipt in a curl --config stdin header.

use crate::config::AgentConfig;
use crate::faucet::{self, ClaimKind, Outcome};
use crate::http::{curl_faucet, HttpResponse};
use crate::keystore;
use crate::util::{atomic_write_mode600, iso_ms, now_ms, sha256_hex};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Transport seam for tests: scripted responses, no network.
pub trait FaucetTransport {
    /// Ok(response) on transport success (any HTTP status);
    /// Err(curl_exit) on transport failure (bridge execFileSync throw).
    fn call(
        &self,
        method: &str,
        url: &str,
        body_json: Option<&str>,
        bearer: Option<&str>,
        timeout_secs: u64,
    ) -> Result<HttpResponse, i32>;
}
pub struct CurlFaucetTransport {
    pub proxy: Option<String>,
}
impl FaucetTransport for CurlFaucetTransport {
    fn call(
        &self,
        method: &str,
        url: &str,
        body_json: Option<&str>,
        bearer: Option<&str>,
        timeout_secs: u64,
    ) -> Result<HttpResponse, i32> {
        curl_faucet(method, url, body_json, bearer, self.proxy.as_deref(), timeout_secs)
    }
}

pub struct NativeShot {
    pub outcome: Outcome,
    pub claim_status: String,
    /// Extra log fragment (unlock_ms etc.), never secret.
    pub note: String,
}
pub enum NativeResult {
    Done(NativeShot),
    /// Pre-POST failure: caller must run the Node bridge for this shot.
    Fallback(String),
}

fn state_file(agent: &AgentConfig) -> PathBuf {
    agent.state_dir().join("faucet_claim.json")
}
fn read_claim(agent: &AgentConfig) -> Option<Value> {
    let v: Value = std::fs::read_to_string(state_file(agent))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())?;
    if v.is_object() {
        Some(v)
    } else {
        None
    }
}
fn save_claim(agent: &AgentConfig, mut row: Value) {
    if let Some(obj) = row.as_object_mut() {
        obj.insert("updatedAt".into(), json!(iso_ms(now_ms())));
    }
    let _ = atomic_write_mode600(&state_file(agent), row.to_string().as_bytes());
}
fn clear_claim(agent: &AgentConfig) {
    let _ = std::fs::remove_file(state_file(agent));
}

/// Bridge claim lock: O_EXCL create, pid inside, wait 10s, break >180s
/// stale. Released by unlink on drop (bridge exit-handler equivalent).
pub struct ClaimLock {
    path: PathBuf,
}
impl ClaimLock {
    pub fn acquire(agent: &AgentConfig) -> Option<ClaimLock> {
        Self::acquire_wait(
            &agent.state_dir().join("faucet_claim.lock"),
            Duration::from_secs(10),
        )
    }
    pub fn acquire_wait(path: &PathBuf, wait: Duration) -> Option<ClaimLock> {
        if let Some(p) = path.parent() {
            let _ = std::fs::create_dir_all(p);
        }
        let deadline = Instant::now() + wait;
        loop {
            use std::os::unix::fs::OpenOptionsExt;
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)
            {
                Ok(mut f) => {
                    use std::io::Write;
                    let _ = write!(f, "{}", std::process::id());
                    return Some(ClaimLock { path: path.clone() });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let stale = std::fs::metadata(path)
                        .and_then(|m| m.modified())
                        .map(|t| t.elapsed().map(|d| d.as_secs() > 180).unwrap_or(false))
                        .unwrap_or(false);
                    if stale {
                        let _ = std::fs::remove_file(path);
                        continue;
                    }
                    if Instant::now() >= deadline {
                        return None;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(_) => return None,
            }
        }
    }
}
impl Drop for ClaimLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn local_outcome(reason: &str, status: i64, retry: i64, reusable: bool) -> Outcome {
    Outcome {
        kind: if status == 202 {
            ClaimKind::Queued
        } else {
            ClaimKind::Unknown
        },
        http_status: status,
        reason: reason.into(),
        reason_code: reason.into(),
        queue: String::new(),
        action: String::new(),
        retry_after_secs: retry,
        next_eligible_at: None,
        next_free_at: None,
        reusable,
        receipt: None,
        amount_flop: None,
        tx_hash: None,
    }
}
fn lock_busy() -> NativeResult {
    NativeResult::Done(NativeShot {
        outcome: local_outcome("claim_lock_busy", 0, 30, true),
        claim_status: "unknown".into(),
        note: String::new(),
    })
}
fn transport_error(exit: i32) -> NativeShot {
    // Bridge: reason transport_error_<code>, unknown, reusable, 30s.
    let mut o = local_outcome("transport_error", 0, 30, true);
    o.reason = format!("transport_error_{}", exit);
    NativeShot {
        outcome: o,
        claim_status: "unknown".into(),
        note: String::new(),
    }
}
fn row_next_at(o: &Outcome) -> Value {
    let ms = faucet::next_at_ms(
        o.retry_after_secs,
        o.next_eligible_at.as_deref(),
        o.next_free_at.as_deref(),
        now_ms(),
    );
    if ms > 0 {
        json!(iso_ms(ms))
    } else {
        Value::Null
    }
}
fn data_obj(resp: &HttpResponse) -> Value {
    match resp.json() {
        Some(v) if v.is_object() => v,
        Some(v) => json!({ "value": v }),
        None => json!({ "raw": resp.body.chars().take(500).collect::<String>() }),
    }
}

/// Unlock + sign only (shadow mode + native submit share this).
/// Returns (sig_bytes, msg, unlock_ms) or a fallback reason.
/// Derived-address mismatch is a refusal, never a sign-for-other.
pub fn sign_claim(
    agent: &AgentConfig,
    address: &str,
    nonce: &str,
) -> Result<([u8; 64], String, u128), String> {
    let ks_text = std::fs::read_to_string(&agent.keystore)
        .map_err(|_| "keystore_unreadable".to_string())?;
    let pw_raw = std::fs::read_to_string(&agent.password_file)
        .map_err(|_| "password_unreadable".to_string())?;
    let mut pw = keystore::js_trim(&pw_raw).to_string();
    if pw.is_empty() {
        return Err("password_empty".into());
    }
    let (pair, unlock_ms) = keystore::unlock_serialized(&ks_text, &mut pw)
        .map_err(|e| format!("unlock_failed_{}", e))?;
    let derived = pair.address_ss58_42();
    if derived != address {
        return Err("keystore_address_mismatch".into());
    }
    let msg = keystore::faucet_claim_message(faucet::GENESIS_HASH, address, nonce);
    Ok((pair.sign(msg.as_bytes()), msg, unlock_ms))
}

/// Shadow hashes: sha256 of signature bytes + message bytes. The Node
/// bridge emits the same pair when FLOP_EMIT_SIG_HASH=1; the signature
/// itself is never logged.
pub fn shadow_hashes(sig: &[u8; 64], msg: &str) -> (String, String) {
    (sha256_hex(sig), sha256_hex(msg.as_bytes()))
}

/// Native submit: full bridge-equivalent execution for one shot.
pub fn native_submit(
    agent: &AgentConfig,
    nonce_arg: &str,
    transport: &dyn FaucetTransport,
) -> NativeResult {
    let _lock = match ClaimLock::acquire(agent) {
        Some(l) => l,
        None => return lock_busy(),
    };
    let existing = read_claim(agent);
    // Bridge reads the keystore before state checks; unreadable keystore
    // is a pre-POST failure -> Node fallback (it will fail identically,
    // but the fallback keeps one code path owning that error).
    let ks_text = match std::fs::read_to_string(&agent.keystore) {
        Ok(t) => t,
        Err(_) => return NativeResult::Fallback("keystore_unreadable".into()),
    };
    let ks: Value = serde_json::from_str(&ks_text).unwrap_or(json!({}));
    let addr = if !agent.address.is_empty() {
        agent.address.clone()
    } else {
        ks.get("address").and_then(|v| v.as_str()).unwrap_or("").to_string()
    };
    if addr.is_empty() {
        let mut o = local_outcome("missing_address", 0, 0, false);
        o.kind = ClaimKind::Refused;
        return NativeResult::Done(NativeShot {
            outcome: o,
            claim_status: "none".into(),
            note: String::new(),
        });
    }
    if let Some(ex) = &existing {
        if let Some(ea) = ex.get("address").and_then(|v| v.as_str()) {
            if !ea.is_empty() && ea != addr {
                return NativeResult::Done(NativeShot {
                    outcome: local_outcome("claim_address_mismatch", 0, 300, true),
                    claim_status: "unknown".into(),
                    note: String::new(),
                });
            }
        }
        // Never overwrite a queued receipt with a fresh submit.
        if ex.get("status").and_then(|v| v.as_str()) == Some("queued") {
            if let Some(r) = ex.get("receipt").and_then(|v| v.as_str()) {
                if faucet::valid_receipt(r) {
                    let mut o = local_outcome("pending", 202, 30, false);
                    o.retry_after_secs = ex
                        .get("retryAfterSeconds")
                        .and_then(crate::util::json_f64)
                        .unwrap_or(30.0) as i64;
                    o.next_eligible_at = ex
                        .get("nextEligibleAt")
                        .and_then(|v| v.as_str())
                        .map(String::from);
                    o.next_free_at = ex
                        .get("nextFreeAt")
                        .and_then(|v| v.as_str())
                        .map(String::from);
                    return NativeResult::Done(NativeShot {
                        outcome: o,
                        claim_status: "queued".into(),
                        note: String::new(),
                    });
                }
            }
        }
    }
    // mustReuseExisting: unknown/submitted_unknown or refused+reusable
    // keeps the exact nonce (queue-busy, caps, 429); terminal mints fresh.
    let mut nonce = if nonce_arg.is_empty() {
        now_ms().to_string()
    } else {
        nonce_arg.to_string()
    };
    if let Some(ex) = &existing {
        let st = ex.get("status").and_then(|v| v.as_str()).unwrap_or("");
        let reusable = ex.get("reusable").and_then(|v| v.as_bool()).unwrap_or(false);
        if st == "unknown" || st == "submitted_unknown" || (st == "refused" && reusable) {
            if let Some(n) = ex.get("nonce") {
                let n = match n {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                if !n.is_empty() {
                    nonce = n;
                }
            }
        }
    }
    let submitted_at = existing
        .as_ref()
        .and_then(|ex| ex.get("submittedAt"))
        .cloned()
        .unwrap_or_else(|| json!(iso_ms(now_ms())));
    // Persist BEFORE unlock/POST (bridge order): a transport failure
    // cannot orphan an accepted claim or mint a higher nonce.
    save_claim(
        agent,
        json!({
            "address": addr, "nonce": nonce, "status": "submitted_unknown",
            "reason": "submitted_unknown", "reasonCode": "submitted_unknown",
            "reusable": true, "retryAfterSeconds": 30,
            "submittedAt": submitted_at,
            "nextAt": iso_ms(now_ms() + 30_000),
        }),
    );
    let (sig, _msg, unlock_ms) = match sign_claim(agent, &addr, &nonce) {
        Ok(x) => x,
        // Pre-POST: submitted_unknown row stays; Node bridge redoes the
        // shot with the same nonce and owns the final refusal row.
        Err(reason) => return NativeResult::Fallback(reason),
    };
    let body = json!({
        "address": addr, "nonce": nonce,
        "signature": format!("0x{}", keystore::hex_encode(&sig)),
        "async": true,
    });
    let resp = match transport.call("POST", faucet::CLAIM_URL, Some(&body.to_string()), None, 30) {
        Ok(r) => r,
        // POST may have been accepted: preserve submitted_unknown, no fallback.
        Err(exit) => {
            let mut shot = transport_error(exit);
            shot.note = format!("unlock_ms={}", unlock_ms);
            return NativeResult::Done(shot);
        }
    };
    let data = data_obj(&resp);
    let o = faucet::parse_outcome(resp.status, &data, resp.retry_after, false, None);
    let note = format!("unlock_ms={}", unlock_ms);
    let shot = match o.kind {
        ClaimKind::Queued => {
            let receipt_url = faucet::valid_status_url(
                ["receiptUrl", "receipt_url", "statusUrl", "status_url", "pollUrl", "poll_url"]
                    .iter()
                    .find_map(|k| data.get(k).and_then(|v| v.as_str())),
            );
            save_claim(
                agent,
                json!({
                    "address": addr, "nonce": nonce, "receipt": o.receipt,
                    "receiptUrl": receipt_url, "status": "queued",
                    "reason": "pending", "reasonCode": "pending",
                    "retryAfterSeconds": o.retry_after_secs,
                    "nextEligibleAt": o.next_eligible_at, "nextFreeAt": o.next_free_at,
                    "nextAt": row_next_at(&o), "submittedAt": iso_ms(now_ms()),
                }),
            );
            let mut o2 = o.clone();
            o2.http_status = 202;
            o2.reason = "pending".into();
            o2.reason_code = "pending".into();
            NativeShot { outcome: o2, claim_status: "queued".into(), note }
        }
        ClaimKind::Granted => {
            clear_claim(agent);
            NativeShot { outcome: o, claim_status: "finalized".into(), note }
        }
        ClaimKind::Refused => {
            save_claim(
                agent,
                json!({
                    "address": addr, "nonce": nonce, "status": "refused",
                    "reason": o.reason, "reasonCode": o.reason_code,
                    "queue": o.queue, "action": o.action, "reusable": o.reusable,
                    "httpStatus": o.http_status, "retryAfterSeconds": o.retry_after_secs,
                    "nextEligibleAt": o.next_eligible_at, "nextFreeAt": o.next_free_at,
                    "nextAt": row_next_at(&o), "submittedAt": iso_ms(now_ms()),
                }),
            );
            NativeShot { outcome: o, claim_status: "refused".into(), note }
        }
        ClaimKind::Unknown => {
            let status = if o.receipt.is_some() { "queued" } else { "unknown" };
            let mut row = json!({
                "address": addr, "nonce": nonce, "status": status,
                "reason": o.reason, "reasonCode": o.reason_code,
                "queue": o.queue, "action": o.action, "reusable": true,
                "httpStatus": o.http_status, "retryAfterSeconds": o.retry_after_secs,
                "nextEligibleAt": o.next_eligible_at, "nextFreeAt": o.next_free_at,
                "nextAt": row_next_at(&o), "submittedAt": iso_ms(now_ms()),
            });
            if let Some(r) = &o.receipt {
                row["receipt"] = json!(r);
                row["receiptUrl"] = json!(faucet::STATUS_URL);
            }
            save_claim(agent, row);
            NativeShot { outcome: o, claim_status: status.into(), note }
        }
    };
    NativeResult::Done(shot)
}

/// Native receipt poll: no unlock/signing, bearer via stdin config.
pub fn native_status(agent: &AgentConfig, transport: &dyn FaucetTransport) -> NativeResult {
    let _lock = match ClaimLock::acquire(agent) {
        Some(l) => l,
        None => return lock_busy(),
    };
    let claim = read_claim(agent);
    let receipt = claim
        .as_ref()
        .and_then(|c| c.get("receipt"))
        .and_then(|v| v.as_str())
        .filter(|r| faucet::valid_receipt(r))
        .map(String::from);
    let receipt = match receipt {
        Some(r) => r,
        None => {
            if let Some(mut c) = claim.clone() {
                if c.get("status").and_then(|v| v.as_str()) == Some("queued") {
                    if let Some(obj) = c.as_object_mut() {
                        obj.insert("status".into(), json!("refused"));
                        obj.insert("reason".into(), json!("receipt_invalid"));
                        obj.insert("reasonCode".into(), json!("receipt_invalid"));
                        obj.insert("reusable".into(), json!(false));
                        obj.insert("retryAfterSeconds".into(), json!(30));
                        obj.insert("nextAt".into(), json!(iso_ms(now_ms() + 30_000)));
                        obj.remove("receipt");
                        obj.remove("receiptUrl");
                    }
                    save_claim(agent, c);
                }
            }
            let mut o = local_outcome("no_pending_claim", 0, 0, false);
            o.kind = ClaimKind::Refused;
            return NativeResult::Done(NativeShot {
                outcome: o,
                claim_status: "none".into(),
                note: String::new(),
            });
        }
    };
    let claim = claim.unwrap();
    let poll_url = faucet::valid_status_url(
        claim.get("receiptUrl").and_then(|v| v.as_str()),
    );
    let resp = match transport.call("GET", &poll_url, None, Some(&receipt), 15) {
        Ok(r) => r,
        Err(exit) => {
            // Preserve queued receipt, retry in 30s (bridge catch path).
            let mut row = claim.clone();
            if let Some(obj) = row.as_object_mut() {
                obj.insert("retryAfterSeconds".into(), json!(30));
                obj.insert("nextAt".into(), json!(iso_ms(now_ms() + 30_000)));
            }
            save_claim(agent, row);
            return NativeResult::Done(transport_error(exit));
        }
    };
    let data = data_obj(&resp);
    let o = faucet::parse_outcome(resp.status, &data, resp.retry_after, true, Some(&receipt));
    let shot = match o.kind {
        ClaimKind::Granted => {
            clear_claim(agent);
            NativeShot { outcome: o, claim_status: "finalized".into(), note: String::new() }
        }
        ClaimKind::Queued => {
            let mut row = claim.clone();
            if let Some(obj) = row.as_object_mut() {
                obj.insert("status".into(), json!("queued"));
                obj.insert(
                    "receipt".into(),
                    json!(o.receipt.clone().unwrap_or_else(|| receipt.clone())),
                );
                obj.insert("receiptUrl".into(), json!(poll_url));
                obj.insert("retryAfterSeconds".into(), json!(o.retry_after_secs));
                obj.insert("nextEligibleAt".into(), json!(o.next_eligible_at));
                obj.insert("nextFreeAt".into(), json!(o.next_free_at));
                obj.insert("nextAt".into(), row_next_at(&o));
            }
            save_claim(agent, row);
            let mut o2 = o.clone();
            o2.reason = "pending".into();
            o2.reason_code = "pending".into();
            NativeShot { outcome: o2, claim_status: "queued".into(), note: String::new() }
        }
        ClaimKind::Refused => {
            let mut row = claim.clone();
            if let Some(obj) = row.as_object_mut() {
                obj.insert("status".into(), json!("refused"));
                obj.insert("reason".into(), json!(o.reason));
                obj.insert("reasonCode".into(), json!(o.reason_code));
                obj.insert("queue".into(), json!(o.queue));
                obj.insert("action".into(), json!(o.action));
                obj.insert("reusable".into(), json!(o.reusable));
                obj.insert("httpStatus".into(), json!(o.http_status));
                obj.insert("retryAfterSeconds".into(), json!(o.retry_after_secs));
                obj.insert("nextEligibleAt".into(), json!(o.next_eligible_at));
                obj.insert("nextFreeAt".into(), json!(o.next_free_at));
                obj.insert("nextAt".into(), row_next_at(&o));
                obj.remove("receipt");
                obj.remove("receiptUrl");
            }
            save_claim(agent, row);
            NativeShot { outcome: o, claim_status: "refused".into(), note: String::new() }
        }
        ClaimKind::Unknown => {
            // #139 stuck-receipt reconcile: 01/06/08 receipts queued
            // 24-26 Dec then status 502 empty-reason on EVERY poll for
            // 2-3.4 days (1.8k-3.3k polls) while /limits healthy.
            // Official guidance for unknown/202/502: replay the SAME
            // signed claim with the SAME nonce (never fresh). After 3
            // consecutive 502 polls, replay POST same nonce at most
            // every 120s; keep old receipt unless server grants,
            // requeues with a new receipt, or definitively refuses.
            let streak = claim.get("poll502Streak").and_then(crate::util::json_f64).unwrap_or(0.0) as i64;
            let streak = if resp.status == 502 { streak + 1 } else { 0 };
            let last_replay = claim.get("lastReplayAt").and_then(crate::util::json_f64).unwrap_or(0.0) as i64;
            let now_s = now_ms() / 1000;
            // #140 Kriptolia 0.1.30 (28 Dec): status-502 means faucet
            // dropped claim unpaid; after >=5 such polls over >=5min
            // with no queued/paid answer, abandon and sign FRESH nonce
            // (official guide). Legacy stuck rows (streak>=3, no since)
            // have already waited days, so backdate. Late grant still
            // caught by balance-delta verify; never paid twice.
            let since = claim.get("poll502Since").and_then(crate::util::json_f64).map(|v| v as i64)
                .unwrap_or(if streak >= 3 { now_s - 300 } else { now_s });
            if resp.status == 502 && streak >= 5 && now_s - since >= 300 {
                let mut row = claim.clone();
                if let Some(obj) = row.as_object_mut() {
                    obj.insert("status".into(), json!("refused"));
                    obj.insert("reason".into(), json!("dropped_502_fresh_nonce"));
                    obj.insert("reasonCode".into(), json!("dropped_502_fresh_nonce"));
                    obj.insert("reusable".into(), json!(false));
                    obj.insert("retryAfterSeconds".into(), json!(30));
                    obj.insert("nextAt".into(), json!(iso_ms(now_ms() + 30_000)));
                    obj.remove("receipt"); obj.remove("receiptUrl");
                    obj.remove("poll502Streak"); obj.remove("poll502Since");
                }
                save_claim(agent, row);
                let mut o2 = o.clone();
                o2.kind = ClaimKind::Refused; o2.reusable = false;
                o2.reason = "dropped_502_fresh_nonce".into();
                o2.reason_code = "dropped_502_fresh_nonce".into();
                o2.retry_after_secs = 30;
                return NativeResult::Done(NativeShot { outcome: o2, claim_status: "refused".into(),
                    note: format!("dropped_502 streak={} age_s={}", streak, now_s - since) });
            }
            if streak >= 3 && now_s - last_replay >= 120 { // #139 replay is a busy-lottery shot like submit; 600s lost slots
                let addr = claim.get("address").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let nonce = match claim.get("nonce") {
                    Some(Value::String(n)) => n.clone(),
                    Some(other) => other.to_string(),
                    None => String::new(),
                };
                if !addr.is_empty() && !nonce.is_empty() {
                    if let Ok((sig, _msg, _ms)) = sign_claim(agent, &addr, &nonce) {
                        let body = json!({"address": addr, "nonce": nonce,
                            "signature": format!("0x{}", keystore::hex_encode(&sig)), "async": true});
                        if let Ok(rresp) = transport.call("POST", faucet::CLAIM_URL, Some(&body.to_string()), None, 30) {
                            let rdata = data_obj(&rresp);
                            let ro = faucet::parse_outcome(rresp.status, &rdata, rresp.retry_after, false, None);
                            let note = format!("stuck_receipt_replay same_nonce streak={} replay_status={} replay_reason={}", streak, rresp.status, ro.reason_code);
                            match ro.kind {
                                ClaimKind::Granted => {
                                    clear_claim(agent);
                                    return NativeResult::Done(NativeShot { outcome: ro, claim_status: "finalized".into(), note });
                                }
                                ClaimKind::Queued => {
                                    let mut row = claim.clone();
                                    if let Some(obj) = row.as_object_mut() {
                                        obj.insert("status".into(), json!("queued"));
                                        if let Some(r) = &ro.receipt { obj.insert("receipt".into(), json!(r)); }
                                        obj.insert("receiptUrl".into(), json!(faucet::STATUS_URL));
                                        obj.insert("poll502Streak".into(), json!(0));
                                        obj.insert("lastReplayAt".into(), json!(now_s));
                                        obj.insert("retryAfterSeconds".into(), json!(ro.retry_after_secs.max(30)));
                                        obj.insert("nextAt".into(), row_next_at(&ro));
                                    }
                                    save_claim(agent, row);
                                    let mut ro2 = ro.clone(); ro2.reason = "pending".into(); ro2.reason_code = "pending".into();
                                    return NativeResult::Done(NativeShot { outcome: ro2, claim_status: "queued".into(), note });
                                }
                                ClaimKind::Refused if !ro.reusable => {
                                    let mut row = claim.clone();
                                    if let Some(obj) = row.as_object_mut() {
                                        obj.insert("status".into(), json!("refused"));
                                        obj.insert("reason".into(), json!(ro.reason));
                                        obj.insert("reasonCode".into(), json!(ro.reason_code));
                                        obj.insert("reusable".into(), json!(false));
                                        obj.insert("httpStatus".into(), json!(ro.http_status));
                                        obj.insert("retryAfterSeconds".into(), json!(ro.retry_after_secs.max(30)));
                                        obj.insert("nextAt".into(), row_next_at(&ro));
                                        obj.remove("receipt"); obj.remove("receiptUrl");
                                    }
                                    save_claim(agent, row);
                                    return NativeResult::Done(NativeShot { outcome: ro, claim_status: "refused".into(), note });
                                }
                                _ => {
                                    let mut row = claim.clone();
                                    if let Some(obj) = row.as_object_mut() {
                                        obj.insert("status".into(), json!("queued"));
                                        obj.insert("poll502Streak".into(), json!(streak));
                                        obj.insert("poll502Since".into(), json!(since));
                                        obj.insert("lastReplayAt".into(), json!(now_s));
                                        obj.insert("retryAfterSeconds".into(), json!(60));
                                        obj.insert("nextAt".into(), json!(iso_ms(now_ms() + 60_000)));
                                    }
                                    save_claim(agent, row);
                                    return NativeResult::Done(NativeShot { outcome: o, claim_status: "unknown".into(), note });
                                }
                            }
                        }
                    }
                }
            }
            let mut row = claim.clone();
            if let Some(obj) = row.as_object_mut() {
                obj.insert("status".into(), json!("queued"));
                obj.insert("poll502Streak".into(), json!(streak));
                if resp.status == 502 { obj.insert("poll502Since".into(), json!(since)); }
                obj.insert("retryAfterSeconds".into(), json!(o.retry_after_secs));
                obj.insert("nextAt".into(), row_next_at(&o));
            }
            save_claim(agent, row);
            NativeShot { outcome: o, claim_status: "unknown".into(), note: format!("poll502_streak={}", streak) }
        }
    };
    NativeResult::Done(shot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    const ADDR: &str = "5GEiBYPCARRivT5MkWpZQrgnbVzhM6xskY8nAENe2qAHgJhm";

    struct Scripted {
        responses: Mutex<Vec<Result<HttpResponse, i32>>>,
        calls: Mutex<Vec<(String, String, Option<String>, bool)>>,
    }
    impl Scripted {
        fn new(rs: Vec<Result<HttpResponse, i32>>) -> Scripted {
            Scripted { responses: Mutex::new(rs), calls: Mutex::new(vec![]) }
        }
    }
    impl FaucetTransport for Scripted {
        fn call(
            &self,
            method: &str,
            url: &str,
            body_json: Option<&str>,
            bearer: Option<&str>,
            _t: u64,
        ) -> Result<HttpResponse, i32> {
            self.calls.lock().unwrap().push((
                method.into(),
                url.into(),
                body_json.map(String::from),
                bearer.is_some(),
            ));
            let mut rs = self.responses.lock().unwrap();
            if rs.is_empty() {
                Err(7)
            } else {
                rs.remove(0)
            }
        }
    }
    fn resp(status: i64, body: &str) -> Result<HttpResponse, i32> {
        Ok(HttpResponse { status, body: body.into(), retry_after: 0, curl_exit: 0 })
    }
    fn test_agent(tag: &str, password: &str, address: &str) -> AgentConfig {
        let dir = std::env::temp_dir().join(format!(
            "flop-native-test-{}-{}",
            tag,
            crate::util::rand_u64()
        ));
        std::fs::create_dir_all(dir.join("keys")).unwrap();
        std::fs::create_dir_all(dir.join("state")).unwrap();
        std::fs::write(
            dir.join("keys/agent-04.json"),
            include_str!("../fixtures/throwaway-keystore.json"),
        )
        .unwrap();
        std::fs::write(dir.join("keys/.password"), password).unwrap();
        AgentConfig {
            num: 4,
            base_dir: dir.clone(),
            address: address.into(),
            did: String::new(),
            keystore: dir.join("keys/agent-04.json"),
            password_file: dir.join("keys/.password"),
            low_balance_enabled: false,
            escrow_cap: 2.5,
            sdk_fee_max: 1.0,
            sdk_ceiling_mult: 85.0,
            funded_sdk_approved: false, fee_canary_approved: false,
            max_parallel: 1,
            max_attempts_per_day: 24,
            env: BTreeMap::new(),
        }
    }
    fn claim_row(agent: &AgentConfig) -> Value {
        serde_json::from_str(
            &std::fs::read_to_string(agent.state_dir().join("faucet_claim.json")).unwrap(),
        )
        .unwrap()
    }
    fn done(r: NativeResult) -> NativeShot {
        match r {
            NativeResult::Done(s) => s,
            NativeResult::Fallback(why) => panic!("unexpected fallback: {}", why),
        }
    }

    #[test]
    fn submit_queue_busy_keeps_nonce_then_grant_clears() {
        let agent = test_agent("busy", "throwaway-pw-alpha\n", ADDR);
        let t = Scripted::new(vec![
            resp(503, r#"{"reason":"faucet_busy","queue":"busy","retryAfterSeconds":45}"#),
            resp(202, r#"{"status":"queued","receipt":"rcpt-12345678","retryAfterSeconds":30}"#),
        ]);
        let s = done(native_submit(&agent, "111", &t));
        assert_eq!(s.claim_status, "refused");
        assert!(s.outcome.reusable, "queue-busy reusable");
        let row = claim_row(&agent);
        assert_eq!(row["nonce"], "111");
        assert_eq!(row["status"], "refused");
        // next shot: engine passes a fresh nonce, native must reuse 111
        let s = done(native_submit(&agent, "222", &t));
        assert_eq!(s.claim_status, "queued");
        let row = claim_row(&agent);
        assert_eq!(row["nonce"], "111", "same nonce resubmitted unchanged");
        assert_eq!(row["receipt"], "rcpt-12345678");
        // POST bodies: same nonce, signature present, async true
        let calls = t.calls.lock().unwrap();
        for c in calls.iter() {
            let b: Value = serde_json::from_str(c.2.as_ref().unwrap()).unwrap();
            assert_eq!(b["nonce"], "111");
            assert_eq!(b["address"], ADDR);
            assert_eq!(b["async"], true);
            assert!(b["signature"].as_str().unwrap().starts_with("0x"));
            assert_eq!(b["signature"].as_str().unwrap().len(), 130);
        }
        // claim file mode 600 (receipt bearer)
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(agent.state_dir().join("faucet_claim.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        // poll -> granted clears claim
        let t2 = Scripted::new(vec![resp(200, r#"{"success":true,"amount":10}"#)]);
        let s = done(native_status(&agent, &t2));
        assert_eq!(s.claim_status, "finalized");
        assert_eq!(s.outcome.kind, ClaimKind::Granted);
        assert!(!agent.state_dir().join("faucet_claim.json").exists());
        assert!(t2.calls.lock().unwrap()[0].3, "bearer sent on poll");
    }
    #[test]
    fn daily_cap_keeps_nonce_terminal_fresh_spend_missing_backoff() {
        let agent = test_agent("caps", "throwaway-pw-alpha", ADDR);
        let t = Scripted::new(vec![
            resp(429, r#"{"reasonCode":"agent_daily_cap","retryAfterSeconds":3600}"#),
            resp(403, r#"{"reason":"agent_spend_missing"}"#),
            resp(400, r#"{"reason":"nonce_reused"}"#),
        ]);
        let s = done(native_submit(&agent, "1000", &t));
        assert!(s.outcome.reusable, "agent cap keeps nonce");
        assert_eq!(claim_row(&agent)["nonce"], "1000");
        // spend-missing: terminal for this claim, retry >=300 (post_shot)
        let s = done(native_submit(&agent, "2000", &t));
        assert_eq!(s.outcome.reason_code, "agent_spend_missing");
        assert!(!s.outcome.reusable);
        let post = faucet::post_shot(&s.outcome, false);
        assert!(post.needs_spend);
        assert_eq!(post.blocked_until_delta, Some(300));
        // nonce sent was still 1000 (cap kept it), next terminal -> fresh
        let calls = t.calls.lock().unwrap();
        let b: Value = serde_json::from_str(calls[1].2.as_ref().unwrap()).unwrap();
        assert_eq!(b["nonce"], "1000");
        drop(calls);
        let s = done(native_submit(&agent, "3000", &t));
        assert_eq!(s.outcome.reason_code, "nonce_reused");
        let calls = t.calls.lock().unwrap();
        let b: Value = serde_json::from_str(calls[2].2.as_ref().unwrap()).unwrap();
        assert_eq!(b["nonce"], "3000", "terminal outcome minted fresh nonce");
    }
    #[test]
    fn transport_error_preserves_submitted_unknown_no_fallback() {
        let agent = test_agent("terr", "throwaway-pw-alpha", ADDR);
        let t = Scripted::new(vec![Err(28)]);
        let s = done(native_submit(&agent, "555", &t));
        assert_eq!(s.outcome.http_status, 0);
        assert_eq!(s.outcome.reason, "transport_error_28");
        assert!(s.outcome.reusable);
        let row = claim_row(&agent);
        assert_eq!(row["status"], "submitted_unknown");
        assert_eq!(row["nonce"], "555");
        // ip_* 429 outcome class: reusable + post_shot rotates egress
        let t = Scripted::new(vec![resp(429, r#"{"reason":"ip_cooldown","retryAfterSeconds":900}"#)]);
        let s = done(native_submit(&agent, "666", &t));
        assert_eq!(s.outcome.reason_code, "ip_cooldown");
        let post = faucet::post_shot(&s.outcome, true);
        assert_eq!(post.cool_egress_secs, Some(900));
        assert!(post.release_sticky);
        // agent-cap 429 must NOT rotate
        let t = Scripted::new(vec![resp(429, r#"{"reason":"agent_daily_cap","retryAfterSeconds":900}"#)]);
        let s = done(native_submit(&agent, "777", &t));
        assert_eq!(faucet::post_shot(&s.outcome, true).cool_egress_secs, None);
    }
    #[test]
    fn fallback_on_wrong_password_and_address_mismatch() {
        let agent = test_agent("wrongpw", "not-the-password", ADDR);
        let t = Scripted::new(vec![]);
        match native_submit(&agent, "999", &t) {
            NativeResult::Fallback(why) => assert!(why.starts_with("unlock_failed"), "{}", why),
            NativeResult::Done(_) => panic!("must fall back pre-POST"),
        }
        assert_eq!(t.calls.lock().unwrap().len(), 0, "nothing POSTed");
        // submitted_unknown row persisted before unlock (bridge order),
        // so the Node fallback shot reuses the same nonce
        assert_eq!(claim_row(&agent)["nonce"], "999");
        assert_eq!(claim_row(&agent)["status"], "submitted_unknown");

        let agent = test_agent(
            "mismatch",
            "throwaway-pw-alpha",
            "5FHneW46xGXgs5mUiveU4sbTyGBzmstUspZC92UhjJM694ty",
        );
        let t = Scripted::new(vec![]);
        match native_submit(&agent, "888", &t) {
            NativeResult::Fallback(why) => assert_eq!(why, "keystore_address_mismatch"),
            NativeResult::Done(_) => panic!("must refuse + fall back"),
        }
        assert_eq!(t.calls.lock().unwrap().len(), 0, "never signs for other address");
    }
    #[test]
    fn poll_states_and_queued_never_overwritten() {
        let agent = test_agent("poll", "throwaway-pw-alpha", ADDR);
        save_claim(
            &agent,
            json!({"address": ADDR, "nonce": "42", "status": "queued",
                   "receipt": "rcpt-abcdefgh", "receiptUrl": faucet::STATUS_URL,
                   "retryAfterSeconds": 30}),
        );
        // submit while queued -> pending, no POST, row untouched
        let t = Scripted::new(vec![]);
        let s = done(native_submit(&agent, "43", &t));
        assert_eq!(s.claim_status, "queued");
        assert_eq!(s.outcome.http_status, 202);
        assert_eq!(t.calls.lock().unwrap().len(), 0);
        assert_eq!(claim_row(&agent)["nonce"], "42");
        // poll 429 keeps receipt queued
        let t = Scripted::new(vec![resp(429, r#"{"reason":"addr_rate_limit"}"#)]);
        let s = done(native_status(&agent, &t));
        assert_eq!(s.claim_status, "queued");
        assert_eq!(claim_row(&agent)["receipt"], "rcpt-abcdefgh");
        // poll transport error keeps receipt
        let t = Scripted::new(vec![Err(7)]);
        let s = done(native_status(&agent, &t));
        assert_eq!(s.outcome.reason, "transport_error_7");
        assert_eq!(claim_row(&agent)["receipt"], "rcpt-abcdefgh");
        // poll refused deletes receipt
        let t = Scripted::new(vec![resp(403, r#"{"reason":"agent_spend_missing"}"#)]);
        let s = done(native_status(&agent, &t));
        assert_eq!(s.claim_status, "refused");
        assert!(claim_row(&agent).get("receipt").is_none());
        // no pending claim
        let s = done(native_status(&agent, &Scripted::new(vec![])));
        assert_eq!(s.claim_status, "none");
        assert_eq!(s.outcome.reason, "no_pending_claim");
    }
    #[test]
    fn stuck_receipt_502_replays_same_nonce() {
        let agent = test_agent("stuck", "throwaway-pw-alpha", ADDR);
        save_claim(&agent, json!({"address": ADDR, "nonce": "42", "status": "queued",
            "receipt": "rcpt-abcdefgh", "receiptUrl": faucet::STATUS_URL, "retryAfterSeconds": 30}));
        for i in 1..=2 {
            let t = Scripted::new(vec![resp(502, "{}")]);
            let s = done(native_status(&agent, &t));
            assert_eq!(s.claim_status, "unknown");
            assert_eq!(claim_row(&agent)["poll502Streak"], i);
            assert_eq!(t.calls.lock().unwrap().len(), 1, "poll only before streak 3");
        }
        // 3rd 502 -> same-nonce replay POST, server requeues new receipt
        let t = Scripted::new(vec![resp(502, "{}"),
            resp(202, r#"{"status":"queued","receipt":"rcpt-newreceipt","retryAfterSeconds":30}"#)]);
        let s = done(native_status(&agent, &t));
        assert_eq!(s.claim_status, "queued");
        assert!(s.note.contains("stuck_receipt_replay"), "{}", s.note);
        assert_eq!(claim_row(&agent)["receipt"], "rcpt-newreceipt");
        assert_eq!(claim_row(&agent)["nonce"], "42", "same nonce, never fresh");
        assert_eq!(t.calls.lock().unwrap().len(), 2);
    }
    #[test]
    fn dropped_502_abandons_for_fresh_nonce() {
        let agent = test_agent("drop502", "throwaway-pw-alpha", ADDR);
        let old = now_ms() / 1000 - 400;
        save_claim(&agent, json!({"address": ADDR, "nonce": "42", "status": "queued",
            "receipt": "rcpt-abcdefgh", "receiptUrl": faucet::STATUS_URL,
            "poll502Streak": 4, "poll502Since": old, "retryAfterSeconds": 30}));
        let t = Scripted::new(vec![resp(502, "{}")]);
        let s = done(native_status(&agent, &t));
        assert_eq!(s.claim_status, "refused");
        assert_eq!(s.outcome.reason_code, "dropped_502_fresh_nonce");
        assert!(!s.outcome.reusable, "fresh nonce next submit");
        assert!(claim_row(&agent).get("receipt").is_none());
        assert_eq!(t.calls.lock().unwrap().len(), 1, "poll only, no replay");
    }
    #[test]
    fn claim_lock_busy_and_stale_break() {
        let agent = test_agent("lock", "throwaway-pw-alpha", ADDR);
        let path = agent.state_dir().join("faucet_claim.lock");
        let held = ClaimLock::acquire_wait(&path, Duration::from_millis(10)).unwrap();
        assert!(
            ClaimLock::acquire_wait(&path, Duration::from_millis(150)).is_none(),
            "second holder refused (bridge claim_lock_busy)"
        );
        drop(held);
        assert!(ClaimLock::acquire_wait(&path, Duration::from_millis(10)).is_some());
    }
    #[test]
    fn shadow_hashes_match_phase1_signature() {
        let agent = test_agent("shadow", "throwaway-pw-alpha", ADDR);
        let (sig, msg, _ms) = sign_claim(&agent, ADDR, "1760000000000").unwrap();
        let (sig_hash, msg_hash) = shadow_hashes(&sig, &msg);
        // sha256 of the Phase 1 Node-identical signature bytes
        let sig_bytes: Vec<u8> = (0..64)
            .map(|i| {
                u8::from_str_radix(
                    &"677c965109933326a168f6f36bf3c5a7df9b611720512cadcc2207fc766305c53ad7b9cb13afa6dc36c985baaafb34d8475cd71a721d413640f35880f87d8808"
                        [i * 2..i * 2 + 2],
                    16,
                )
                .unwrap()
            })
            .collect();
        assert_eq!(sig_hash, sha256_hex(&sig_bytes));
        assert_eq!(msg_hash, sha256_hex(msg.as_bytes()));
        assert_ne!(sig_hash, msg_hash);
    }
}
