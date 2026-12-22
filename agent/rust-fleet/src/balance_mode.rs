//! Wallet lifecycle threshold modes (17 Dec 2026, user-approved).
//!
//! One `BalanceMode` is resolved once per agent cycle from the mode
//! balance (free balance + known locked escrow) and persisted to
//! `state/balance_mode.json`. Every spend/scan/sniper/dashboard
//! decision in that cycle reads the same resolved mode, so caps can
//! never disagree mid-cycle.
//!
//! Thresholds (hysteresis, so a wallet hovering on a boundary does
//! not flap between paths):
//!   dip-queue   enter mode-balance < 0.90, exit >= 1.10
//!   bootstrap   0.90 <= mode-balance < 3.0 (dip-queue holds to 1.10)
//!   funded-cli  mode-balance >= 3.0, exit < 2.60
//!   funded-sdk  mode-balance >= 3.0 AND FUNDED_SDK_APPROVED=1 in the
//!               agent's OWN run-loop.sh AND session_open_mode=sdk.
//!               Hard-off below 3.0 exactly (no hysteresis): SDK
//!               privileges (escrow cap <=27, fee <=1.38, ceiling
//!               <=110x #118) exist only in this mode. Balance alone
//!               never grants them — a friend at 50 FLOP with
//!               approved=0 stays funded-cli (cap 2.5, fee 1.0,
//!               >=49x refused) forever until a human approves.
//!
//! Locked escrow: mode balance = free + sum of known locked escrow
//! (known_channels.json entries carrying an amount). If a known
//! channel has no recorded amount the locked total is UNKNOWN and
//! downgrades freeze (previous mode is kept) — except the funded-sdk
//! hard-off, which always fires below 3.0 free+known. Upgrades are
//! never frozen. Unknown free balance also freezes (previous mode
//! kept; first-ever resolution defaults to dip-queue, the most
//! restrictive mode, and spend still refuses on unread balance).
//!
//! refill_unlocked (named explicitly, behaviour unchanged): when
//! MintFleet says refill is unlocked the wallet has graduated — the
//! low-balance bootstrap sizing no longer applies
//! (`low_balance_eligible` requires !refill_unlocked) even below
//! 3.0, and the faucet refill (2x settled miner-paid, min 10,
//! cap 1000/day) is claimable. Mode resolution itself is purely
//! balance/approval based; refill state is recorded alongside.
//!
//! Wallet lifecycle rule verdict (17 Dec 2026): stuck wallets are
//! KEPT — never deleted or replaced. The starter grant (5 FLOP) is
//! first-time zero-balance only, so a replacement wallet would not
//! even re-grant reliably, and common-control grouping makes
//! rotation a rules risk. Replacement is archive-only and requires
//! written FLOP Labs OK + the wallet owner's consent (docs/SETUP.md).
use serde_json::{json, Value};

