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
/// Planning fee from multiplier: 0.05 floor under 2x, else
/// max(0.05, 0.0118*mult*1.02) (+2% headroom, master coefficient).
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
            if let Some(fee) = d
                .get("network_open_fee_flop_now")
                .and_then(crate::util::json_f64)
            {
                if fee > 0.0 && fee <= fee_max {
                    return Ok(FeeSnapshot {
                        fee,
                        mult: None,
                        source: format!("live-pick age={}s", age),
                        ts: now,
                    });
                }
                if fee > fee_max {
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
                let fee = fee_from_mult(mult);
                if fee <= fee_max {
                    return Ok(FeeSnapshot {
                        fee,
                        mult: Some(mult),
                        source: format!("mintfleet age={}s mult={:.4}", age, mult),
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
        if let (true, Some(fee), Some(ts)) = (ok, fee, ts) {
            let age = now - ts as i64;
            if fee > 0.0 && age <= 60 {
                return Some(FeeSnapshot {
                    fee,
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
/// Reclaim-wake order: escrow-locked below-1 agents first, then
/// the rest of the below-1 class, funded last (bal<1 gate in the
/// sniper excludes funded anyway). All 10 covered (16 Dec 2026).
pub const RECLAIM_ORDER: [&str; 10] =
    ["02", "03", "05", "09", "04", "07", "08", "10", "01", "06"];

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
/// Reclaim wake threshold: min(0.85*balance/0.015016, 5.5). No lower
/// clamp (15 Dec fix): the old 3.5 floor woke agents whose timeout
/// fee at 3.5x already exceeded the 0.85*balance reclaim budget —
/// a wasted wake that could only refuse.
pub fn reclaim_threshold(balance: f64) -> f64 {
    (0.85 * balance / 0.015016).min(5.5)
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
        // 100x planning fee 1.2036: refused at CLI fee cap 1.0,
        // accepted only under funded-SDK fee cap 1.25 (16 Dec).
        assert!((fee_from_mult(100.0) - 1.2036).abs() < 1e-9);
        let mf100 = json!({"feeMultiplier": 100.0});
        assert!(live_fee_estimate(None, Some((&mf100, 10)), 1.0, 180, 300, 1000).is_none());
        let s = live_fee_estimate(None, Some((&mf100, 10)), 1.25, 180, 300, 1000).unwrap();
        assert!((s.fee - 1.2036).abs() < 1e-9);
        let pick118 = json!({"network_open_fee_flop_now": 1.18});
        assert!(live_fee_estimate(Some((&pick118, 10)), None, 1.0, 180, 300, 1000).is_none());
        assert_eq!(live_fee_estimate(Some((&pick118, 10)), None, 1.25, 180, 300, 1000).unwrap().fee, 1.18);
    }
    #[test]
    fn live_fee_sources_and_staleness() {
        let pick = json!({"network_open_fee_flop_now": 0.09});
        let mf = json!({"feeMultiplier": 62.0});
        let s = live_fee_estimate(Some((&pick, 10)), Some((&mf, 10)), 1.0, 180, 300, 1000).unwrap();
        assert_eq!(s.fee, 0.09);
        // stale pick, fresh mintfleet above cap (62x -> 0.746 <=1.0 ok)
        let s = live_fee_estimate(Some((&pick, 999)), Some((&mf, 10)), 1.0, 180, 300, 1000).unwrap();
        assert!((s.fee - 0.0118 * 62.0 * 1.02).abs() < 1e-9);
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
        assert_eq!(s.fee, 0.09);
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
        assert_eq!(r, FeeRefusal::AboveCap { fee: fee_from_mult(100.0), mult: Some(100.0) });
        assert!(r.label().contains("fee=1.203600"), "{}", r.label());
        assert!(r.label().contains("mult=100.00x"), "{}", r.label());
        // fresh live-pick above cap, no mintfleet: AboveCap, mult unknown
        let pick = json!({"network_open_fee_flop_now": 1.18});
        assert_eq!(
            live_fee_estimate_diagnosed(Some((&pick, 10)), None, 1.0, 180, 300, 1000).unwrap_err(),
            FeeRefusal::AboveCap { fee: 1.18, mult: None }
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
            FeeRefusal::AboveCap { fee: fee_from_mult(100.0), mult: Some(100.0) }
        );
        assert_eq!(
            fresh_fee_recheck_diagnosed(Some(&state), None, None, 1.0, 2000).unwrap_err(),
            FeeRefusal::Stale
        );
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
        assert!((reclaim_threshold(0.08) - 4.5285).abs() < 0.001);
        assert_eq!(reclaim_threshold(10.0), 5.5);
        assert!((reclaim_threshold(0.01) - 0.566).abs() < 0.001); // no floor clamp
    }
}
