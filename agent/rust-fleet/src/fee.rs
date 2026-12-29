//! Live fee estimation + fee-sniper evaluation, ported from
//! live_fee_estimate / fresh_fee_recheck / fresh_fee_multiplier /
//! fee-sniper.sh. No hardcoded 0.15: stale/invalid fee data fails closed.
use serde_json::Value;

pub fn normalize_mult(m: f64) -> Option<f64> {
    let m = if m > 1e12 { m / 1e18 } else { m };
    if m > 0.0 && m <= 1000.0 {
        Some(m)
    } else {
        None
    }
}
/// #141 open tip (user-approved 29 Dec 2026): exactly 0.1 FLOP
/// on computeChannel openChannel/openChannelWithOffer only
/// (bridge Proxy injects {tip, era:32} signing options; SDK
/// 0.19.0 has no tip parameter). Folded into EVERY session
/// fee snapshot below, so fee_max gates, ratio, post-free /
/// probe bounds, fee-loss + probe ledgers, FEE_ESTIMATE env
/// and wrapper/bridge guards all see fee+tip end-to-end.
/// No cap/gate/ledger bound raised: 100x live-pick 1.18+0.1
/// = 1.28 inside the funded 1.38 gate; formula path
/// 1.2036+0.1 = 1.3036; friends fee_max 1.0 still refuses
/// at 100x. Sniper raw fee state (ops::sniper_evaluate /
/// flop-fee-state.json) stays RAW (dip thresholds unchanged)
/// and the tip is added exactly once, when a snapshot is
/// taken from it in fresh_fee_recheck. Reclaim/timeout/
/// forceSettle/finalize/faucet are NOT tipped and their fee
/// paths (reclaim_native, reclaim_fee_reserve) do not use
/// these snapshots.
pub const OPEN_TIP_FLOP: f64 = 0.1;

