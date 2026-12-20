//! Auto-escalation ladder (18 Dec 2026, MISTAKES #95).
//!
//! Replaces the manual canary8 flag gate: every agent runs the
//! rung it has *proven* it can settle, and the rung moves itself
//! on proven outcomes only. Live evidence behind the design:
//! agent-01 settled 4 canary8 sessions on 18 Dec but only
//! verified 2-4 of 8 turns (Gn 0.16-0.55M each) because a ~1200s
//! channel plus the bridge's 700s close reserve truncates turns
//! before they can ack; median turn latency was 103s and median
//! Gn/turn 117k rising 53k -> 226k as context grew to 16k.
//! 128-turn sessions have 0 settled historically; the best
//! replicable network settles are 14B 30 turns / 39.8M Gn =
//! 0.796 voucher and 32B 102 turns / 32M Gn = 0.64 voucher, and
//! voucher = Gn * 2e-8 exactly. So the ladder grows turns,
//! context, channel duration and Gn target together, in steps
//! small enough that one clean settle proves the next step.
//!
//! Pure module: no IO except (de)serialisation helpers. The
//! engine owns state/escalation.json reads/writes and outcome
//! classification; everything here is unit-testable.

use serde_json::{json, Value};

/// One ladder rung: wanted turns, history band per model class,
/// channel duration to request, and the Gn target the bridge
/// early-closes at (settle the acked prefix once reached).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rung {
    pub turns: usize,
    pub ctx_14b: usize,
    pub ctx_32b: usize,
    pub duration_secs: i64,
    pub target_gn: f64,
    /// Full-context few-turn shape (#99, community-evidenced:
    /// ~40k-token prompt every turn, context reset, 256 output
    /// tokens, 4 turns = 7.50M Gn / +0.150 voucher at escrow
    /// 0.5, vs our old rung0 8 turns 2.10M / +0.042 at ~2.34).
    /// Genuine varied dossier corpus, never repeated text.
    pub full_context: bool,
}

/// Rungs 0..=6. Context is the Gn lever (retained history is
/// re-read every turn); 32B gets a smaller band because its
/// Gn/token is ~2.42x 14B and its turn latency is higher, so the
/// same Gn arrives with less context. Duration jumps to the
/// 3600s channel at rung 1: that single change removes the
/// 1200s-channel truncation that capped canary8 at 2-4 acked
/// turns. Targets track the proven network frontier (30 turns /
/// ~40M Gn) without ever asking for the unproven 128-turn shape.
pub const RUNGS: [Rung; 7] = [
    Rung { turns: 4,  ctx_14b: 40_000, ctx_32b: 12_000, duration_secs: 2400, target_gn: 7_500_000.0, full_context: true },
    Rung { turns: 5,  ctx_14b: 40_000, ctx_32b: 12_000, duration_secs: 2400, target_gn: 9_375_000.0, full_context: true },
    // #103 big full-context rungs (user order 19 Dec: 0.3-0.4
    // voucher/session): proven 4t=4.979M Gn (1.245M/turn @37.8k
    // prompt, cap_rate 5632, ceiling 15.2M on 3600s offer).
    // Fuller ~39.8k prompt => ~1.31M/turn: 8t~10.5M/0.21,
    // 12t~15.7M/0.31, 16t~21M/0.42. Binding constraint is
    // calibration cap: settle needs Gn<=cap_rate*elapsed and
    // bridge ceiling cap_rate*(duration-900), so 12t needs
    // cap_rate>=~5600, 16t >=~7800 on a 3600s offer.
    Rung { turns: 8,  ctx_14b: 40_000, ctx_32b: 12_000, duration_secs: 3600, target_gn: 10_000_000.0, full_context: true },
    Rung { turns: 12, ctx_14b: 40_000, ctx_32b: 12_000, duration_secs: 3600, target_gn: 15_000_000.0, full_context: true },
    Rung { turns: 16, ctx_14b: 40_000, ctx_32b: 12_000, duration_secs: 3600, target_gn: 20_000_000.0, full_context: true },
    Rung { turns: 24, ctx_14b: 36_000, ctx_32b: 24_000, duration_secs: 3600, target_gn: 25_000_000.0, full_context: false },
    Rung { turns: 30, ctx_14b: 36_000, ctx_32b: 24_000, duration_secs: 3600, target_gn: 40_000_000.0, full_context: false },
];
pub const MAX_RUNG: usize = 6;
/// Default turn-latency EMA before any sample (live median 103s;
/// 90s is slightly optimistic so rung 0/1 are not starved, and
/// the EMA converges within a few sessions).
pub const DEFAULT_EMA_LATENCY_SECS: f64 = 90.0;
/// Hard escrow cap for auto/long sessions. The funded 27 ceiling
/// is a ceiling, never a target: tariff payable at the top rung
/// target is 40M * 2.05e-8 = 0.82, so escrow above 2.5 is pure
/// lockup/reclaim exposure. Friends cap is 2.5 by guard anyway.
pub const AUTO_ESCROW_CAP: f64 = 2.5;
/// Bridge close reserve: evidence/DA/TOPLOC/settle time that must
/// remain in the channel after the last turn starts. Must match
/// TURN_BUDGET_MS in run-session-sdk-multi.mjs.
pub const CLOSE_RESERVE_LONG_SECS: i64 = 900;
pub const CLOSE_RESERVE_SHORT_SECS: i64 = 700;
/// Extra margin in the turns_eff projection (open/ack jitter).
pub const TURN_PROJECTION_MARGIN_SECS: i64 = 120;