pub const DIP_ENTER_BELOW: f64 = 0.90;
pub const DIP_EXIT_AT: f64 = 1.10;
pub const FUNDED_ENTER_AT: f64 = 3.0;
pub const FUNDED_CLI_EXIT_BELOW: f64 = 2.60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BalanceMode {
    DipQueue,
    Bootstrap,
    FundedCli,
    FundedSdk,
}
impl BalanceMode {
    pub fn label(&self) -> &'static str {
        match self {
            BalanceMode::DipQueue => "dip-queue",
            BalanceMode::Bootstrap => "bootstrap",
            BalanceMode::FundedCli => "funded-cli",
            BalanceMode::FundedSdk => "funded-sdk",
        }
    }
    pub fn parse(s: &str) -> Option<BalanceMode> {
        match s.trim() {
            "dip-queue" => Some(BalanceMode::DipQueue),
            "bootstrap" => Some(BalanceMode::Bootstrap),
            "funded-cli" => Some(BalanceMode::FundedCli),
            "funded-sdk" => Some(BalanceMode::FundedSdk),
            _ => None,
        }
    }
    /// Privilege rank for downgrade detection (funded-sdk highest).
    pub fn rank(&self) -> u8 {
        match self {
            BalanceMode::DipQueue => 0,
            BalanceMode::Bootstrap => 1,
            BalanceMode::FundedCli => 2,
            BalanceMode::FundedSdk => 3,
        }
    }
    pub fn is_sdk(&self) -> bool {
        *self == BalanceMode::FundedSdk
    }
    /// Next threshold a human/dashboard should watch, given the
    /// current mode balance. (threshold, description)
    pub fn next_threshold(&self, mode_balance: f64) -> (f64, &'static str) {
        match self {
            BalanceMode::DipQueue => (DIP_EXIT_AT, "exit dip-queue to bootstrap at >=1.10"),
            BalanceMode::Bootstrap => {
                if mode_balance < DIP_ENTER_BELOW {
                    (DIP_ENTER_BELOW, "enter dip-queue below 0.90")
                } else {
                    (FUNDED_ENTER_AT, "enter funded at >=3.00")
                }
            }
            BalanceMode::FundedCli => (FUNDED_CLI_EXIT_BELOW, "exit funded-cli to bootstrap below 2.60"),
            BalanceMode::FundedSdk => (FUNDED_ENTER_AT, "funded-sdk hard-off below 3.00"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModeResolution {
    pub mode: BalanceMode,
    pub mode_balance: Option<f64>, // free + known locked; None if free unknown
    pub free_balance: Option<f64>,
    pub locked_known: f64,
    pub locked_unknown: bool, // a known channel without a recorded amount
    pub frozen: bool,         // downgrade frozen (unknown locked / unknown free)
    pub reason: String,
}

/// A known_channels entry still parks escrow unless chain state
/// proved it closed (#123: closed entries overstated parked /
/// locked totals on dashboard + mode balance until the next
/// reclaim scan dropped them). Missing/unknown state = parked
/// (fail-safe: never hide possibly-locked escrow).
pub fn is_parked(e: &Value) -> bool {
    !matches!(
        e.get("channel_state").and_then(|v| v.as_str()),
        Some(s) if s.eq_ignore_ascii_case("closed")
    )
}

/// Sum known locked escrow from known_channels.json entries.
/// Returns (known_total, has_unknown_amount). An empty list is a
/// known zero. Entries may carry escrowFlop / escrow_flop / escrow.
/// Closed entries are excluded (is_parked); known_channels()
/// itself is NOT filtered (reclaim scan still sees/drops them).
pub fn locked_escrow(channels: &[Value]) -> (f64, bool) {
    let mut total = 0.0;
    let mut unknown = false;
    for e in channels.iter().filter(|e| is_parked(e)) {
        let amt = ["escrowFlop", "escrow_flop", "escrow", "locked_flop"]
            .iter()
            .find_map(|k| e.get(k).and_then(crate::util::json_f64));
        match amt {
            Some(a) if a >= 0.0 => total += a,
            _ => unknown = true,
        }
    }
    (total, unknown)
}

/// Pure mode resolution. `prev` is the persisted mode from the last
/// cycle (hysteresis + freeze anchor); `approved` is
/// FUNDED_SDK_APPROVED=1 from the agent's own run-loop.sh only;
/// `session_sdk` is state/session_open_mode=sdk.
pub fn resolve(
    prev: Option<BalanceMode>,
    free: Option<f64>,
    locked_known: f64,
    locked_unknown: bool,
    approved: bool,
    session_sdk: bool,
) -> ModeResolution {
    let mk = |mode, mode_balance, frozen, reason: String| ModeResolution {
        mode,
        mode_balance,
        free_balance: free,
        locked_known,
        locked_unknown,
        frozen,
        reason,
    };
    let free = match free {
        Some(f) => f,
        None => {
            // Unknown free balance: freeze at previous mode (spend
            // refuses on unread balance anyway); first-ever = most
            // restrictive.
            let mode = prev.unwrap_or(BalanceMode::DipQueue);
            return mk(mode, None, true, "free balance unknown — mode frozen".into());
        }
    };
    let bal = free + locked_known;
    // Candidate mode from thresholds + hysteresis vs prev.
    let funded = bal >= FUNDED_ENTER_AT
        || (prev == Some(BalanceMode::FundedCli) && bal >= FUNDED_CLI_EXIT_BELOW);
    let candidate = if bal >= FUNDED_ENTER_AT && approved && session_sdk {
        BalanceMode::FundedSdk
    } else if funded {
        BalanceMode::FundedCli
    } else if bal < DIP_ENTER_BELOW
        || (prev == Some(BalanceMode::DipQueue) && bal < DIP_EXIT_AT)
    {
        BalanceMode::DipQueue
    } else {
        BalanceMode::Bootstrap
    };
    // Unknown locked escrow freezes downgrades (the true balance is
    // >= what we computed, so the wallet may not really have
    // crossed down) — except funded-sdk hard-off below 3.0, which
    // always fires: SDK privileges never survive below 3.0.
    if locked_unknown {
        if let Some(p) = prev {
            if candidate.rank() < p.rank() && p != BalanceMode::FundedSdk {
                return mk(
                    p,
                    Some(bal),
                    true,
                    format!(
                        "locked escrow amount unknown — downgrade {}->{} frozen at mode_balance={:.6}",
                        p.label(),
                        candidate.label(),
                        bal
                    ),
                );
            }
        }
    }
    let reason = format!(
        "mode_balance={:.6} (free={:.6} locked_known={:.6}{}) prev={} approved={} session_sdk={}",
        bal,
        free,
        locked_known,
        if locked_unknown { " +unknown" } else { "" },
        prev.map(|p| p.label()).unwrap_or("none"),
        approved as u8,
        session_sdk
    );
    mk(candidate, Some(bal), false, reason)
}

/// Effective caps for a resolved mode. Only funded-sdk may exceed
/// the fleet CLI caps; every other mode is hard-capped at escrow
/// 2.5 / fee 1.0 / >=49x refusal whatever run-loop.sh says.
pub fn effective_caps(
    mode: BalanceMode,
    configured_escrow_cap: f64,
    configured_sdk_fee_max: f64,
    configured_sdk_ceiling: f64,
) -> (f64, f64, f64) {
    if mode.is_sdk() {
        (
            configured_escrow_cap.min(27.0),
            configured_sdk_fee_max.min(1.38),
            configured_sdk_ceiling.min(110.0),
        )
    } else {
        (configured_escrow_cap.min(2.5), 1.0, 49.0)
    }
}

pub fn resolution_json(
    r: &ModeResolution,
    approved: bool,
    session_sdk: bool,
    refill_unlocked: bool,
    onboarding_stage: &str,
    configured_escrow_cap: f64,
    configured_sdk_fee_max: f64,
    configured_sdk_ceiling: f64,
    now: i64,
) -> Value {
    let (escrow_cap, fee_max, ceiling) = effective_caps(
        r.mode,
        configured_escrow_cap,
        configured_sdk_fee_max,
        configured_sdk_ceiling,
    );
    let (next_at, next_desc) = r.mode.next_threshold(r.mode_balance.unwrap_or(0.0));
    json!({
        "mode": r.mode.label(),
        "mode_balance_flop": r.mode_balance,
        "free_balance_flop": r.free_balance,
        "locked_known_flop": r.locked_known,
        "locked_unknown": r.locked_unknown,
        "frozen": r.frozen,
        "funded_sdk_approved": approved,
        "session_open_mode": if session_sdk { "sdk" } else { "cli" },
        "refill_unlocked": refill_unlocked,
        "refill_unlocked_behavior": "graduated: low-balance bootstrap sizing off, faucet refill claimable (unchanged)",
        "onboarding_stage": onboarding_stage,
        "effective_escrow_cap_flop": escrow_cap,
        "effective_fee_max_flop": fee_max,
        "effective_ceiling_mult": ceiling,
        "next_threshold_flop": next_at,
        "next_threshold": next_desc,
        "reason": r.reason,
        "resolved_utc": crate::util::iso_utc(now),
        "resolved_ts": now,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn r(prev: Option<BalanceMode>, bal: f64, approved: bool, sdk: bool) -> BalanceMode {
        resolve(prev, Some(bal), 0.0, false, approved, sdk).mode
    }
    #[test]
    fn boundaries_exact() {
        // dip-queue: enter <0.90, hold to <1.10, exit >=1.10
        assert_eq!(r(None, 0.899999, false, false), BalanceMode::DipQueue);
        assert_eq!(r(None, 0.90, false, false), BalanceMode::Bootstrap, "0.90 exactly is bootstrap");
        assert_eq!(r(Some(BalanceMode::DipQueue), 0.90, false, false), BalanceMode::DipQueue, "hysteresis holds");
        assert_eq!(r(Some(BalanceMode::DipQueue), 1.099999, false, false), BalanceMode::DipQueue);
        assert_eq!(r(Some(BalanceMode::DipQueue), 1.10, false, false), BalanceMode::Bootstrap, "1.10 exactly exits");
        assert_eq!(r(Some(BalanceMode::Bootstrap), 1.10, false, false), BalanceMode::Bootstrap);
        assert_eq!(r(Some(BalanceMode::Bootstrap), 0.899999, false, false), BalanceMode::DipQueue);
        // bootstrap upper edge / funded entry at 3.0 exactly
        assert_eq!(r(None, 2.999999, true, true), BalanceMode::Bootstrap);
        assert_eq!(r(None, 3.0, false, false), BalanceMode::FundedCli);
        assert_eq!(r(None, 3.0, true, true), BalanceMode::FundedSdk);
        // funded-cli hysteresis: exit <2.60, hold at 2.60
        assert_eq!(r(Some(BalanceMode::FundedCli), 2.60, false, false), BalanceMode::FundedCli, "2.60 exactly holds");
        assert_eq!(r(Some(BalanceMode::FundedCli), 2.599999, false, false), BalanceMode::Bootstrap);
        assert_eq!(r(Some(BalanceMode::Bootstrap), 2.60, false, false), BalanceMode::Bootstrap, "no entry below 3.0");
        // funded-sdk hard-off below 3.0 exactly, no hysteresis
        assert_eq!(r(Some(BalanceMode::FundedSdk), 2.999999, true, true), BalanceMode::Bootstrap, "hard-off, not funded-cli hold");
        assert_eq!(r(Some(BalanceMode::FundedSdk), 2.60, true, true), BalanceMode::Bootstrap);
        assert_eq!(r(Some(BalanceMode::FundedSdk), 3.0, true, true), BalanceMode::FundedSdk);
        // approval/flag removal drops sdk -> funded-cli at same balance
        assert_eq!(r(Some(BalanceMode::FundedSdk), 10.0, false, true), BalanceMode::FundedCli);
        assert_eq!(r(Some(BalanceMode::FundedSdk), 10.0, true, false), BalanceMode::FundedCli);
    }
    #[test]
    fn friend_balance_never_grants_sdk() {
        // Friend at 50 FLOP, approved=0: funded-cli, CLI caps, even
        // with session_open_mode=sdk and cap/1.38/110x config (#118).
        assert_eq!(r(None, 50.0, false, true), BalanceMode::FundedCli);
        assert_eq!(r(Some(BalanceMode::FundedCli), 50.0, false, true), BalanceMode::FundedCli);
        let (cap, fee, ceil) = effective_caps(BalanceMode::FundedCli, 5.0, 1.38, 110.0);
        assert_eq!((cap, fee, ceil), (2.5, 1.0, 49.0));
        let (cap, fee, ceil) = effective_caps(BalanceMode::FundedSdk, 5.0, 1.38, 110.0);
        assert_eq!((cap, fee, ceil), (5.0, 1.38, 110.0));
        // configured values above hard maxima clamp even in sdk mode
        let (cap, fee, ceil) = effective_caps(BalanceMode::FundedSdk, 99.0, 9.0, 900.0);
        assert_eq!((cap, fee, ceil), (27.0, 1.38, 110.0));
        for m in [BalanceMode::DipQueue, BalanceMode::Bootstrap] {
            assert_eq!(effective_caps(m, 5.0, 1.38, 110.0), (2.5, 1.0, 49.0));
        }
    }
    #[test]
    fn locked_escrow_and_freeze() {
        // known locked counts toward mode balance
        let res = resolve(None, Some(2.0), 1.5, false, true, true);
        assert_eq!(res.mode, BalanceMode::FundedSdk);
        assert_eq!(res.mode_balance, Some(3.5));
        // unknown locked freezes downgrade...
        let res = resolve(Some(BalanceMode::Bootstrap), Some(0.5), 0.0, true, false, false);
        assert_eq!(res.mode, BalanceMode::Bootstrap);
        assert!(res.frozen);
        let res = resolve(Some(BalanceMode::FundedCli), Some(1.0), 0.0, true, false, false);
        assert_eq!(res.mode, BalanceMode::FundedCli);
        assert!(res.frozen);
        // ...but never freezes an upgrade
        let res = resolve(Some(BalanceMode::DipQueue), Some(5.0), 0.0, true, false, false);
        assert_eq!(res.mode, BalanceMode::FundedCli);
        assert!(!res.frozen);
        // ...and never blocks the funded-sdk hard-off below 3.0
        let res = resolve(Some(BalanceMode::FundedSdk), Some(1.216305), 0.0, true, true, true);
        assert_eq!(res.mode, BalanceMode::Bootstrap, "hard-off beats freeze");
        // unknown free balance freezes; first-ever is dip-queue
        let res = resolve(Some(BalanceMode::FundedCli), None, 0.0, false, false, false);
        assert_eq!(res.mode, BalanceMode::FundedCli);
        assert!(res.frozen);
        assert_eq!(resolve(None, None, 0.0, false, true, true).mode, BalanceMode::DipQueue);
        // locked_escrow parsing
        let (t, u) = locked_escrow(&[json!({"id":"0xa","escrowFlop":0.8}), json!({"id":"0xb"})]);
        assert_eq!(t, 0.8);
        assert!(u);
        assert_eq!(locked_escrow(&[]), (0.0, false));
        // #123: closed entries do not park escrow (dashboard/mode
        // overstatement); open/unknown/missing state still counts.
        let (t, u) = locked_escrow(&[
            json!({"id":"0xa","escrowFlop":1.6,"channel_state":"closed"}),
            json!({"id":"0xb","escrowFlop":0.5,"channel_state":"open"}),
            json!({"id":"0xc","escrowFlop":0.25}),
            json!({"id":"0xd","channel_state":"Closed"}),
        ]);
        assert_eq!(t, 0.75);
        assert!(!u, "closed unknown-amount must not freeze downgrades");
        assert!(!is_parked(&json!({"channel_state":"closed"})));
        assert!(is_parked(&json!({"channel_state":"settling"})));
        assert!(is_parked(&json!({})));
    }
}