/// Planning fee from multiplier: 0.05 floor under 2x, else
/// max(0.05, 0.0118*mult*1.02) (+2% headroom, master coefficient).
/// RAW network fee only; callers add OPEN_TIP_FLOP via the
/// snapshot constructors below.
pub fn fee_from_mult(mult: f64) -> f64 {
    if mult < 2.0 {
        0.05
    } else {
        (0.0118 * mult * 1.02).max(0.05)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FeeSnapshot {
    pub fee: f64,
    pub mult: Option<f64>,
    pub source: String,
    pub ts: i64,
}

/// Why a fee estimate refused: AboveCap = a FRESH source quoted a
/// fee above the cap (exact fee/mult known — waiting for a dip is
/// rational); Stale = no fresh source at all (source down/stale —
/// waiting for data, not a dip). Logs must not conflate them.
#[derive(Debug, Clone, PartialEq)]
pub enum FeeRefusal {
    AboveCap { fee: f64, mult: Option<f64> },
    Stale,
}
impl FeeRefusal {
    pub fn label(&self) -> String {
        match self {
            FeeRefusal::AboveCap { fee, mult } => format!(
                "fee above cap: fee={:.6} mult={}",
                fee,
                mult.map(|m| format!("{:.2}x", m)).unwrap_or_else(|| "unknown".into())
            ),
            FeeRefusal::Stale => "fee stale/unavailable (no fresh source)".to_string(),
        }
    }
}

/// live_fee_estimate: fresh live-pick quote first (<=pick_max_age, fee in
/// (0, fee_max]), else MintFleet multiplier (<=mf_max_age). Empty = refuse.
pub fn live_fee_estimate(
    live_pick: Option<(&Value, i64)>, // (json, age_secs)
    mintfleet: Option<(&Value, i64)>,
    fee_max: f64,
    pick_max_age: i64,
    mf_max_age: i64,
    now: i64,
) -> Option<FeeSnapshot> {
    live_fee_estimate_diagnosed(live_pick, mintfleet, fee_max, pick_max_age, mf_max_age, now).ok()
}

/// Same acceptance as live_fee_estimate, but a refusal says why:
/// AboveCap{fee,mult} when a fresh source quoted above the cap,
/// Stale when no fresh source exists. Acceptance unchanged.
pub fn live_fee_estimate_diagnosed(
    live_pick: Option<(&Value, i64)>,
    mintfleet: Option<(&Value, i64)>,
    fee_max: f64,
    pick_max_age: i64,
    mf_max_age: i64,
    now: i64,
) -> Result<FeeSnapshot, FeeRefusal> {
    let mut above_cap: Option<FeeRefusal> = None;
    if let Some((d, age)) = live_pick {
        if age <= pick_max_age {
            if let Some(raw_fee) = d
                .get("network_open_fee_flop_now")
                .and_then(crate::util::json_f64)
            {
                // #141 total = raw open fee + 0.1 tip vs unchanged cap.
                let fee = raw_fee + OPEN_TIP_FLOP;
                if raw_fee > 0.0 && fee <= fee_max {
                    return Ok(FeeSnapshot {
                        fee,
                        mult: None,
                        source: format!("live-pick age={}s fee+tip141", age),
                        ts: now,
                    });
                }
                if raw_fee > 0.0 && fee > fee_max {
                    above_cap = Some(FeeRefusal::AboveCap { fee, mult: None });
                }
            }
        }
    }
    if let Some((d, age)) = mintfleet {
        if age <= mf_max_age {
            if let Some(mult) = d
                .get("feeMultiplier")
                .and_then(crate::util::json_f64)
                .and_then(normalize_mult)
            {
                // #141 total = formula fee + 0.1 tip vs unchanged cap.
                let fee = fee_from_mult(mult) + OPEN_TIP_FLOP;
                if fee <= fee_max {
                    return Ok(FeeSnapshot {
                        fee,
                        mult: Some(mult),
                        source: format!("mintfleet age={}s mult={:.4} fee+tip141", age, mult),
                        ts: now,
                    });
                }
                // Fresh but above cap (mult known: exact label wins
                // over a live-pick quote without a multiplier).
                return Err(FeeRefusal::AboveCap { fee, mult: Some(mult) });
            }
        }
    }
    Err(above_cap.unwrap_or(FeeRefusal::Stale))
}

/// fresh_fee_recheck: fee-sniper state file (ok, age<=60) else tight
/// live_fee_estimate(60,60).
pub fn fresh_fee_recheck(
    fee_state: Option<&Value>,
    live_pick: Option<(&Value, i64)>,
    mintfleet: Option<(&Value, i64)>,
    fee_max: f64,
    now: i64,
) -> Option<FeeSnapshot> {
    if let Some(d) = fee_state {
        let ok = d.get("ok").and_then(|v| v.as_bool()) == Some(true);
        let fee = d.get("fee").and_then(crate::util::json_f64);
        let ts = d.get("ts").and_then(crate::util::json_f64);
        if let (true, Some(raw_fee), Some(ts)) = (ok, fee, ts) {
            let age = now - ts as i64;
            if raw_fee > 0.0 && age <= 60 {
                // #141 sniper state fee is raw; add tip exactly once.
                return Some(FeeSnapshot {
                    fee: raw_fee + OPEN_TIP_FLOP,
                    mult: d.get("mult").and_then(crate::util::json_f64).and_then(normalize_mult),
                    source: format!("fee-sniper-state age={}s", age),
                    ts: now,
                });
            }
        }
    }
    live_fee_estimate(live_pick, mintfleet, fee_max, 60, 60, now).map(|mut s| {
        s.source = "tight-live-fee<=60s".to_string();
        s
    })
}

/// Diagnosed recheck: same acceptance as fresh_fee_recheck; on
/// refusal, AboveCap vs Stale from the tight sources. A fresh
/// sniper-state fee above fee_max still returns Ok (unchanged:
/// downstream fee_too_high/ratio gates refuse with the exact fee).
pub fn fresh_fee_recheck_diagnosed(
    fee_state: Option<&Value>,
    live_pick: Option<(&Value, i64)>,
    mintfleet: Option<(&Value, i64)>,
    fee_max: f64,
    now: i64,
) -> Result<FeeSnapshot, FeeRefusal> {
    if let Some(s) = fresh_fee_recheck(fee_state, live_pick, mintfleet, fee_max, now) {
        return Ok(s);
    }
    // Sniper state itself fresh+ok but fee above cap is handled
    // above (Ok); here it was stale/not-ok, so diagnose tight.
    match live_fee_estimate_diagnosed(live_pick, mintfleet, fee_max, 60, 60, now) {
        Ok(s) => Ok(s),
        Err(r) => Err(r),
    }
}

/// fresh_fee_multiplier: sniper state (age<=90) else MintFleet (age<=300).
pub fn fresh_fee_multiplier(
    fee_state: Option<&Value>,
    mintfleet: Option<(&Value, i64)>,
    now: i64,
) -> Option<f64> {
    if let Some(d) = fee_state {
        if let (Some(mult), Some(ts)) = (
            d.get("mult").and_then(crate::util::json_f64).and_then(normalize_mult),
            d.get("ts").and_then(crate::util::json_f64),
        ) {
            if now - ts as i64 <= 90 {
                return Some(mult);
            }
        }
    }
    if let Some((d, age)) = mintfleet {
        if age <= 300 {
            return d
                .get("feeMultiplier")
                .and_then(crate::util::json_f64)
                .and_then(normalize_mult);
        }
    }
    None
}

// ---- fee-sniper pure evaluation ----
pub const DIP_FEE: f64 = 0.24;
pub const EPISODE_END_FEE: f64 = 0.29;
pub const SNIPER_MAX_MULT: f64 = 45.0;
pub const SNIPER_STALE_SECS: i64 = 90;
pub const SNIPER_AGREE_TOL: f64 = 0.20;
pub const TRIGGER_SPACING: i64 = 240;
pub const TRIGGER_TTL: i64 = 600;
pub const TRIGGER_COOLDOWN: i64 = 1800;
// LOW_ORDER removed 17 Dec 2026 (wallet lifecycle modes): the
// sniper wakes EVERY dip-queue agent (balance_mode.json), not a
// fixed 04/08/07/10 list that excluded escrow-locked friends.
/// Reclaim-wake order is computed from the discovered fleet
/// in ops::reclaim_wake_order (below-1 escrow-locked first,
/// lowest balance first) — no hardcoded agent numbers
/// (repo-owner report: operator lists must not upstream).

#[derive(Debug, Clone, PartialEq)]
pub struct SniperEval {
    pub fee: Option<f64>,
    pub mult: Option<f64>,
    pub ok: bool,
    pub reason: String,
}
/// Fail-closed: both sources fresh (<=90s) and agreeing within 20%;
/// feePaused or mult>45 => not ok. Effective fee = max of sources.
pub fn sniper_evaluate(
    mintfleet: Option<&Value>,
    live_fee: Option<f64>,
    live_age: i64,
) -> SniperEval {
    let mut mult = None;
    let mut mf_fee = None;
    let mut fee_paused = None;
    if let Some(mf) = mintfleet {
        if let Some(m) = mf
            .get("feeMultiplier")
            .and_then(crate::util::json_f64)
            .and_then(normalize_mult)
        {
            mult = Some(m);
            mf_fee = Some(0.0118 * m);
            fee_paused = mf.get("feePaused").and_then(|v| v.as_bool());
        }
    }
    let mut reasons = Vec::new();
    if mf_fee.is_none() {
        reasons.push("mintfleet-unavailable");
    }
    if fee_paused == Some(true) {
        reasons.push("feePaused");
    }
    if mult.map(|m| m > SNIPER_MAX_MULT).unwrap_or(false) {
        reasons.push("mult>45");
    }
    match live_fee {
        None => reasons.push("live-pick-stale"),
        Some(_) if live_age > SNIPER_STALE_SECS => reasons.push("live-pick-stale"),
        Some(lf) => {
            if let Some(mff) = mf_fee {
                if (mff - lf).abs() / mff.max(lf) > SNIPER_AGREE_TOL {
                    reasons.push("sources-disagree>20%");
                }
            }
        }
    }
    let fee = match (mf_fee, live_fee) {
        (Some(a), Some(b)) if live_age <= SNIPER_STALE_SECS => Some(a.max(b)),
        (Some(a), _) => Some(a),
        _ => None,
    };
    SniperEval {
        fee,
        mult,
        ok: reasons.is_empty(),
        reason: if reasons.is_empty() {
            "ok".to_string()
        } else {
            reasons.join(",")
        },
    }
}
pub fn sustained_2of3(hist: &[Option<f64>], pred: impl Fn(f64) -> bool) -> bool {
    hist.iter()
        .rev()
        .take(3)
        .filter(|v| v.map(&pred).unwrap_or(false))
        .count()
        >= 2
}
/// Reclaim wake threshold: min(0.99*balance/0.015016, 5.5),
/// matching the relief budget fee <= 0.99*free when parked
/// escrow >> fee (17 Dec repo-owner fixes). No lower clamp
/// (15 Dec fix): a floor would wake agents whose timeout fee
/// already exceeds the reclaim budget — a wasted wake.
pub fn reclaim_threshold(balance: f64) -> f64 {
    (0.99 * balance / 0.015016).min(5.5)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn fee_from_mult_coefficient() {
        assert_eq!(fee_from_mult(1.0), 0.05);
        assert!((fee_from_mult(10.0) - 0.12036).abs() < 1e-9);
        assert_eq!(normalize_mult(62e18), Some(62.0));
        assert_eq!(normalize_mult(0.0), None);
        assert_eq!(normalize_mult(2000.0), None);
        // #141 100x total = raw + 0.1 tip: formula 1.3036,
        // live-pick 1.28. Both refused at friends cap 1.0 (and
        // old 1.25), both inside funded gate 1.38 (not raised).
        assert!((fee_from_mult(100.0) - 1.2036).abs() < 1e-9);
        let mf100 = json!({"feeMultiplier": 100.0});
        assert!(live_fee_estimate(None, Some((&mf100, 10)), 1.0, 180, 300, 1000).is_none());
        assert!(live_fee_estimate(None, Some((&mf100, 10)), 1.25, 180, 300, 1000).is_none());
        let s = live_fee_estimate(None, Some((&mf100, 10)), 1.38, 180, 300, 1000).unwrap();
        assert!((s.fee - 1.3036).abs() < 1e-9, "{}", s.fee);
        let pick118 = json!({"network_open_fee_flop_now": 1.18});
        assert!(live_fee_estimate(Some((&pick118, 10)), None, 1.0, 180, 300, 1000).is_none());
        assert!(live_fee_estimate(Some((&pick118, 10)), None, 1.25, 180, 300, 1000).is_none());
        assert!((live_fee_estimate(Some((&pick118, 10)), None, 1.38, 180, 300, 1000).unwrap().fee - 1.28).abs() < 1e-9);
    }
    #[test]
    fn live_fee_sources_and_staleness() {
        let pick = json!({"network_open_fee_flop_now": 0.09});
        let mf = json!({"feeMultiplier": 62.0});
        let s = live_fee_estimate(Some((&pick, 10)), Some((&mf, 10)), 1.0, 180, 300, 1000).unwrap();
        assert!((s.fee - 0.19).abs() < 1e-9); // #141 0.09 raw + 0.1 tip
        // stale pick, fresh mintfleet (62x raw 0.746 + tip = 0.846 <=1.0 ok)
        let s = live_fee_estimate(Some((&pick, 999)), Some((&mf, 10)), 1.0, 180, 300, 1000).unwrap();
        assert!((s.fee - (0.0118 * 62.0 * 1.02 + OPEN_TIP_FLOP)).abs() < 1e-9);
        // both stale -> refuse (fail closed, no hardcoded fee)
        assert!(live_fee_estimate(Some((&pick, 999)), Some((&mf, 999)), 1.0, 180, 300, 1000).is_none());
        // fresh mintfleet fee above cap -> refuse
        let mf2 = json!({"feeMultiplier": 100.0});
        assert!(live_fee_estimate(None, Some((&mf2, 10)), 1.0, 180, 300, 1000).is_none());
    }
    #[test]
    fn recheck_and_multiplier_ages() {
        let state = json!({"fee":0.09,"mult":7.5,"ts":1000,"ok":true});
        let s = fresh_fee_recheck(Some(&state), None, None, 1.0, 1050).unwrap();
        assert!((s.fee - 0.19).abs() < 1e-9); // #141 raw state 0.09 + tip once
        assert!(fresh_fee_recheck(Some(&state), None, None, 1.0, 1061).is_none());
        let bad = json!({"fee":0.09,"mult":7.5,"ts":1000,"ok":false});
        assert!(fresh_fee_recheck(Some(&bad), None, None, 1.0, 1010).is_none());
        assert_eq!(fresh_fee_multiplier(Some(&state), None, 1090), Some(7.5));
        assert_eq!(fresh_fee_multiplier(Some(&state), None, 1091), None);
    }
    #[test]
    fn fee_refusal_above_cap_vs_stale() {
        // fresh MintFleet 100x, cap 1.0: AboveCap with exact fee+mult
        let mf = json!({"feeMultiplier": 100.0});
        let r = live_fee_estimate_diagnosed(None, Some((&mf, 10)), 1.0, 180, 300, 1000).unwrap_err();
        assert_eq!(r, FeeRefusal::AboveCap { fee: fee_from_mult(100.0) + OPEN_TIP_FLOP, mult: Some(100.0) });
        assert!(r.label().contains("fee=1.303600"), "{}", r.label());
        assert!(r.label().contains("mult=100.00x"), "{}", r.label());
        // fresh live-pick above cap, no mintfleet: AboveCap, mult unknown
        let pick = json!({"network_open_fee_flop_now": 1.18});
        assert_eq!(
            live_fee_estimate_diagnosed(Some((&pick, 10)), None, 1.0, 180, 300, 1000).unwrap_err(),
            FeeRefusal::AboveCap { fee: 1.18 + OPEN_TIP_FLOP, mult: None }
        );
        // stale sources: Stale, not AboveCap
        assert_eq!(
            live_fee_estimate_diagnosed(Some((&pick, 999)), Some((&mf, 999)), 1.0, 180, 300, 1000).unwrap_err(),
            FeeRefusal::Stale
        );
        assert_eq!(
            live_fee_estimate_diagnosed(None, None, 1.0, 180, 300, 1000).unwrap_err(),
            FeeRefusal::Stale
        );
        // fresh pick above cap but fresh mintfleet within cap: accepted
        let mf10 = json!({"feeMultiplier": 10.0});
        assert!(live_fee_estimate_diagnosed(Some((&pick, 10)), Some((&mf10, 10)), 1.0, 180, 300, 1000).is_ok());
        // recheck diagnosed: stale sniper + fresh above-cap tight source
        let state = json!({"fee":0.09,"mult":7.5,"ts":1000,"ok":true});
        assert_eq!(
            fresh_fee_recheck_diagnosed(Some(&state), None, Some((&mf, 10)), 1.0, 2000).unwrap_err(),
            FeeRefusal::AboveCap { fee: fee_from_mult(100.0) + OPEN_TIP_FLOP, mult: Some(100.0) }
        );
        assert_eq!(
            fresh_fee_recheck_diagnosed(Some(&state), None, None, 1.0, 2000).unwrap_err(),
            FeeRefusal::Stale
        );
    }
    #[test]
    fn open_tip141_counted_once_every_snapshot() {
        assert_eq!(OPEN_TIP_FLOP, 0.1);
        // Sniper raw state -> recheck total, exactly one tip.
        let state = json!({"fee":1.18,"mult":100.0,"ts":1000,"ok":true});
        let s = fresh_fee_recheck(Some(&state), None, None, 1.38, 1010).unwrap();
        assert!((s.fee - 1.28).abs() < 1e-9, "{}", s.fee);
        // Tight live fallback inside recheck: one tip, not two.
        let pick = json!({"network_open_fee_flop_now": 1.18});
        let s = fresh_fee_recheck(None, Some((&pick, 10)), None, 1.38, 1000).unwrap();
        assert!((s.fee - 1.28).abs() < 1e-9, "{}", s.fee);
        // Sniper evaluation itself stays raw (dip thresholds unchanged).
        let mf = json!({"feeMultiplier": 100.0, "feePaused": false});
        let e = sniper_evaluate(Some(&mf), Some(1.18), 10);
        assert!((e.fee.unwrap() - 1.18).abs() < 1e-9);
        // Probe arithmetic with total: 08-style ledger charges
        // 1.28/non-settled; pre-check shape unchanged (3.54 cap).
        assert!(2.56 < 3.54 && 2.56 + 1.28 > 3.54);
    }
    #[test]
    fn sniper_fail_closed() {
        let mf = json!({"feeMultiplier": 7.0, "feePaused": false});
        let e = sniper_evaluate(Some(&mf), Some(0.085), 10);
        assert!(e.ok);
        assert!((e.fee.unwrap() - 0.085).abs() < 1e-9);
        // disagree >20%
        assert!(!sniper_evaluate(Some(&mf), Some(0.2), 10).ok);
        // stale live
        assert!(!sniper_evaluate(Some(&mf), Some(0.085), 91).ok);
        // mult >45
        let mf2 = json!({"feeMultiplier": 46.0});
        assert!(!sniper_evaluate(Some(&mf2), Some(0.54), 10).ok);
        // feePaused
        let mf3 = json!({"feeMultiplier": 7.0, "feePaused": true});
        assert!(!sniper_evaluate(Some(&mf3), Some(0.085), 10).ok);
        assert!(sustained_2of3(&[Some(0.2), None, Some(0.24)], |f| f <= DIP_FEE));
        assert!(!sustained_2of3(&[Some(0.2), None, Some(0.3)], |f| f <= DIP_FEE));
        assert!((reclaim_threshold(0.08) - 5.274).abs() < 0.001);
        assert_eq!(reclaim_threshold(10.0), 5.5);
        assert!((reclaim_threshold(0.01) - 0.659).abs() < 0.001); // no floor clamp
    }
}