pub fn rung(n: usize) -> Rung {
    RUNGS[n.min(MAX_RUNG)]
}

/// Long session shape: many turns OR a long channel. Rung 0/1
/// (8/12 turns on 2400/3600s channels) are long by duration —
/// that is the truncation fix — so every long gate (close
/// reserve, escrow floor, offer duration) must use this, not
/// turns>=17 alone (the old split rejected turns 9-16 in the
/// wrapper/bridge and gave rung-1-shaped sessions the short
/// reserve).
pub fn is_long(turns: usize, duration_secs: i64) -> bool {
    turns >= 17 || duration_secs > 1200
}

pub fn close_reserve_secs(turns: usize, duration_secs: i64) -> i64 {
    if is_long(turns, duration_secs) {
        CLOSE_RESERVE_LONG_SECS
    } else {
        CLOSE_RESERVE_SHORT_SECS
    }
}

/// History band for a rung + model. 32B detection mirrors the
/// candidate sort (slug contains 32b).
pub fn context_tokens(rung_n: usize, model_slug: &str) -> usize {
    let r = rung(rung_n);
    if model_slug.to_lowercase().contains("32b") {
        r.ctx_32b
    } else {
        r.ctx_14b
    }
}

/// Effective turns for one concrete offer:
/// min(rung turns, offer maxTurns, settleable cap,
///     floor((duration - close_reserve - margin) / ema_latency)).
/// Returns 0 when the offer grants no multi-turn or the channel
/// cannot fit even one projected turn; caller skips the
/// candidate when the result is < 2 (a counted single-turn
/// downgrade of an auto session wastes the attempt and proves
/// nothing about the rung).
pub fn turns_eff(
    rung_turns: usize,
    offer_max_turns: i64,
    settleable_cap: Option<usize>,
    duration_secs: i64,
    ema_latency_secs: f64,
) -> usize {
    if offer_max_turns < 1 {
        return 0;
    }
    let ema = if ema_latency_secs.is_finite() && ema_latency_secs > 0.0 {
        ema_latency_secs
    } else {
        DEFAULT_EMA_LATENCY_SECS
    };
    let reserve = close_reserve_secs(rung_turns, duration_secs);
    let budget = duration_secs - reserve - TURN_PROJECTION_MARGIN_SECS;
    if budget <= 0 {
        return 0;
    }
    let by_latency = (budget as f64 / ema).floor() as usize;
    let mut eff = rung_turns.min(offer_max_turns as usize).min(by_latency);
    if let Some(cap) = settleable_cap {
        eff = eff.min(cap);
    }
    eff
}

