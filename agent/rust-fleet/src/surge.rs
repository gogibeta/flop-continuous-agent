//! Fee-dip surge tiers (#119, 20 Dec 2026, pattern backtest:
//! 371 records, full-context 132; cap<100k settle 9% vs
//! 150-200k 22% vs 200-300k 40%; rel 0.55-0.65 best 39% — do
//! NOT raise rel gate; settled latency avg 73s vs unsettled
//! 108s; escrow 0.9-1.1 dead zone; open-fail 50% dominant leak).
//!
//! Tier machine, polled by fee-sniper every 30s, persisted to
//! <root>/flop-surge-state.json: enter a tier after 2 polls at
//! or below its threshold, exit after 4 polls above
//! threshold*1.15, minimum dwell 10m in a tier before exit.
//! Tiers only RAISE rung floor / lower escrow target within
//! existing floors, fee-loss, breaker, parallel (funded<=6,
//! friends<=3, fleet 16) and candidate gates — they never
//! loosen a guard. Unknown/stale mult = tier 0 (fail closed
//! to normal shape, earning continues under #118 caps).
use serde_json::{json, Value};

pub const TIER_THRESHOLDS: [f64; 3] = [50.0, 32.0, 21.0]; // T1/T2/T3
pub const ENTER_POLLS: u32 = 2;
pub const EXIT_POLLS: u32 = 4;
pub const EXIT_HYSTERESIS: f64 = 1.15;
pub const MIN_DWELL_SECS: i64 = 600;

#[derive(Debug, Clone, PartialEq)]
pub struct SurgeState {
    pub tier: u8,          // 0 none, 1..=3
    pub enter_streak: u32, // polls at/below next-deeper threshold
    pub exit_streak: u32,  // polls above current threshold*1.15
    pub since_ts: i64,     // tier entry time (dwell)
    pub last_mult: Option<f64>,
    pub last_poll_ts: i64,
}
impl Default for SurgeState {
    fn default() -> Self {
        SurgeState { tier: 0, enter_streak: 0, exit_streak: 0, since_ts: 0, last_mult: None, last_poll_ts: 0 }
    }
}
impl SurgeState {
    pub fn from_json(v: &Value) -> SurgeState {
        SurgeState {
            tier: v.get("tier").and_then(|x| x.as_u64()).unwrap_or(0).min(3) as u8,
            enter_streak: v.get("enter_streak").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
            exit_streak: v.get("exit_streak").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
            since_ts: v.get("since_ts").and_then(|x| x.as_i64()).unwrap_or(0),
            last_mult: v.get("last_mult").and_then(crate::util::json_f64),
            last_poll_ts: v.get("last_poll_ts").and_then(|x| x.as_i64()).unwrap_or(0),
        }
    }
    pub fn to_json(&self) -> Value {
        json!({"tier": self.tier, "enter_streak": self.enter_streak,
               "exit_streak": self.exit_streak, "since_ts": self.since_ts,
               "last_mult": self.last_mult, "last_poll_ts": self.last_poll_ts,
               "thresholds": TIER_THRESHOLDS})
    }
    /// One 30s poll. Returns true when the tier changed.
    pub fn poll(&mut self, mult: Option<f64>, now: i64) -> bool {
        let Some(m) = mult.filter(|m| m.is_finite() && *m > 0.0) else {
            // Unknown mult (#123): do NOT refresh last_poll_ts —
            // refreshing held the tier forever on missing data,
            // contradicting the header (unknown/stale = tier 0).
            // fresh_tier() now ages out to 0 within 300s; streaks
            // reset so re-entry needs fresh confirming polls.
            self.enter_streak = 0;
            self.exit_streak = 0;
            self.last_mult = None;
            return false;
        };
        self.last_poll_ts = now;
        self.last_mult = Some(m);
        // Deepest tier this mult qualifies for (0 = none).
        let qualifies = TIER_THRESHOLDS.iter().filter(|t| m <= **t).count() as u8;
        if qualifies > self.tier {
            self.enter_streak += 1;
            self.exit_streak = 0;
            if self.enter_streak >= ENTER_POLLS {
                self.tier = qualifies;
                self.since_ts = now;
                self.enter_streak = 0;
                return true;
            }
            return false;
        }
        self.enter_streak = 0;
        if self.tier > 0 && m > TIER_THRESHOLDS[(self.tier - 1) as usize] * EXIT_HYSTERESIS {
            self.exit_streak += 1;
            if self.exit_streak >= EXIT_POLLS && now - self.since_ts >= MIN_DWELL_SECS {
                self.tier = qualifies;
                self.since_ts = now;
                self.exit_streak = 0;
                return true;
            }
        } else {
            self.exit_streak = 0;
        }
        false
    }
    /// Tier usable by spend: stale state (>300s) or unknown
    /// multiplier = tier 0 (fail closed to normal shape).
    pub fn fresh_tier(&self, now: i64) -> u8 {
        if self.last_mult.is_some() && now - self.last_poll_ts <= 300 {
            self.tier
        } else {
            0
        }
    }
}