/// Auto escrow: max(1.0, 2*fee, live_min, target tariff +10%),
/// capped at min(2.5, agent cap). The 2*fee term keeps the
/// fee<=50%-of-escrow guard satisfiable at any fee the ceiling
/// gates allow (the old long escrow ignored the ratio, so any
/// fee above 0.5 killed every long session); the 1.0 floor is
/// the wrapper/bridge long minimum (the old 0.8 low value was
/// rejected by both). Target term: Gn * 2.05e-8 (voucher rate
/// +2.5% tariff guard) * 1.1 headroom.
pub fn escrow_for(target_gn: f64, fee: f64, live_min: f64, agent_cap: f64) -> f64 {
    escrow_for_shape(target_gn, fee, live_min, agent_cap, false)
}
/// Tariff-sized escrow for the full-context shape (#99, user
/// approved 19 Dec): fee<=50%-of-escrow ratio is exempt ONLY
/// here; escrow still >= max(0.5, tariff*1.1, live_min) where
/// tariff = target Gn x 2.05e-8. All other shapes keep the
/// ratio term (2*fee) unchanged.
pub fn tariff_escrow_floor(target_gn: f64, live_min: f64) -> f64 {
    0.5f64.max(target_gn.max(0.0) * 2.05e-8 * 1.1).max(live_min)
}
pub fn escrow_for_shape(target_gn: f64, fee: f64, live_min: f64, agent_cap: f64, full_context: bool) -> f64 {
    if full_context {
        // #117 cheap escrow: live_min+0.01, floor 0.5 (refill
        // unlock), ceiling 1.05 where tariff allows; a binding
        // live_min above 1.05 is kept (ranked behind cheap
        // supply, anti-rollover logged at pick).
        let base = 0.5f64.max(target_gn.max(0.0) * 2.05e-8 * 1.1);
        return crate::candidates::cheap_escrow(live_min, live_min > 0.0, base)
            .min(AUTO_ESCROW_CAP.min(agent_cap));
    }
    let target_term = target_gn.max(0.0) * 2.05e-8 * 1.1;
    let want = 1.0f64.max(2.0 * fee).max(live_min).max(target_term);
    want.min(AUTO_ESCROW_CAP.min(agent_cap))
}

/// Highest rung <= `start` whose estimated escrow (live_min
/// unknown at plan time, taken as 0) is affordable:
/// balance - escrow - fee >= reserve. None when even rung 0 is
/// unaffordable — the caller degrades a low wallet to legacy
/// low-balance sizing instead of refusing every session.
pub fn affordable_rung(
    start: usize,
    balance: f64,
    fee: f64,
    reserve: f64,
    agent_cap: f64,
) -> Option<usize> {
    (0..=start.min(MAX_RUNG)).rev().find(|&n| {
        let esc = escrow_for_shape(rung(n).target_gn, fee, 0.0, agent_cap, rung(n).full_context);
        balance - esc - fee >= reserve
    })
}

/// Persisted per-agent ladder state (state/escalation.json).
/// Default = rung 0; seeding to a higher rung is a deploy-time
/// file write with a recorded reason, never a code default.
#[derive(Debug, Clone, PartialEq)]
pub struct Escalation {
    pub rung: usize,
    /// Consecutive clean settles at the current rung.
    pub consec_clean: u32,
    /// Consecutive clean settles while rung >= 2 (parallel gate).
    pub consec_clean_ge2: u32,
    pub parallel_unlocked: bool,
    pub ema_latency_secs: f64,
    pub last_outcome: String,
    pub last_change: String,
    pub seed_reason: String,
    pub updated_at: i64,
}
impl Default for Escalation {
    fn default() -> Self {
        Escalation {
            rung: 0,
            consec_clean: 0,
            consec_clean_ge2: 0,
            parallel_unlocked: false,
            ema_latency_secs: DEFAULT_EMA_LATENCY_SECS,
            last_outcome: String::new(),
            last_change: String::new(),
            seed_reason: String::new(),
            updated_at: 0,
        }
    }
}
impl Escalation {
    /// Tolerant parse: missing/corrupt fields fall back to the
    /// rung-0 default per field; rung is clamped, EMA is clamped
    /// to a sane band so a hand-edited file cannot starve or
    /// flood turns_eff.
    pub fn from_json(v: &Value) -> Escalation {
        let mut e = Escalation::default();
        if let Some(n) = v.get("rung").and_then(|x| x.as_u64()) {
            e.rung = (n as usize).min(MAX_RUNG);
        }
        if let Some(n) = v.get("consec_clean").and_then(|x| x.as_u64()) {
            e.consec_clean = n.min(1000) as u32;
        }
        if let Some(n) = v.get("consec_clean_ge2").and_then(|x| x.as_u64()) {
            e.consec_clean_ge2 = n.min(1000) as u32;
        }
        e.parallel_unlocked = v
            .get("parallel_unlocked")
            .and_then(|x| x.as_bool())
            .unwrap_or(false)
            && e.rung >= 2;
        if let Some(x) = v.get("ema_latency_secs").and_then(|x| x.as_f64()) {
            if x.is_finite() && x > 0.0 {
                e.ema_latency_secs = x.clamp(10.0, 600.0);
            }
        }
        let s = |k: &str| {
            v.get(k)
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .chars()
                .take(300)
                .collect::<String>()
        };
        e.last_outcome = s("last_outcome");
        e.last_change = s("last_change");
        e.seed_reason = s("seed_reason");
        e.updated_at = v.get("updated_at").and_then(|x| x.as_i64()).unwrap_or(0);
        e
    }
    pub fn to_json(&self) -> Value {
        let r = rung(self.rung);
        json!({
            "rung": self.rung,
            "turns": r.turns,
            "ctx_14b": r.ctx_14b,
            "ctx_32b": r.ctx_32b,
            "duration_secs": r.duration_secs,
            "target_gn": r.target_gn,
            "target_voucher": r.target_gn * 2e-8,
            "consec_clean": self.consec_clean,
            "consec_clean_ge2": self.consec_clean_ge2,
            "parallel_unlocked": self.parallel_unlocked,
            "ema_latency_secs": (self.ema_latency_secs * 10.0).round() / 10.0,
            "last_outcome": self.last_outcome,
            "last_change": self.last_change,
            "seed_reason": self.seed_reason,
            "updated_at": self.updated_at,
        })
    }
    /// Fold measured per-turn latencies (seconds) into the EMA,
    /// alpha 0.3 per sample, samples clamped to [5, 600] so one
    /// hung turn cannot poison the projection for days.
    pub fn observe_latencies(&mut self, samples_secs: &[f64]) {
        for &s in samples_secs {
            if s.is_finite() && s > 0.0 {
                let s = s.clamp(5.0, 600.0);
                self.ema_latency_secs =
                    (0.7 * self.ema_latency_secs + 0.3 * s).clamp(10.0, 600.0);
            }
        }
    }
}

/// Outcome classes the ladder reacts to. Classification (engine)
/// is proof-based: Settled requires the existing voucher/coop
/// proof; clean additionally requires acked >= 80% of effective
/// turns OR acked Gn >= 80% of target, with no TOPLOC/ack-401
/// evidence problem.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LadderOutcome {
    Clean,
    /// Settled, but truncated/short of the clean bar.
    SettledNotClean,
    /// Verified turns > 0 but settle-stage failure
    /// (TOPLOC evidence missing, coop close stalled, ...).
    SettleFail,
    /// Channel opened, zero verified turns (turn-stage failure).
    TurnFail,
    /// Never-ack / open-stage / preopen / zero-cost: the session
    /// never tested the rung, so the ladder does not move.
    NoChange,
}
impl LadderOutcome {
    pub fn label(&self) -> &'static str {
        match self {
            LadderOutcome::Clean => "clean",
            LadderOutcome::SettledNotClean => "settled_not_clean",
            LadderOutcome::SettleFail => "settle_fail",
            LadderOutcome::TurnFail => "turn_fail",
            LadderOutcome::NoChange => "no_change",
        }
    }
}

/// Clean-settle bar: acked turns >= 80% of effective turns OR
/// acked Gn >= 80% of the rung target. Either proves the shape;
/// Gn is the voucher lever, turns are the latency proof.
pub fn is_clean(acked_turns: f64, effective_turns: usize, acked_gn: f64, target_gn: f64) -> bool {
    (effective_turns > 0 && acked_turns >= 0.8 * effective_turns as f64)
        || (target_gn > 0.0 && acked_gn >= 0.8 * target_gn)
}

/// Clean proof of a RUNG shape (#96): a settleable-cap/latency
/// truncation to a few turns must not step the ladder up or
/// count toward parallel unlock. Requires acked >=80% of the
/// rung's turns OR acked Gn >=80% of target, with effective
/// turns at least 80% of rung turns when relying on turns.
pub fn is_clean_rung(acked_turns: f64, effective_turns: usize, rung_turns: usize, acked_gn: f64, target_gn: f64) -> bool {
    (target_gn > 0.0 && acked_gn >= 0.8 * target_gn)
        || (rung_turns > 0
            && effective_turns as f64 >= 0.8 * rung_turns as f64
            && acked_turns >= 0.8 * rung_turns as f64)
}