/// Per-tier shape. Escrow targets avoid the 0.9-1.1 dead zone
/// and stay >= tariff floor (caller maxes with live floors).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurgeParams {
    pub rung_floor: usize,
    pub escrow_target: Option<f64>,
    pub cap_min: f64,   // candidate cap_gflops hard floor in surge
    pub rel_min: f64,   // never above 0.55 (rel>0.65 was worse)
}
pub fn params(tier: u8, funded: bool) -> SurgeParams {
    match (tier, funded) {
        (1, true) => SurgeParams { rung_floor: 2, escrow_target: Some(0.85), cap_min: 150_000.0, rel_min: 0.55 },
        (1, false) => SurgeParams { rung_floor: 2, escrow_target: Some(0.85), cap_min: 100_000.0, rel_min: 0.55 },
        (2, true) => SurgeParams { rung_floor: 3, escrow_target: Some(0.65), cap_min: 150_000.0, rel_min: 0.55 },
        (2, false) => SurgeParams { rung_floor: 2, escrow_target: Some(0.65), cap_min: 150_000.0, rel_min: 0.55 },
        (3, true) => SurgeParams { rung_floor: 3, escrow_target: Some(0.55), cap_min: 150_000.0, rel_min: 0.55 },
        (3, false) => SurgeParams { rung_floor: 2, escrow_target: Some(0.55), cap_min: 150_000.0, rel_min: 0.55 },
        _ => SurgeParams { rung_floor: 0, escrow_target: None, cap_min: 100_000.0, rel_min: 0.55 },
    }
}
/// Rung4 in T3 only for proven-shape candidates.
pub fn rung4_allowed(tier: u8, rel: f64, cap: f64, eff_rate: f64) -> bool {
    tier >= 3 && rel >= 0.60 && cap >= 200_000.0 && eff_rate >= 8_000.0
}
/// Soft provider preference (measurement B: surf signed
/// 0.093 exp/rec, thefmdev bare 0.100, flopmesh dip 0.016,
/// outcrop 0.010, turnriver/brilliant/boarders/flop.love/
/// tensormesh 0/15; pattern settle surf 33% flopmesh 19%
/// outcrop 20%). Ranking multiplier only, never a hard ban:
/// thin supply still earns from deprioritised providers.
pub fn provider_preference(domain: &str) -> f64 {
    let d = domain.to_lowercase();
    if d.contains("surf") || d.contains("thefmdev") {
        1.15
    } else if d.contains("flopmesh") || d.contains("outcrop") {
        1.0
    } else if ["turnriver", "brilliant", "boarders", "flop.love", "tensormesh", "flopturnriver"]
        .iter().any(|z| d.contains(z)) {
        0.75
    } else {
        0.95
    }
}
/// Shrunk Beta(2,8) settle score for auto-learned ranking;
/// boost applied only with n>=5, clamped +-30%.
pub fn beta_score(settled: u32, n: u32) -> f64 {
    (settled as f64 + 2.0) / (n as f64 + 10.0)
}
pub fn learned_boost(settled: u32, n: u32) -> f64 {
    if n < 5 { return 1.0; }
    (beta_score(settled, n) / 0.2).clamp(0.7, 1.3) // prior mean 2/10=0.2
}
/// Early latency abort (bridge): first turn >105s or avg of
/// first 2 >100s settled ~0/5 in backtest; settle the acked
/// prefix instead of burning the channel on a slow miner.
pub fn latency_abort(latencies_ms: &[f64]) -> bool {
    match latencies_ms.len() {
        0 => false,
        1 => latencies_ms[0] > 105_000.0,
        _ => (latencies_ms[0] + latencies_ms[1]) / 2.0 > 100_000.0,
    }
}
/// Open-fail dominance guard: >70% open-fails in rolling 20
/// means drop retry spacing / re-rank (caller logs + cools).
pub fn open_fail_dominant(open_fails: u32, total: u32) -> bool {
    total >= 20 && open_fails as f64 / total as f64 > 0.70
}
/// Candidate pre-warm pool target: >=3x parallel slots.
pub fn prewarm_target(parallel: usize) -> usize { parallel.max(1) * 3 }
pub fn prewarm_refresh_secs(tier: u8) -> i64 {
    match tier { 0 => 60, 1 => 30, 2 => 20, _ => 15 }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tier_machine_enter_exit_dwell() {
        let mut s = SurgeState::default();
        // 100x: never enters
        for i in 0..5 { assert!(!s.poll(Some(100.0), i * 30)); }
        assert_eq!(s.tier, 0);
        // dip to 48x: enter T1 on 2nd poll only
        assert!(!s.poll(Some(48.0), 1000));
        assert_eq!(s.tier, 0);
        assert!(s.poll(Some(47.0), 1030));
        assert_eq!(s.tier, 1);
        // deeper dip 20x: T3 after 2 polls
        assert!(!s.poll(Some(20.0), 1060));
        assert!(s.poll(Some(19.0), 1090));
        assert_eq!(s.tier, 3);
        // rise to 30x (above 21*1.15=24.15): exit needs 4 polls + dwell
        for i in 0..4 { s.poll(Some(30.0), 1120 + i * 30); }
        assert_eq!(s.tier, 3, "dwell 10m blocks exit");
        for i in 0..4 { s.poll(Some(30.0), 1090 + 600 + i * 30); }
        assert_eq!(s.tier, 2, "exits to qualifying tier after dwell+4 polls");
        // hysteresis: 35x is above 32 but below 32*1.15=36.8, holds T2
        for i in 0..6 { s.poll(Some(35.0), 3000 + i * 30); }
        assert_eq!(s.tier, 2);
        // unknown mult (#123): tier reads 0 immediately and the
        // poll timestamp is NOT refreshed (no forever-hold)
        let ts_before = s.last_poll_ts;
        s.poll(None, 4000);
        assert_eq!(s.last_poll_ts, ts_before);
        assert_eq!(s.fresh_tier(4000), 0);
        assert_eq!(s.fresh_tier(4000 + 301), 0);
        // fresh known polls re-confirm before tier is usable again
        s.poll(Some(30.0), 4100);
        assert_eq!(s.fresh_tier(4100), 2);
        // full exit above 57.5 after dwell
        for i in 0..4 { s.poll(Some(80.0), 5000 + i * 30); }
        assert_eq!(s.tier, 0);
    }
    #[test]
    fn params_and_scores() {
        assert_eq!(params(1, true).escrow_target, Some(0.85));
        assert_eq!(params(2, true).rung_floor, 3);
        assert_eq!(params(3, false).escrow_target, Some(0.55));
        assert_eq!(params(0, true).escrow_target, None);
        for t in 1..=3 { for f in [true, false] {
            let e = params(t, f).escrow_target.unwrap();
            assert!(!(0.9..=1.1).contains(&e), "dead zone tier{t}");
            assert!(params(t, f).rel_min <= 0.55);
        }}
        assert!(rung4_allowed(3, 0.60, 200_000.0, 8_000.0));
        assert!(!rung4_allowed(3, 0.59, 300_000.0, 9_000.0));
        assert!(!rung4_allowed(2, 0.9, 300_000.0, 9_000.0));
        assert!(provider_preference("a.surf.example") > provider_preference("x.flopmesh.com"));
        assert!(provider_preference("x.flopmesh.com") > provider_preference("flopturnriver.example"));
        assert!(provider_preference("flopturnriver.example") > 0.0, "soft, never ban");
        assert_eq!(learned_boost(5, 4), 1.0, "n<5 no boost");
        assert!(learned_boost(10, 10) <= 1.3 && learned_boost(0, 20) >= 0.7);
        assert!(latency_abort(&[106_000.0]));
        assert!(!latency_abort(&[90_000.0]));
        assert!(latency_abort(&[90_000.0, 115_000.0]));
        assert!(!latency_abort(&[70_000.0, 80_000.0]));
        assert!(open_fail_dominant(15, 20));
        assert!(!open_fail_dominant(14, 20));
        assert_eq!(prewarm_target(6), 18);
        assert_eq!(prewarm_refresh_secs(3), 15);
    }
    #[test]
    fn backtest_tier_triggers() {
        // Simulated dip path: 100 -> 45 (T1) -> 30 (T2) -> 18 (T3)
        // -> 55 (hold T1 hysteresis) -> 90 (exit). Polls 30s.
        let path = [100.0, 90.0, 45.0, 44.0, 40.0, 30.0, 29.0, 25.0, 18.0, 17.0, 16.0];
        let mut s = SurgeState::default();
        let mut tiers = Vec::new();
        for (i, m) in path.iter().enumerate() {
            s.poll(Some(*m), i as i64 * 30);
            tiers.push(s.tier);
        }
        assert_eq!(tiers, vec![0, 0, 0, 1, 1, 1, 2, 2, 2, 3, 3]);
    }
}