/// Apply one proven outcome. Returns a human-readable action for
/// the log/dashboard. Rules:
/// - Clean: +1 rung (2 consecutive cleans required at rung >= 3,
///   where sessions are long/expensive to fail); parallel
///   unlocks after 2 consecutive cleans at rung >= 2.
/// - SettledNotClean: rung holds (it settled; truncation is a
///   sizing signal, not a failure), counters + parallel reset.
/// - SettleFail: -2 rungs (verified work stranded is the costly
///   failure; back off hard), counters + parallel reset.
/// - TurnFail: -1 rung, counters + parallel reset.
/// - NoChange: nothing moves, counters preserved (no session
///   tested the rung).
pub fn apply(e: &mut Escalation, outcome: LadderOutcome, now: i64) -> String {
    let old = e.rung;
    let action = match outcome {
        LadderOutcome::Clean => {
            e.consec_clean += 1;
            if e.rung >= 2 {
                e.consec_clean_ge2 += 1;
                if e.consec_clean_ge2 >= 2 {
                    e.parallel_unlocked = true;
                }
            }
            let need = if e.rung >= 3 { 2 } else { 1 };
            if e.consec_clean >= need && e.rung < MAX_RUNG {
                e.rung += 1;
                e.consec_clean = 0;
                format!("clean settle: rung {} -> {}", old, e.rung)
            } else if e.rung >= MAX_RUNG {
                format!("clean settle: rung {} (top, holds)", old)
            } else {
                format!(
                    "clean settle: rung {} holds ({}/{} cleans to step up)",
                    old, e.consec_clean, need
                )
            }
        }
        LadderOutcome::SettledNotClean => {
            e.consec_clean = 0;
            e.consec_clean_ge2 = 0;
            e.parallel_unlocked = false;
            format!("settled not clean: rung {} holds, counters/parallel reset", old)
        }
        LadderOutcome::SettleFail => {
            e.rung = e.rung.saturating_sub(2);
            e.consec_clean = 0;
            e.consec_clean_ge2 = 0;
            e.parallel_unlocked = false;
            format!("settle-stage fail: rung {} -> {}", old, e.rung)
        }
        LadderOutcome::TurnFail => {
            e.rung = e.rung.saturating_sub(1);
            e.consec_clean = 0;
            e.consec_clean_ge2 = 0;
            e.parallel_unlocked = false;
            format!("turn-stage fail (opened, 0 verified): rung {} -> {}", old, e.rung)
        }
        LadderOutcome::NoChange => {
            format!("no-change outcome (never-ack/open/preopen): rung {} holds", old)
        }
    };
    if outcome != LadderOutcome::NoChange {
        e.last_outcome = outcome.label().to_string();
        e.last_change = action.clone();
        e.updated_at = now;
    }
    action
}

/// Apply one outcome from a parallel batch, serialised by the
/// caller under escalation.lock. Siblings all tested the same
/// rung; without this, last-writer-wins erased demotions and
/// clean streaks (#96). Rules: a failure sibling always relocks
/// parallel and steps down once (not once per sibling); a clean
/// sibling steps up only from the tested rung, counts toward
/// parallel unlock if a sibling already stepped up, and never
/// resurrects a rung a failure sibling demoted.
pub fn apply_parallel(e: &mut Escalation, outcome: LadderOutcome, tested_rung: usize, now: i64) -> String {
    match outcome {
        LadderOutcome::Clean => {
            if e.rung == tested_rung {
                apply(e, outcome, now)
            } else if e.rung > tested_rung {
                if tested_rung >= 2 {
                    e.consec_clean_ge2 += 1;
                    if e.consec_clean_ge2 >= 2 { e.parallel_unlocked = true; }
                }
                e.last_outcome = outcome.label().to_string();
                e.last_change = format!("clean sibling at rung {} counted toward parallel unlock (rung {} already stepped up)", tested_rung, e.rung);
                e.updated_at = now;
                e.last_change.clone()
            } else {
                e.last_outcome = outcome.label().to_string();
                e.last_change = format!("clean sibling at rung {} recorded; rung {} demoted by failure sibling, no resurrect", tested_rung, e.rung);
                e.updated_at = now;
                e.last_change.clone()
            }
        }
        LadderOutcome::SettledNotClean | LadderOutcome::SettleFail | LadderOutcome::TurnFail => {
            if e.rung >= tested_rung {
                apply(e, outcome, now)
            } else {
                e.consec_clean = 0;
                e.consec_clean_ge2 = 0;
                e.parallel_unlocked = false;
                e.last_outcome = outcome.label().to_string();
                e.last_change = format!("{} sibling at rung {} recorded; already demoted to {}, parallel relocked, no double step-down", outcome.label(), tested_rung, e.rung);
                e.updated_at = now;
                e.last_change.clone()
            }
        }
        LadderOutcome::NoChange => apply(e, outcome, now),
    }
}

/// state/multi_turn_mode flag resolution. `auto`, missing, `on`
/// and any invalid value all mean the ladder (invalid used to
/// fall through to scaled 128 turns — the typo trap: one bad
/// flag value armed the least-proven shape in the system).
/// Explicit canaryN/onN (2..=128, no 9-16 gap) and off remain as
/// legacy/manual overrides; canaryLong/onLong keep their legacy
/// 128 meaning only when written out in full.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlagMode {
    Auto,
    Explicit { turns: usize, canary: bool },
    Off,
}
pub fn parse_flag(flag: &str) -> FlagMode {
    let v = flag.trim();
    match v {
        "off" => return FlagMode::Off,
        "canaryLong" => return FlagMode::Explicit { turns: 128, canary: true },
        "onLong" => return FlagMode::Explicit { turns: 128, canary: false },
        // Bare "canary" legacy: scaled short, parallel=1. Kept as
        // an explicit 3-turn canary (the old scaled.min(3) cap for
        // every mode that reached it in practice).
        "canary" => return FlagMode::Explicit { turns: 3, canary: true },
        _ => {}
    }
    for (prefix, canary) in [("canary", true), ("on", false)] {
        if let Some(rest) = v.strip_prefix(prefix) {
            if let Ok(n) = rest.parse::<usize>() {
                if (2..=128).contains(&n) {
                    return FlagMode::Explicit { turns: n, canary };
                }
            }
            // canary<garbage> / on<garbage>: invalid -> auto rung
            // from state, never 128, never silent single.
            return FlagMode::Auto;
        }
    }
    // "auto", "", "on" handled above by prefix fallthrough? "on"
    // strips to "" which fails parse -> Auto. Everything else
    // invalid -> Auto.
    FlagMode::Auto
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ladder_shape() {
        assert_eq!(RUNGS.len(), 7);
        assert_eq!(rung(0).turns, 4); assert!(rung(0).full_context);
        assert_eq!(rung(1).turns, 5); assert!(rung(1).full_context);
        assert_eq!(rung(3).turns, 12); assert!(rung(3).full_context);
        assert!((rung(3).target_gn * 2e-8 - 0.30).abs() < 1e-9, "rung3 = 0.3 voucher target");
        assert!((rung(4).target_gn * 2e-8 - 0.40).abs() < 1e-9, "rung4 = 0.4 voucher target");
        assert_eq!(rung(6).turns, 30);
        assert_eq!(rung(99).turns, 30, "clamped");
        for w in RUNGS.windows(2) {
            assert!(w[1].turns > w[0].turns);
            assert!(w[1].target_gn > w[0].target_gn);
            assert!(w[1].duration_secs >= w[0].duration_secs);
        }
        // voucher math: target Gn * 2e-8
        assert!((rung(0).target_gn * 2e-8 - 0.15).abs() < 1e-9);
        assert!((rung(6).target_gn * 2e-8 - 0.80).abs() < 1e-9);
    }

    #[test]
    fn flag_parse_no_typo_trap() {
        assert_eq!(parse_flag("auto"), FlagMode::Auto);
        assert_eq!(parse_flag(""), FlagMode::Auto);
        assert_eq!(parse_flag("on"), FlagMode::Auto);
        assert_eq!(parse_flag("garbage"), FlagMode::Auto);
        assert_eq!(parse_flag("canary9x"), FlagMode::Auto);
        assert_eq!(parse_flag("on129"), FlagMode::Auto);
        assert_eq!(parse_flag("off"), FlagMode::Off);
        assert_eq!(parse_flag("canary8"), FlagMode::Explicit { turns: 8, canary: true });
        assert_eq!(parse_flag("canary12"), FlagMode::Explicit { turns: 12, canary: true }, "9-16 gap closed");
        assert_eq!(parse_flag("on17"), FlagMode::Explicit { turns: 17, canary: false });
        assert_eq!(parse_flag("canary128"), FlagMode::Explicit { turns: 128, canary: true });
        assert_eq!(parse_flag("canaryLong"), FlagMode::Explicit { turns: 128, canary: true });
        assert_eq!(parse_flag(" auto \n"), FlagMode::Auto);
    }

    #[test]
    fn turns_eff_projection() {
        // Rung1: 12 turns, 3600s, EMA 103s live median:
        // floor((3600-900-120)/103)=25 -> rung turns bind.
        assert_eq!(turns_eff(12, 1024, None, 3600, 103.0), 12);
        // Rung0 on its 2400s channel: floor(1380/103)=13 -> 8.
        assert_eq!(turns_eff(8, 1024, None, 2400, 103.0), 8);
        // Old canary8 shape (1200s, short reserve 700):
        // floor((1200-700-120)/103)=3 — the live truncation.
        assert_eq!(turns_eff(8, 1024, None, 1200, 103.0), 3);
        // Rung6 at median latency caps by projection, not rung.
        assert_eq!(turns_eff(30, 1024, None, 3600, 103.0), 25);
        // #103 rung3 12 full-context turns fit 3600s at EMA 99s.
        assert_eq!(turns_eff(12, 1024, None, 3600, 99.0), 12);
        // Offer maxTurns and settleable cap bind.
        assert_eq!(turns_eff(24, 10, None, 3600, 90.0), 10);
        assert_eq!(turns_eff(24, 1024, Some(5), 3600, 90.0), 5);
        assert_eq!(turns_eff(24, 0, None, 3600, 90.0), 0, "no maxTurns fails closed");
        assert_eq!(turns_eff(24, 1024, None, 900, 90.0), 0, "channel too short");
        // Bad EMA falls back to default 90.
        assert_eq!(turns_eff(12, 1024, None, 3600, f64::NAN), 12);
    }

    #[test]
    fn escrow_formula() {
        // Floor 1.0 (never the old rejected 0.8), fee ratio term.
        assert_eq!(escrow_for(2_500_000.0, 0.1, 0.5, 27.0), 1.0);
        assert!((escrow_for(4_000_000.0, 0.6, 0.5, 27.0) - 1.2).abs() < 1e-9, "2*fee");
        assert!((escrow_for(4_000_000.0, 1.19, 0.5, 27.0) - 2.38).abs() < 1e-9);
        assert_eq!(escrow_for(40_000_000.0, 1.25, 0.5, 27.0), 2.5, "cap 2.5, never 27 target");
        assert_eq!(escrow_for(4_000_000.0, 0.1, 1.6, 2.5), 1.6, "live_min raises");
        // Target term alone stays under floor across the ladder.
        assert!(40_000_000.0 * 2.05e-8 * 1.1 < 1.0);
    }

    #[test]
    fn affordable_degrade() {
        // Agent-07-like: 1.315 balance, dip fee 0.1, reserve 0.05.
        assert_eq!(affordable_rung(1, 1.315, 0.1, 0.05, 2.5), Some(1));
        // Tiny wallet: even rung0 escrow 1.0 unaffordable -> None
        // (caller degrades to legacy low sizing, not refuse-all).
        assert_eq!(affordable_rung(6, 0.85, 0.1, 0.05, 2.5), Some(4), "#103 rung4 full-context tariff escrow 0.5 fits tiny wallet");
        // Funded: full ladder affordable.
        assert_eq!(affordable_rung(6, 66.0, 1.19, 1.2, 27.0), Some(6));
    }

    #[test]
    fn step_up_down_rules() {
        let mut e = Escalation::default();
        assert_eq!(e.rung, 0);
        apply(&mut e, LadderOutcome::Clean, 100);
        assert_eq!(e.rung, 1, "1 clean steps up below rung3");
        apply(&mut e, LadderOutcome::Clean, 200);
        assert_eq!(e.rung, 2);
        assert!(!e.parallel_unlocked);
        apply(&mut e, LadderOutcome::Clean, 300);
        assert_eq!(e.rung, 3);
        assert!(!e.parallel_unlocked, "only 1 clean at rung>=2 so far");
        apply(&mut e, LadderOutcome::Clean, 400);
        assert_eq!(e.rung, 3, "rung>=3 needs 2 consecutive cleans");
        assert!(e.parallel_unlocked, "2 cleans at rung>=2 unlocks parallel");
        apply(&mut e, LadderOutcome::Clean, 500);
        assert_eq!(e.rung, 4);
        // Settle fail: -2, parallel locked again.
        apply(&mut e, LadderOutcome::SettleFail, 600);
        assert_eq!(e.rung, 2);
        assert!(!e.parallel_unlocked);
        assert_eq!(e.consec_clean, 0);
        // Turn fail: -1.
        apply(&mut e, LadderOutcome::TurnFail, 700);
        assert_eq!(e.rung, 1);
        // Never-ack/open/preopen: no move, counters preserved.
        apply(&mut e, LadderOutcome::Clean, 800);
        assert_eq!(e.rung, 2);
        let before = e.clone();
        apply(&mut e, LadderOutcome::NoChange, 900);
        assert_eq!(e.rung, before.rung);
        assert_eq!(e.consec_clean_ge2, before.consec_clean_ge2);
        // Settled-not-clean holds rung, resets counters/parallel.
        apply(&mut e, LadderOutcome::SettledNotClean, 1000);
        assert_eq!(e.rung, 2);
        assert_eq!(e.consec_clean_ge2, 0);
        // Floor at rung 0.
        let mut e0 = Escalation::default();
        apply(&mut e0, LadderOutcome::SettleFail, 1);
        assert_eq!(e0.rung, 0);
        // Top rung holds.
        let mut e6 = Escalation { rung: 6, ..Default::default() };
        apply(&mut e6, LadderOutcome::Clean, 1);
        apply(&mut e6, LadderOutcome::Clean, 2);
        assert_eq!(e6.rung, 6);
    }

    #[test]
    fn clean_bar_and_ema_and_json() {
        assert!(is_clean(10.0, 12, 0.0, 4_000_000.0), "acked>=80% turns");
        assert!(!is_clean(9.0, 12, 0.0, 4_000_000.0));
        assert!(is_clean(2.0, 12, 3_200_000.0, 4_000_000.0), "Gn>=80% target");
        assert!(!is_clean(2.0, 12, 3_000_000.0, 4_000_000.0));
        let mut e = Escalation::default();
        e.observe_latencies(&[103.0, 103.0]);
        assert!(e.ema_latency_secs > 95.0 && e.ema_latency_secs < 103.0);
        e.observe_latencies(&[10_000.0]);
        assert!(e.ema_latency_secs <= 600.0, "clamped");
        // JSON round-trip + tolerant parse.
        let mut e2 = Escalation { rung: 1, seed_reason: "seed".into(), ..Default::default() };
        e2.ema_latency_secs = 103.0;
        let back = Escalation::from_json(&e2.to_json());
        assert_eq!(back.rung, 1);
        assert_eq!(back.seed_reason, "seed");
        assert!((back.ema_latency_secs - 103.0).abs() < 0.1);
        let corrupt = Escalation::from_json(&json!({"rung": 99, "ema_latency_secs": -5}));
        assert_eq!(corrupt.rung, MAX_RUNG);
        assert_eq!(corrupt.ema_latency_secs, DEFAULT_EMA_LATENCY_SECS);
        assert_eq!(Escalation::from_json(&json!({})).rung, 0, "default rung0");
        // Parallel unlock cannot survive below rung2 in the file.
        let bad = Escalation::from_json(&json!({"rung": 1, "parallel_unlocked": true}));
        assert!(!bad.parallel_unlocked);
    }

    #[test]
    fn long_definition_and_context() {
        assert!(is_long(12, 3600), "rung1 long by duration");
        assert!(is_long(8, 2400));
        assert!(is_long(17, 1200));
        assert!(!is_long(8, 1200), "old canary shape short");
        assert_eq!(close_reserve_secs(12, 3600), 900);
        assert_eq!(close_reserve_secs(8, 1200), 700);
        assert_eq!(context_tokens(1, "qwen/qwen3-14b"), 40_000);
        assert_eq!(context_tokens(1, "qwen/qwen3-32b-fp8"), 12_000);
        assert_eq!(context_tokens(5, "qwen/qwen3-32b-fp8"), 24_000);
        assert_eq!(context_tokens(0, "qwen/qwen3-14b"), 40_000);
    }
    #[test]
    fn apply_parallel_failure_not_erased_by_clean_sibling() {
        // #96: clean sibling first steps up, failure sibling must
        // still demote+relock; reverse order must not resurrect.
        let mut e = Escalation { rung: 2, parallel_unlocked: true, ..Default::default() };
        apply_parallel(&mut e, LadderOutcome::Clean, 2, 100);
        assert_eq!(e.rung, 3);
        apply_parallel(&mut e, LadderOutcome::SettleFail, 2, 101);
        assert!(e.rung <= 2 && !e.parallel_unlocked, "failure sibling demotes from stepped-up rung: rung={}", e.rung);
        let mut e2 = Escalation { rung: 2, parallel_unlocked: true, ..Default::default() };
        apply_parallel(&mut e2, LadderOutcome::SettleFail, 2, 100);
        assert_eq!(e2.rung, 0);
        apply_parallel(&mut e2, LadderOutcome::Clean, 2, 101);
        assert_eq!(e2.rung, 0, "clean sibling must not resurrect demoted rung");
        assert!(!e2.parallel_unlocked);
        // Two failure siblings: one demotion only, no double -2.
        let mut e3 = Escalation { rung: 3, ..Default::default() };
        apply_parallel(&mut e3, LadderOutcome::SettleFail, 3, 100);
        apply_parallel(&mut e3, LadderOutcome::SettleFail, 3, 101);
        assert_eq!(e3.rung, 1);
    }

}
