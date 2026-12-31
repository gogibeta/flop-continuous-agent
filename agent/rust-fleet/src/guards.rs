//! Pure guard math ported 1:1 from flop-loop.sh. Every function here is
//! deterministic and unit-tested; the daemon must refuse exactly where the
//! shell master refuses.
use crate::config::Guards;
use crate::util::parse_iso;
use serde_json::Value;
use std::collections::BTreeMap;

pub fn effective_reserve(g: &Guards, balance: Option<f64>) -> f64 {
    match balance {
        Some(b) if b < g.bootstrap_balance_below => g.bootstrap_reserve,
        Some(_) => g.reserve,
        None => g.bootstrap_reserve, // master: unknown -> bal 0 -> 0.05; spend still refuses on unknown balance earlier
    }
}

/// fee_too_high: escrow<=0, fee<=0/missing, fee>cap, or fee>50% escrow.
pub fn fee_too_high(g: &Guards, escrow: f64, fee: Option<f64>) -> bool {
    fee_too_high_shape(g, escrow, fee, None)
}
/// #99 user-approved tariff exemption: when `tariff_floor` is
/// Some (full-context shape only) and escrow >= that floor,
/// the fee<=50%-of-escrow ratio does not bind; fee_max and
/// positivity still bind. Escrow below the floor keeps the
/// ratio (exemption can never shrink escrow under tariff).
pub fn fee_too_high_shape(g: &Guards, escrow: f64, fee: Option<f64>, tariff_floor: Option<f64>) -> bool {
    match fee {
        None => true,
        Some(fee) => {
            let ratio_ok = match tariff_floor {
                Some(floor) if escrow >= floor => true,
                _ => fee <= g.fee_ratio_max * escrow,
            };
            escrow <= 0.0 || fee <= 0.0 || fee > g.fee_max || !ratio_ok
        }
    }
}
/// Pre-open duration fit (#99, relaxed #103): seconds the
/// pallet cap rate needs to make target Gn settleable; fit =
/// need <= 75% of channel duration, matching the bridge
/// settleable ceiling cap_rate*(duration-900) at 3600s
/// (2700/3600). The old 60% rejected the proven proof miner
/// (cap 5632) for a 15M target it can actually settle.
/// None when rate unknown (fail-open).
pub fn capacity_need_secs(target_gn: f64, session_cap_rate: f64) -> Option<f64> {
    if target_gn > 0.0 && session_cap_rate > 0.0 {
        Some((target_gn / session_cap_rate).ceil())
    } else {
        None
    }
}
pub fn capacity_fit_ok(target_gn: f64, session_cap_rate: f64, duration_secs: i64) -> bool {
    match capacity_need_secs(target_gn, session_cap_rate) {
        Some(need) => need <= 0.75 * duration_secs as f64,
        None => true,
    }
}
/// 2-strikes model:miner (#99): same model on same miner
/// failed twice with no settle in 24h -> blocked. Key is
/// "model|miner" in the fleet outcomes map.
pub fn miner_model_two_strikes(e: Option<&MinerOutcome>, now: i64) -> bool {
    match e {
        Some(e) => {
            e.failed >= 2
                && e.settled == 0
                && parse_iso(&e.last_utc).map(|t| now - t < 86_400).unwrap_or(false)
        }
        None => false,
    }
}
/// Ceiling gate, FAIL-CLOSED (15 Dec 2026 race fix): a missing/stale
/// multiplier refuses pre-attempt instead of proceeding blind into a
/// CLI/SDK ceiling refusal that burns a counted attempt. CLI path
/// (default, all low-balance agents): refuse at >=49x (CLI 0.13.0 has
/// no override for the SDK 50x default). SDK-direct path (funded
/// agents only, state/session_open_mode=sdk): refuse above the user
/// per-agent cap (default 85x; live funded agent-01/06 110x, user
/// 20 Dec 2026 #118; above 110x refuse/skip, zero burn); exactly at cap is allowed (fee_max/ratio still
/// bind, and the bridge re-reads the chain multiplier fail-closed
/// immediately before open).
pub fn ceiling_refuse(g: &Guards, mult: Option<f64>) -> bool {
    ceiling_refuse_path(g, mult, false)
}
pub fn ceiling_refuse_path(g: &Guards, mult: Option<f64>, sdk_path: bool) -> bool {
    ceiling_refuse_path_canary(g, mult, sdk_path, false)
}
/// #127 fee canary: ONE friend (own run-loop FEE_CANARY_APPROVED=1)
/// may open at up to the funded 110x ceiling with escrow cap still
/// 2.5 and bounded attempts/fee-loss (engine). Never SDK escrow.
pub fn ceiling_refuse_path_canary(g: &Guards, mult: Option<f64>, sdk_path: bool, fee_canary: bool) -> bool {
    match mult {
        None => true,
        Some(m) if sdk_path => m > g.sdk_ceiling_mult_refuse,
        Some(m) if fee_canary => m > 110.0,
        Some(m) => m >= g.ceiling_mult_refuse,
    }
}
/// #127 bounded liveness probe bounds. A funded wallet below the
/// 10 FLOP floor (or a fee-canary friend above 49x) may still run
/// single sessions while ALL of these hold: attempts today below
/// the probe cap, today's non-settled fees below the probe
/// fee-loss sub-cap (~3 opens at 100x), and post-session free
/// balance (balance - escrow cap 1.6 - fee) stays >= 3.0 hard
/// minimum. Worst-case probe burn/day = sub-cap + one fee.
pub const PROBE_MAX_ATTEMPTS_DAY: u32 = 6;
pub const PROBE_FEE_LOSS_SUBCAP: f64 = 3.54;
pub const PROBE_HARD_FREE_MIN: f64 = 3.0;
pub const PROBE_ESCROW_CAP: f64 = 1.26; // #127b max auto cheap escrow observed; 1.6 blocked agent-01 probe2 at 5.748 (free 2.97<3) though actual escrow ~1.01
/// #131: probe escrow cap is enforced, not just arithmetic.
/// Effective cap in probe mode; live_min above it must reject,
/// never escrow above it.
pub fn probe_effective_escrow_cap(normal_cap: f64, probe: bool) -> f64 {
    if probe { normal_cap.min(PROBE_ESCROW_CAP) } else { normal_cap }
}
pub fn probe_escrow_ok(balance: f64, fee: f64, escrow: f64) -> bool {
    balance.is_finite() && fee.is_finite() && escrow.is_finite()
        && escrow <= PROBE_ESCROW_CAP + 1e-9
        && balance - escrow - fee >= PROBE_HARD_FREE_MIN
}
/// Cap a sized escrow for probe: Some(capped) when live_min fits
/// under the cap, None when live_min itself exceeds it (reject).
pub fn probe_cap_escrow(sized: f64, live_min: f64) -> Option<f64> {
    if live_min > PROBE_ESCROW_CAP + 1e-9 { None } else { Some(sized.min(PROBE_ESCROW_CAP)) }
}
pub fn probe_allowed(balance: f64, fee: f64, attempts_today: u32, nonsettled_fee_today: f64) -> bool {
    balance.is_finite()
        && fee > 0.0
        && attempts_today < PROBE_MAX_ATTEMPTS_DAY
        && nonsettled_fee_today < PROBE_FEE_LOSS_SUBCAP
        && balance - PROBE_ESCROW_CAP - fee >= PROBE_HARD_FREE_MIN
}
/// #146 user-approved 31 Dec: funded signed-offer sessions may
/// escrow at a repriced miner minimum above the old 1.6 auto
/// gate (live mins 5.9-14 at fee 100x). Bounded: funded-SDK
/// approved + SDK path only, never probe/low/friends, escrow =
/// live_min+0.01 (cheapest known minimum, no blind extra), and
/// post-spend free balance must stay >= max(2.0, reserve) so
/// reclaim/timeout fees remain payable. Floor-10 entry gate,
/// fee gate 1.38/110x, tip, fee-loss ledger unchanged; engine
/// forces single-session (no parallel high-min) and agent-06
/// waits for agent-01 ack/settle proof.
pub const SIGNED_HIGH_MIN_THRESHOLD: f64 = 1.6;
pub const SIGNED_HIGH_MIN_POST_FREE_MIN: f64 = 2.0;
pub fn signed_high_min_escrow(live_min: f64) -> f64 { live_min + 0.01 }
pub fn signed_high_min_ok(funded_sdk_approved: bool, sdk_path: bool, probe: bool, low: bool,
    balance: f64, fee: f64, reserve: f64, live_min: f64, escrow: f64) -> bool {
    funded_sdk_approved && sdk_path && !probe && !low
        && live_min > SIGNED_HIGH_MIN_THRESHOLD
        && escrow >= live_min && escrow <= signed_high_min_escrow(live_min) + 1e-9
        && balance.is_finite() && fee.is_finite() && fee > 0.0
        && balance - escrow - fee >= SIGNED_HIGH_MIN_POST_FREE_MIN.max(reserve)
}
/// Timeout-fee coefficient (reclaim bridge: timeout fee ~= 0.015016 x
/// NextFeeMultiplier FLOP). kvzuobai lesson (15 Dec): never open a
/// channel whose post-escrow+fee free balance cannot pay a timeout
/// reclaim at the current multiplier, or escrow strands when the
/// wallet is drained. Funded reserve = max(reserve, timeout fee est).
/// At <=79.9x this equals the plain 1.2 reserve (no behaviour change
/// in the old CLI band); at 85x it is ~1.276.
pub const TIMEOUT_FEE_COEFF: f64 = 0.015016;
pub fn funded_reserve(g: &Guards, balance: f64, mult: Option<f64>) -> f64 {
    let base = effective_reserve(g, Some(balance));
    if balance < g.bootstrap_balance_below {
        return base; // below-2/bootstrap path untouched
    }
    match mult {
        Some(m) => base.max(TIMEOUT_FEE_COEFF * m),
        None => base, // ceiling gate fail-closes on None before spend
    }
}
/// Effective escrow cap for a spend path: a configured cap above
/// the fleet default 2.5 is honoured ONLY on the funded SDK-direct
/// path (agent-01/06, user-approved 16 Dec 2026). CLI/low-balance
/// paths stay capped at 2.5 even if run-loop.sh says 5, so a friend
/// can never inherit the funded cap by config copy-paste.
/// Reclaim-fee reserve (17 Dec 2026 repo-owner bug report §2.1):
/// when escrow is already parked in known channels, a new spend
/// must leave enough FREE balance to pay one reclaim at a
/// conservative multiplier, in EVERY mode. The old below-3
/// reserve dropped to 0.05, so a wallet could spend itself to
/// 0.05 free with 4.374 parked and then never afford the ~0.15
/// reclaim fee at 12x (deadlock until passive timeout / <=3x).
/// Conservative multiplier = max(25x, 1.5x current), capped at
/// the 100x funded ceiling: fees can rise between open and
/// reclaim, so reserving only today's fee recreates the trap.
/// Bootstrap/starter sizing is exempt ONLY when nothing is
/// parked (known_count == 0 -> 0.0 here; caller keeps base
/// reserve). Unknown multiplier fails conservative (49x).
pub fn reclaim_conservative_mult(mult: Option<f64>) -> f64 {
    match mult {
        // #98: clamp raised 100 -> 125 (reserve only, no spend
        // cap change). Open ceiling caps at 100x but the
        // multiplier can rise after open; reserve at exactly
        // the 100x fee (1.5016) had zero margin.
        Some(m) if m.is_finite() && m > 0.0 => (m * 1.5).clamp(25.0, 125.0),
        _ => 49.0,
    }
}
pub fn reclaim_fee_reserve(known_count: usize, mult: Option<f64>) -> f64 {
    // #98: cover EVERY parked channel's reclaim fee (cap 3).
    // #127: cap the reserved multiplier at the reclaim-trigger
    // band (38x bulk trigger). Reclaim only ever submits when
    // fee <= 50% of channel escrow (escrows <=~1.6 => fee <=0.8
    // => mult <=53x, bulk <=38x); reserving 3 fees at 125x
    // (5.631 FLOP) reserved money for a reclaim our own guards
    // forbid, and with floor 10 deadlocked earning for days at
    // balance ~8. Reserve now max 3 x fee(38x) = 1.712, which
    // still pays 2-3 dip reclaims when the dip actually comes.
    if known_count == 0 {
        0.0
    } else {
        TIMEOUT_FEE_COEFF * reclaim_conservative_mult(mult).min(38.0) * known_count.min(3) as f64
    }
}
/// Reserve for a spend: base mode reserve, raised to cover one
/// reclaim whenever escrow is parked. Post-spend free balance
/// (balance - escrow - fee) must stay >= this value; every
/// affordable/target computation already subtracts `reserve`.
pub fn spend_reserve(base: f64, known_count: usize, mult: Option<f64>) -> f64 {
    base.max(reclaim_fee_reserve(known_count, mult))
}
/// Multiplier at/below which a reclaim fee fits `free` under the
/// relief budget (fee <= 0.99*free): mult_needed for dashboards.
/// None when free is unknown/non-positive.
pub fn reclaim_mult_needed(free: Option<f64>) -> Option<f64> {
    free.filter(|b| b.is_finite() && *b > 0.0)
        .map(|b| 0.99 * b / TIMEOUT_FEE_COEFF)
}
pub fn effective_escrow_cap(configured: f64, sdk_path: bool) -> f64 {
    if sdk_path { configured.min(27.0) } else { configured.min(2.5) }
}
pub fn ratio_floor(g: &Guards, floor: f64, fee: f64) -> f64 {
    floor.max(fee / g.fee_ratio_max)
}
/// Funded target: min(cap, balance-fee-reserve) when that covers the ratio
/// floor, else the ratio floor (candidates then skip honestly).
/// Low-balance wallets never inherit the cap target.
pub fn spend_target(
    g: &Guards,
    balance: f64,
    fee: f64,
    reserve: f64,
    ratio_floor: f64,
    low_eligible: bool,
) -> f64 {
    if low_eligible {
        return ratio_floor;
    }
    let affordable = balance - fee - reserve;
    let target = g.escrow_cap.min(affordable);
    if target >= ratio_floor {
        target
    } else {
        ratio_floor
    }
}
/// Low-balance eligibility: enabled, refill not unlocked, 0.49<=bal<3.
pub fn low_balance_eligible(enabled: bool, refill_unlocked: bool, balance: f64) -> bool {
    enabled && !refill_unlocked && (0.49..3.0).contains(&balance)
}
pub fn escrow_floor(g: &Guards, low_eligible: bool) -> f64 {
    if low_eligible {
        g.low_balance_floor
    } else {
        g.funded_floor
    }
}
/// Chosen escrow for a candidate: max(floor-or-target, live_min), but for
/// low-balance prefer 0.6 whenever affordable; never above cap (caller
/// checks spend_covered). `desired` is spend_target (funded) or the
/// low-balance preference.
pub fn chosen_escrow(desired: f64, live_min: f64) -> f64 {
    desired.max(live_min)
}
#[allow(dead_code)] // guard reference; engine SpendCtx::escrow_target is the live path, equivalence unit-tested below
pub fn low_balance_desired(
    g: &Guards,
    balance: f64,
    fee: f64,
    reserve: f64,
    live_min: f64,
) -> f64 {
    // MISTAKES #58 (14 Dec 2026): low-balance escrow is variable
    // max(0.5, 2x fee) via ratio_floor; the old hard 0.25 recheck cap is
    // gone. Prefer 0.6 only when ratio_floor < 0.6 and affordable.
    let ratio = ratio_floor(g, g.low_balance_floor, fee);
    let target = if ratio < g.low_balance_prefer
        && spend_covered(g, Some(balance), chosen_escrow(live_min, g.low_balance_prefer), fee, reserve, g.low_balance_floor)
    {
        g.low_balance_prefer
    } else {
        ratio
    };
    chosen_escrow(target, live_min)
}
/// Low-balance fresh-fee recheck (post-#58): abort on unavailable fee,
/// fee above balance-fit (bal-escrow-reserve), or fee_too_high. No 0.25 cap.
pub fn low_recheck_abort(g: &Guards, recheck_fee: Option<f64>, escrow: f64, balance: f64, reserve: f64) -> bool {
    match recheck_fee {
        None => true,
        Some(fee) => fee > balance - escrow - reserve || fee_too_high(g, escrow, Some(fee)),
    }
}
pub fn spend_covered(
    g: &Guards,
    balance: Option<f64>,
    escrow: f64,
    fee: f64,
    reserve: f64,
    floor: f64,
) -> bool {
    match balance {
        None => false,
        Some(bal) => floor <= escrow && escrow <= g.escrow_cap && bal >= escrow + fee + reserve,
    }
}

/// Adaptive escrow sizing (16 Dec 2026, user direction: smart
/// automatic from the network, +2-3% extra, not blind fixed cap).
///
/// Research basis (docs/MISTAKES #67): two voucher regimes.
/// A (observed now): voucher = escrow (10 settles x 2.5 = +25.00),
/// so escrow should reach the identified compute value. B
/// (announced): voucher = min(escrow, Gn x fixed price); escrow
/// above compute value buys nothing. No network field publishes
/// the voucher price; the best live proxy is catalog
/// settledMinerPaid/settledGn per miner (16 Dec median 1.74e-4
/// FLOP/Gn, p25 1.23e-4, p75 2.59e-4 across 14B miners), clamped
/// to that interquartile range so one miner's history cannot
/// distort sizing. Session Gn is token-based: ~2 GFLOP/token per
/// 1B params (14B ~= 28-30 Gn/token) x (prompt + max_tokens).
/// Identified value for our 14B session ~= 87.8k Gn x 1.74e-4
/// ~= 15.3 FLOP, so sizing saturates at the 5.0 funded ceiling;
/// smaller models size below it (4B ~= 4.5, 1.7B ~= 1.9). The
/// +2.5% margin applies to identified value AND as an acceptance
/// buffer over the miner's live minEscrow (offer staleness),
/// never above the per-agent cap. A regime detector fed by our
/// own settled voucher deltas overrides identified value with
/// the measured voucher value if ratio delta/escrow < 0.9
/// (regime B detected), so sizing collapses to measured value
/// +2.5% instead of overpaying.
pub const NETWORK_PAID_PER_GN_MEDIAN: f64 = 1.74e-4;
pub const NETWORK_PAID_PER_GN_P25: f64 = 1.23e-4;
pub const NETWORK_PAID_PER_GN_P75: f64 = 2.59e-4;
pub const SIZING_MARGIN: f64 = 1.025;
/// Regime-B live-min ceiling (#83): live_min > 2.5 in measured
/// regime B must be SKIPPED, never escrowed up to (5.125 bug).
pub const REGIME_B_LIVE_MIN_CAP: f64 = 2.5;

#[derive(Debug, Clone, PartialEq)]
pub struct EscrowSizing {
    pub escrow: f64,
    pub excessive_live_min: bool,
    pub identified_value: f64,
    pub gn: f64,
    pub paid_per_gn: f64,
    pub reason: String,
}

/// Model size in billions from slug ("qwen/qwen3-14b" -> 14,
/// "qwen3-1.7b" -> 1.7). None when unparseable.
pub fn model_params_b(slug: &str) -> Option<f64> {
    let s = slug.to_lowercase();
    let bytes = s.as_bytes();
    let mut best: Option<f64> = None;
    for i in 0..bytes.len() {
        if bytes[i] == b'b' && i > 0 && (bytes[i - 1].is_ascii_digit()) {
            // walk back over digits and one dot
            let mut j = i;
            let mut dot = false;
            while j > 0 {
                let c = bytes[j - 1];
                if c.is_ascii_digit() {
                    j -= 1;
                } else if c == b'.' && !dot && j >= 2 && bytes[j - 2].is_ascii_digit() {
                    dot = true;
                    j -= 1;
                } else {
                    break;
                }
            }
            if let Ok(v) = s[j..i].parse::<f64>() {
                if v > 0.0 && v <= 500.0 {
                    best = Some(v);
                }
            }
        }
    }
    best
}

/// Funded adaptive escrow. Caller guarantees not low-balance.
/// Bounds: [max(floor, ratio_floor, live_min), min(cap,
/// balance-fee-reserve)]; when affordability cannot cover the
/// ratio floor, returns the ratio floor so the candidate skips
/// honestly under spend_covered (spend_target parity).
#[allow(clippy::too_many_arguments)]
pub fn adaptive_escrow(
    g: &Guards,
    balance: f64,
    fee: f64,
    reserve: f64,
    ratio_floor: f64,
    live_min: f64,
    model_slug: &str,
    prompt_tokens: f64,
    paid_per_gn: Option<f64>,
    regime_ratio: Option<f64>,
    measured_value: Option<f64>,
) -> EscrowSizing {
    let params = model_params_b(model_slug).unwrap_or(14.0);
    let tokens = prompt_tokens.max(0.0) + g.max_tokens as f64;
    let gn = 2.0 * params * tokens;
    let rate = paid_per_gn
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(NETWORK_PAID_PER_GN_MEDIAN)
        .clamp(NETWORK_PAID_PER_GN_P25, NETWORK_PAID_PER_GN_P75);
    let network_value = gn * rate;
    let (identified, regime) = match (regime_ratio, measured_value) {
        (Some(r), Some(v)) if r < 0.9 && v > 0.0 => (v, "measured-regime-B"),
        (Some(r), _) if r >= 0.9 => (network_value, "voucher=escrow"),
        _ => (network_value, "network-value"),
    };
    let affordable = balance - fee - reserve;
    let ceiling = g.escrow_cap.min(affordable);
    let desired = (identified * SIZING_MARGIN)
        .max(live_min * SIZING_MARGIN)
        .max(ratio_floor)
        .max(g.funded_floor);
    let escrow = if ceiling >= ratio_floor {
        desired.min(ceiling).max(live_min.min(ceiling))
    } else {
        ratio_floor
    };
    EscrowSizing {
        escrow,
        excessive_live_min: regime == "measured-regime-B" && live_min > REGIME_B_LIVE_MIN_CAP,
        identified_value: identified,
        gn,
        paid_per_gn: rate,
        reason: format!(
            "adaptive[{} model={} params={}B tokens={:.0} gn={:.0} rate={:.3e} identified={:.3} +2.5% live_min={:.3} cap={} ceiling={:.3} -> escrow={:.6}]",
            regime, model_slug, params, tokens, gn, rate, identified, live_min,
            g.escrow_cap, ceiling, escrow
        ),
    }
}

/// Regime detector over own settled samples (ratio, delta) in
/// chronological order. Uses only the LAST 3 samples: a regime
/// flip (17 Dec 2026 ~01:00 IST: voucher delta collapsed from
/// =escrow to ~0.001 on escrow 5, twice in a row) must collapse
/// sizing after 2 contrary settles, not after a median-of-10
/// slowly turns over — the old all-samples median read ratio=1.0
/// with samples [1, 1, 0.0002, 0.00019] and would have burned
/// another full-cap escrow, and its measured delta (median of
/// all deltas incl. pre-flip 5.0s) was still 5.0. Returns
/// (median ratio of last 3, median delta of last 3 when that
/// ratio shows regime B).
pub fn regime_from_samples(samples: &[(f64, f64)]) -> (Option<f64>, Option<f64>) {
    let recent = &samples[samples.len().saturating_sub(3)..];
    if recent.is_empty() {
        return (None, None);
    }
    let mut ratios: Vec<f64> = recent.iter().map(|s| s.0).collect();
    ratios.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let median_ratio = ratios[ratios.len() / 2];
    let measured = if median_ratio < 0.9 {
        let mut deltas: Vec<f64> = recent.iter().map(|s| s.1).collect();
        deltas.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        deltas.get(deltas.len() / 2).copied()
    } else {
        None
    };
    (Some(median_ratio), measured)
}

pub fn session_duration(g: &Guards, offer_duration: Option<f64>) -> u32 {
    let d = offer_duration.map(|v| v as i64).unwrap_or(1200);
    d.clamp(g.duration_min as i64, g.duration_max as i64) as u32
}

/// Attempt accounting with UTC-day rollover. State files keep the master's
/// names: last_spend_date / spend_count_today.
#[derive(Debug, Clone, PartialEq)]
pub struct Attempts {
    pub date: String,
    pub count: u32,
}
impl Attempts {
    pub fn today(stored_date: &str, stored_count: &str, today: &str) -> Attempts {
        if stored_date == today {
            Attempts {
                date: today.to_string(),
                count: stored_count.trim().parse().unwrap_or(0),
            }
        } else {
            Attempts {
                date: today.to_string(),
                count: 0,
            }
        }
    }
    pub fn exhausted(&self, g: &Guards) -> bool {
        self.count >= g.max_attempts_per_day
    }
}

/// 16 Dec optimisation constants (audit: catalog settle 2/27 vs
/// signed-offer 23/30; breakeven settle 52% at 100x escrow5 vs 26%
/// at 42x). Not env-tunable: guard changes need explicit approval.
pub const CATALOG_MAX_MULT: f64 = 60.0; // catalog free below this
pub const CATALOG_HIGH_MULT_DAILY_BUDGET: u32 = 2; // catalog attempts/day above it
pub const FORCE_MAX_MULT: f64 = 60.0; // live-pick force disabled above this
pub const HIGH_MULT_THRESHOLD: f64 = 85.0;
pub const HIGH_MULT_ATTEMPT_BUDGET: u32 = 200; // #108 user order 20 Dec: max sessions/day, 0.64/day rejected; cap200 binds
pub const RECLAIM_DEFER_MULT: f64 = 70.0;
pub const RECLAIM_DEFER_MIN_BALANCE: f64 = 15.0;
pub const RECLAIM_DEFER_MAX_AGE_SECS: i64 = 12 * 3600;
pub const MINER_DEMOTE_COOLDOWN_SECS: i64 = 2 * 3600;
/// Never-ack miner (17 Dec): ACK_TIMEOUT / FORCE_OPEN_EXPIRED, or a
/// channel stuck PendingAck >=15 min, means the miner never accepted
/// — persistent 6h cooldown (cooled_miners.json survives restarts),
/// on top of blacklist/demotion. Force path stays <=60x (above).
pub const NEVER_ACK_COOLDOWN_MINS: f64 = 360.0;
pub const PENDING_ACK_STALE_SECS: i64 = 15 * 60;
pub fn is_never_ack_error(error_class: &str) -> bool {
    matches!(error_class, "ack_timeout" | "force_open_expired")
}
/// Slow-reply blacklist exemption (17 Dec, SDK 0.18.0 text turn up to
/// 255s): a miner that engaged for >60s is not counted as a blacklist/
/// demotion failure for slowness alone. Never-ack still counts (and
/// cools 6h); fast failures still count. Regime breaker unchanged.
pub fn counts_toward_blacklist(duration_secs: i64, error_class: &str) -> bool {
    is_never_ack_error(error_class)
        || matches!(error_class, "toploc_evidence_missing" | "coop_close_stalled" | "ack_401" | "broken_da" | "signer" | "unclosed")
        || duration_secs <= 60
}

/// #117 granular persisted bans (sipalingnode ideas,
/// reimplemented): unclosed 60m, broken-DA 120m, signer 30m.
/// Miner minutes only; domain cooling keeps existing rules.
/// Verified>=4 unsettled still cools miner+provider 24h
/// (#114, stronger) — engine checks that first, so these
/// bans bind the verified<4 / specific-class residue that
/// previously got the generic miner_cool_mins.
pub fn granular_ban_mins(error_class: &str) -> Option<f64> {
    match error_class {
        "broken_da" => Some(120.0),
        "coop_close_stalled" | "toploc_evidence_missing" | "unclosed" => Some(60.0),
        "signer" | "ack_401" => Some(30.0),
        // #125 finalized dispatch failure (e.g. OfferNonceUsed
        // race): miner cool 10m, not generic 120m — the offer
        // was consumed by the pile-in, miner may serve next.
        "dispatch_nonce_used" | "dispatch_failed" => Some(10.0),
        _ => None,
    }
}

/// #117 backlog/recency miner gate (sipalingnode ideas,
/// reimplemented) over flopscan recentSessions, on top of
/// the #114 evidence gate (rel>=0.55/settled>=500/cap>=100k).
/// Definitions (indexer rows, newest first after sort):
/// freshOpen = open/PendingAck rows updated within 2h in the
/// last 50; settled = settled rows in last 50; settled15 =
/// settled among newest 15. Pass: freshOpen<=21 AND
/// settled>=freshOpen-4 AND settled15>=1 AND settled/total
/// >=32% in last 50. None = insufficient data (<15 rows or
/// API down): fail-open, ranked between pass and fail, never
/// a hard block on missing data (#94 lesson). Engine drops
/// fail only when >=3 pass (soft fallback, thin supply).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BacklogStats {
    pub fresh_open: usize,
    pub settled: usize,
    pub settled15: usize,
    pub total: usize,
    pub pass: bool,
}
pub fn backlog_stats(r: Option<&Value>, now_ms: i64) -> Option<BacklogStats> {
    let r = r?;
    if !r.is_object() || r.get("error").is_some() {
        return None;
    }
    let mut sess = r
        .get("work")
        .and_then(|w| w.get("recentSessions"))
        .or_else(|| r.get("recentSessions"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if sess.len() < 15 {
        return None;
    }
    let ts = |x: &Value| -> f64 {
        let v = x.get("updatedAt").and_then(crate::util::json_f64)
            .or_else(|| x.get("timestamp").and_then(crate::util::json_f64))
            .unwrap_or(0.0);
        if v > 0.0 && v < 1e12 { v * 1000.0 } else { v }
    };
    sess.sort_by(|a, b| ts(b).partial_cmp(&ts(a)).unwrap_or(std::cmp::Ordering::Equal));
    sess.truncate(50);
    let status = |x: &Value| x.get("status").and_then(|v| v.as_str()).unwrap_or("").to_lowercase();
    let now = now_ms as f64;
    let fresh_open = sess.iter().filter(|x| {
        matches!(status(x).as_str(), "open" | "pendingack" | "pending_ack")
            && ts(x) > 0.0 && now - ts(x) <= 2.0 * 3600e3
    }).count();
    let settled = sess.iter().filter(|x| status(x) == "settled").count();
    let settled15 = sess.iter().take(15).filter(|x| status(x) == "settled").count();
    let total = sess.len();
    let pass = fresh_open <= 21
        && settled + 4 >= fresh_open
        && settled15 >= 1
        && (settled as f64 / total as f64) >= 0.32;
    Some(BacklogStats { fresh_open, settled, settled15, total, pass })
}
/// Ranking tier: 0 pass, 1 unknown (fail-open), 2 fail.
pub fn backlog_tier(stats: Option<BacklogStats>) -> i8 {
    match stats {
        Some(st) if st.pass => 0,
        Some(_) => 2,
        None => 1,
    }
}

/// Catalog path allowed only at <=60x, or within 2 catalog
/// attempts/day above 60x. Unknown multiplier fails closed.
pub fn catalog_allowed(mult: Option<f64>, catalog_attempts_today: u32) -> bool {
    match mult {
        Some(m) if m <= CATALOG_MAX_MULT => true,
        Some(_) => catalog_attempts_today < CATALOG_HIGH_MULT_DAILY_BUDGET,
        None => false,
    }
}
/// Live-pick force disabled above 60x (0/3 audit, busy-miner picks).
pub fn force_allowed(mult: Option<f64>) -> bool {
    mult.map(|m| m <= FORCE_MAX_MULT).unwrap_or(false)
}
/// Funded high-mult probe budget: while >85x, at most 2 counted
/// attempts/day; full 24 resumes in dips. Friends/CLI never reach
/// >49x, so this binds only the funded SDK path by construction.
pub fn high_mult_budget_exhausted(mult: Option<f64>, attempts_today: u32) -> bool {
    mult.map(|m| m > HIGH_MULT_THRESHOLD).unwrap_or(false)
        && attempts_today >= HIGH_MULT_ATTEMPT_BUDGET
}
/// High-mult spacing: while mult >85x, counted attempts must be
/// >=30 min apart (last counted attempt time persisted in state).
/// At/below 85x no spacing beyond existing gates. Unknown mult:
/// no spacing claim (ceiling gate fails closed separately).
pub const HIGH_MULT_SPACING_SECS: i64 = 0; // #108 spacing removed, parallel batch is the pacing
pub fn high_mult_spacing_wait(mult: Option<f64>, last_counted_at: i64, now: i64) -> Option<i64> {
    match mult {
        Some(m) if m > HIGH_MULT_THRESHOLD && last_counted_at > 0 => {
            let wait = HIGH_MULT_SPACING_SECS - (now - last_counted_at);
            if wait > 0 { Some(wait) } else { None }
        }
        _ => None,
    }
}
/// Daily non-settled fee-loss budget (#108/#118: cap 40/day, 80% of balance/headroom above floor): pause spends once today's
/// summed fees of non-settled counted attempts reach the budget.
/// Settled attempts' fees do not count (they bought vouchers).
/// Unknown balance: budget unknown, the balance gate refuses
/// separately — never invent a budget.
///
/// Base budget (every agent): min(2.0, 25% of balance).
/// Raised budget (user-approved 18 Dec 2026, #97): cap 6.0
/// instead of 2.0 ONLY when BOTH hold at decision time:
///   - parallel proof: funded-sdk approved agent (01/06) whose
///     ladder parallel_unlocked is true (2 clean settles at
///     rung>=2; any non-clean relocks, reverting to base), and
///   - live multiplier <= 30x (unknown/non-finite mult never
///     raises — fail closed to base).
/// The 25%-of-balance ceiling still applies under the raise
/// (min(6.0, 25% balance)) so a low balance can never burn 6.
pub const FEE_LOSS_BUDGET_CAP_FLOP: f64 = 40.0; // #108 max-throughput user order
pub const FEE_LOSS_BUDGET_RAISED_CAP_FLOP: f64 = 40.0;
pub const FEE_LOSS_RAISED_MAX_MULT: f64 = 30.0;
pub const FEE_LOSS_BUDGET_BALANCE_FRAC: f64 = 0.80; // balance floor in engine is the hard stop
pub fn fee_loss_raised_active(mult: Option<f64>, parallel_proven: bool) -> bool {
    parallel_proven
        && mult
            .map(|m| m.is_finite() && m >= 0.0 && m <= FEE_LOSS_RAISED_MAX_MULT)
            .unwrap_or(false)
}
pub fn fee_loss_budget_for(
    balance: Option<f64>,
    mult: Option<f64>,
    parallel_proven: bool,
) -> Option<f64> {
    let cap = if fee_loss_raised_active(mult, parallel_proven) {
        FEE_LOSS_BUDGET_RAISED_CAP_FLOP
    } else {
        FEE_LOSS_BUDGET_CAP_FLOP
    };
    balance
        .filter(|b| b.is_finite() && *b >= 0.0)
        .map(|b| cap.min(b * FEE_LOSS_BUDGET_BALANCE_FRAC))
}
pub fn fee_loss_budget(balance: Option<f64>) -> Option<f64> {
    fee_loss_budget_for(balance, None, false)
}
pub fn fee_loss_budget_exhausted_for(
    nonsettled_fee_today: f64,
    balance: Option<f64>,
    mult: Option<f64>,
    parallel_proven: bool,
) -> bool {
    match fee_loss_budget_for(balance, mult, parallel_proven) {
        Some(budget) => nonsettled_fee_today >= budget && budget > 0.0,
        None => false,
    }
}
pub fn fee_loss_budget_exhausted(nonsettled_fee_today: f64, balance: Option<f64>) -> bool {
    fee_loss_budget_exhausted_for(nonsettled_fee_today, balance, None, false)
}
/// #118 (20 Dec 2026) shrinking-budget trap fix, funded only.
/// Old budget min(40, 80% of CURRENT balance) shrinks as fees are
/// lost, so the ledger (accumulated at a higher balance) crosses
/// it and refuses for the rest of the UTC day even with balance
/// well above the hard floor (live 20 Dec: agent-01 ledger
/// 18.409 > budget 15.678 at balance 19.597; agent-06 ledger
/// 21.170 > budget 20.689 at balance 25.861 — both idle at ~100x
/// under a keep-earning order). Funded budget is now the max of
/// the old budget and `ledger + 80% of (balance - floor)`,
/// still capped at the #108 absolute 40/day: remaining fee-loss
/// headroom is 80% of the balance above the funded floor (10),
/// so it reaches zero exactly as balance reaches the floor
/// (the engine floor hard-stop still binds first) and a grant
/// refill reopens headroom. Not unlimited: daily non-settled
/// fees can never exceed 40, and settled fees never count.
/// `floor=None` (friends/CLI/low) = old formula unchanged.
pub fn fee_loss_budget_above_floor(
    balance: Option<f64>,
    floor: Option<f64>,
    nonsettled_fee_today: f64,
    mult: Option<f64>,
    parallel_proven: bool,
) -> Option<f64> {
    let base = fee_loss_budget_for(balance, mult, parallel_proven)?;
    let (Some(b), Some(f)) = (balance, floor) else { return Some(base) };
    if !f.is_finite() || f < 0.0 || !nonsettled_fee_today.is_finite() {
        return Some(base);
    }
    let headroom_budget = FEE_LOSS_BUDGET_CAP_FLOP
        .min(nonsettled_fee_today.max(0.0) + (b - f).max(0.0) * FEE_LOSS_BUDGET_BALANCE_FRAC);
    Some(base.max(headroom_budget))
}
pub fn fee_loss_budget_exhausted_above_floor(
    nonsettled_fee_today: f64,
    balance: Option<f64>,
    floor: Option<f64>,
    mult: Option<f64>,
    parallel_proven: bool,
) -> bool {
    match fee_loss_budget_above_floor(balance, floor, nonsettled_fee_today, mult, parallel_proven) {
        Some(budget) => nonsettled_fee_today >= budget && budget > 0.0,
        None => false,
    }
}
/// Parallel batch slot cap (#96 semantics, extracted for tests):
/// stop adding slots once the already-collected siblings could
/// exhaust the budget by failing; at most one slot may cross
/// it, exactly like sequential sessions. Unknown budget never
/// blocks slot collection (balance gate refuses separately).
pub fn fee_loss_batch_full(
    nonsettled_fee_today: f64,
    collected_slots: usize,
    fee: f64,
    budget: Option<f64>,
) -> bool {
    collected_slots > 0
        && nonsettled_fee_today + collected_slots as f64 * fee
            >= budget.unwrap_or(f64::MAX)
}
/// Defer reclaim submits only when balance is ample and the
/// multiplier is high, while ANY tracked channel is young or of
/// unknown age (19 Dec 2026 fix: the old oldest-channel rule let
/// one >12h channel disable deferral for a young 1.15-escrow
/// channel, which was then timeout-reclaimed at ~100x for a 1.356
/// fee, net -0.206; unknown first_seen_utc likewise disabled it).
/// Proceeds at <=70x, when balance <15 (escrow needed), or once
/// every tracked channel is known to be >12h old.
pub fn reclaim_defer(balance: Option<f64>, mult: Option<f64>, ages_secs: &[Option<i64>]) -> bool {
    match (balance, mult) {
        (Some(b), Some(m)) if b >= RECLAIM_DEFER_MIN_BALANCE && m > RECLAIM_DEFER_MULT => {
            ages_secs
                .iter()
                .any(|age| age.map(|a| a <= RECLAIM_DEFER_MAX_AGE_SECS).unwrap_or(true))
        }
        _ => false,
    }
}
/// Extreme-multiplier reclaim deferral for below-3 wallets
/// (repo-owner report §2.2: two reclaim submits at ~0.88 each
/// burned a low wallet). Below 3.0 free, defer while the
/// multiplier is extreme (>70x) AND the estimated fee would
/// exceed 25% of the parked escrow it recovers (fee cap vs
/// recovered). Unknown parked amount at extreme mult also
/// defers below-3: never burn most of a small wallet blind.
/// At/below 70x, or when parked >> fee, reclaim proceeds under
/// the relief budget (fee <= 0.99*free, see reclaim_native).
pub fn reclaim_defer_below3(
    balance: Option<f64>,
    mult: Option<f64>,
    parked_known: Option<f64>,
) -> bool {
    match (balance, mult) {
        (Some(b), Some(m)) if b < 3.0 && m > RECLAIM_DEFER_MULT => {
            let fee_est = TIMEOUT_FEE_COEFF * m;
            match parked_known {
                Some(p) if p > 0.0 => fee_est > 0.25 * p,
                _ => true,
            }
        }
        _ => false,
    }
}
/// Busy thresholds on every path (in_progress>=5 / waiting>=10).
pub fn miner_busy(in_progress: Option<i64>, waiting: Option<i64>, g: &Guards) -> bool {
    in_progress.map(|v| v >= g.live_pick_max_in_progress).unwrap_or(false)
        || waiting.map(|v| v >= g.live_pick_max_waiting).unwrap_or(false)
}

/// 3 consecutive non-settles -> 60-min regime-breaker pause.
/// Unknown (incl wrapper-timeout with channel) counts: audit showed
/// agent-01 burning 17 attempts because Unknown never tripped the
/// old proven-failure pause. Preopen (proven no channel/no spend)
/// still does not count. After a pause, one probe attempt is
/// allowed; a non-settling probe re-pauses for another 60 min.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Settled,
    Failed,
    Unknown,
    Preopen, // fee_ceiling/discovery_503/no_live_offer/nonce_used, no channel
}
#[derive(Debug, Clone, PartialEq)]
pub struct FailTracker {
    pub consec: u32,
    /// #125 costly streak: non-settles that opened a channel or
    /// debited balance. 2 costly in a row pause (Kriptolia
    /// costly-vs-free breaker); free/preopen never count here
    /// and the total limit (3) is unchanged.
    pub consec_costly: u32,
    pub paused_until: i64,
    pub probe_pending: bool,
}
impl FailTracker {
    pub fn note(&mut self, g: &Guards, outcome: Outcome, now: i64) -> bool {
        self.note_costly(g, outcome, false, now)
    }
    /// #125: costly = channel opened / balance debited without
    /// settling. Two costly non-settles in a row pause even if
    /// the total streak is only 2 (agent-06 22 Dec: parallel
    /// costly Unknowns burned ~13 FLOP before the 3-streak).
    pub fn note_costly(&mut self, g: &Guards, outcome: Outcome, costly: bool, now: i64) -> bool {
        match outcome {
            Outcome::Settled => {
                self.consec = 0;
                self.consec_costly = 0;
                self.probe_pending = false;
                false
            }
            Outcome::Failed | Outcome::Unknown => {
                if self.probe_pending {
                    self.paused_until = now + g.consec_fail_pause_secs;
                    self.consec = 0;
                    self.consec_costly = 0;
                    return true;
                }
                self.consec += 1;
                if costly { self.consec_costly += 1; }
                if self.consec_costly >= 2 || self.consec >= g.consec_fail_limit {
                    self.paused_until = now + g.consec_fail_pause_secs;
                    self.consec = 0;
                    self.consec_costly = 0;
                    self.probe_pending = true;
                    return true;
                }
                false
            }
            Outcome::Preopen => false,
        }
    }
    pub fn paused(&self, now: i64) -> bool {
        now < self.paused_until
    }
    /// Fee-aware pause (repo-owner report §4.6): a consecutive-
    /// failure pause must not sleep through a fee dip — the dip
    /// is exactly the cheap window the pause was waiting for.
    /// When the fresh fee is at/below the dip threshold, clear
    /// the pause (and probe state) so this cycle may spend.
    /// Returns true when a live pause was cleared.
    pub fn clear_pause_on_dip(&mut self, fee: Option<f64>, now: i64) -> bool {
        if self.paused(now)
            && fee.map(|f| f.is_finite() && f > 0.0 && f <= crate::fee::DIP_FEE).unwrap_or(false)
        {
            self.paused_until = 0;
            self.consec = 0;
            self.consec_costly = 0;
            self.probe_pending = false;
            true
        } else {
            false
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MinerOutcome {
    pub settled: u32,
    pub failed: u32,
    pub last: String,
    pub last_utc: String,
    /// Stage-separated failures (ugoz, MISTAKES #93): open /
    /// turn / settle counted separately; a settle-stage failure
    /// (verified work, miner evidence/close duty) is weighted
    /// heavier than an open-stage refusal.
    pub open_failed: u32,
    pub turn_failed: u32,
    pub settle_failed: u32,
    /// Last failure stage + epoch (#98 fleet-shared learning):
    /// a turn/settle-stage failure by ANY fleet agent cools
    /// the miner fleet-wide for 2h. Backtest on 234 records:
    /// re-picks within 2h of a fleet failure settled 1 vs
    /// failed 4; at 6h it was mixed (10 vs 7), so 2h only.
    pub last_stage: String,
    pub last_fail_epoch: i64,
    /// #111 per-miner turn latency EMA (ms) from own settled/
    /// verified sessions; fast miners settle big rungs, slow
    /// miners timeout (33s vs 160s/turn evidence).
    pub latency_ema_ms: f64,
    pub latency_samples: u32,
}
pub fn parse_miner_outcomes(v: &Value) -> BTreeMap<String, MinerOutcome> {
    let mut out = BTreeMap::new();
    if let Some(obj) = v.as_object() {
        for (k, e) in obj {
            out.insert(
                k.clone(),
                MinerOutcome {
                    settled: e.get("settled").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
                    failed: e.get("failed").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
                    last: e
                        .get("last")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string(),
                    last_utc: e
                        .get("last_utc")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string(),
                    open_failed: e.get("open_failed").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
                    turn_failed: e.get("turn_failed").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
                    settle_failed: e.get("settle_failed").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
                    last_stage: e
                        .get("last_stage")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string(),
                    last_fail_epoch: e
                        .get("last_fail_epoch")
                        .and_then(|x| x.as_i64())
                        .unwrap_or(0),
                    latency_ema_ms: e.get("latency_ema_ms").and_then(|x| x.as_f64()).unwrap_or(0.0),
                    latency_samples: e.get("latency_samples").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
                },
            );
        }
    }
    out
}
/// Blacklist: >=3 fails, 0 settled, last failure <24h ago.
pub fn miner_blacklisted(g: &Guards, e: Option<&MinerOutcome>, now: i64) -> bool {
    match e {
        Some(e) if e.failed >= g.blacklist_min_fails && e.settled == 0 && !e.last_utc.is_empty() => {
            parse_iso(&e.last_utc)
                .map(|t| now - t < g.blacklist_window_secs)
                .unwrap_or(false)
        }
        _ => false,
    }
}
/// Failure stage (ugoz stage-separated blacklist, #93):
/// settle = verified turns served but not settled, or explicit
/// TOPLOC/close-stall classes (miner evidence duty); open =
/// never-ack / preopen / discovery classes; turn = channel
/// opened, no verified turn. Unknown classes with a channel
/// are turn-stage; without, open-stage.
pub fn failure_stage(error_class: &str, verified_turns: f64, channel: &str) -> &'static str {
    if matches!(error_class, "toploc_evidence_missing" | "coop_close_stalled")
        || verified_turns > 0.0
    {
        "settle"
    } else if is_never_ack_error(error_class)
        || matches!(
            error_class,
            "discovery_503" | "no_live_offer" | "fee_ceiling" | "nonce_used"
        )
        || error_class.starts_with("preflight_")
        || channel.is_empty()
    {
        "open"
    } else {
        "turn"
    }
}
/// Stage blacklist (#93): 0 settled in 24h and (settle>=2 or
/// open>=3 or turn>=3). Settle-stage threshold is lower: the
/// miner took verified work and did not close it. Backtest on
/// 127 records: would have blocked 0 later picks (miners rarely
/// repeat) — guardrail, not a proven saver.
pub fn miner_stage_blacklisted(e: Option<&MinerOutcome>, now: i64) -> bool {
    match e {
        Some(e) if e.settled == 0 && !e.last_utc.is_empty() => {
            (e.settle_failed >= 2 || e.open_failed >= 3 || e.turn_failed >= 3)
                && parse_iso(&e.last_utc)
                    .map(|t| now - t < 86_400)
                    .unwrap_or(false)
        }
        _ => false,
    }
}
/// Server-neighbour key (Kriptolia, #93): endpoint registrable
/// domain, so edge-07/edge-54.tensormesh.app share a key (same
/// operator fleet; backtest: 8 same-domain picks <6h after a
/// hard failure, 0 settled). Shared-suffix hosts (sslip.io,
/// nip.io, surf.computer) keep the full host — the suffix is
/// not an operator. Empty when unparseable.
pub fn endpoint_domain(endpoint: &str) -> String {
    let host = endpoint
        .trim()
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .split(['/', ':', '?', '#'])
        .next()
        .unwrap_or("")
        .to_lowercase();
    if host.is_empty() || !host.contains('.') {
        return String::new();
    }
    // #111 per-host cooling, never provider-wide: registrable-
    // domain key cooled whole fleets (tensormesh/flopmesh/sslip
    // neighbours are distinct miners; one bad host must not
    // block supply). Miner registry still stops same-miner.
    host
}
/// #112 provider fleet key: drop a leading instance label
/// (m36/s5/m61) so gpu_busy capacity signals and parallel-slot
/// exclusion act per provider fleet, not per host. Live 20 Dec:
/// 4 gpu_busy after open, all *.flop.outcrop.vc siblings in one
/// parallel-6 batch — per-host keys let the batch herd one busy
/// provider. Non-instance hosts unchanged.
pub fn provider_domain(endpoint: &str) -> String {
    let host = endpoint_domain(endpoint);
    let mut parts = host.splitn(2, '.');
    let first = parts.next().unwrap_or("");
    let rest = parts.next().unwrap_or("");
    let instance = !rest.is_empty()
        && first.len() <= 4
        && first.chars().next().map(|c| c.is_ascii_alphabetic()).unwrap_or(false)
        && first.chars().skip(1).all(|c| c.is_ascii_digit())
        && first.chars().any(|c| c.is_ascii_digit());
    if instance { return rest.to_string(); }
    // #116: flop-mining-9.thefmdev.com style fleets — first
    // label ends -<digits>; strip the instance suffix so
    // parallel slots + provider cooling act per fleet. Live
    // 20 Dec bare batch herded 4 thefmdev miners, all died
    // turn 3-5 fetch-failed.
    if !rest.is_empty() {
        if let Some((stem, num)) = first.rsplit_once('-') {
            if !stem.is_empty() && !num.is_empty()
                && num.chars().all(|c| c.is_ascii_digit()) {
                return format!("{}.{}", stem, rest);
            }
        }
    }
    host
}
/// Own-history demotion (16 Dec opt): settle rate <50% after 2+
/// own tries cools the miner 2h from its last own outcome. The
/// 24h blacklist (>=3 fails, 0 settled) still applies on top.
pub fn miner_demoted(e: Option<&MinerOutcome>, now: i64) -> bool {
    match e {
        Some(e) => {
            let tries = e.settled + e.failed;
            tries >= 2
                && e.settled * 2 < tries
                && parse_iso(&e.last_utc)
                    .map(|t| now - t < MINER_DEMOTE_COOLDOWN_SECS)
                    .unwrap_or(false)
        }
        None => false,
    }
}
/// Own-history preference tier: 0 proven (>=50% own settle rate,
/// at least one settle), 1 unknown, 2 demoted-quality (<50%, 2+).
pub fn miner_history_tier(e: Option<&MinerOutcome>) -> u8 {
    match e {
        Some(e) if e.settled >= 1 && e.settled >= e.failed => 0,
        Some(e) if e.settled + e.failed >= 2 && e.settled * 2 < e.settled + e.failed => 2,
        _ => 1,
    }
}
/// Fleet recent hard failure (#98): last outcome was a
/// turn/settle-stage failure <2h ago (any agent — outcomes
/// are fleet-shared now). Open-stage failures (never-ack /
/// discovery) keep their own cooldown paths and do not
/// trigger this; a later settle clears it via `last`.
pub fn miner_recent_hard_fail(e: Option<&MinerOutcome>, now: i64) -> bool {
    match e {
        Some(e) => {
            e.last == "failed"
                && matches!(e.last_stage.as_str(), "turn" | "settle")
                && e.last_fail_epoch > 0
                && now - e.last_fail_epoch < 7_200
        }
        None => false,
    }
}
pub fn miner_cooled(cooled: &BTreeMap<String, f64>, miner: &str, now: i64) -> bool {
    cooled.get(miner).map(|until| *until > now as f64).unwrap_or(false)
}
pub fn parse_cooled(v: &Value) -> BTreeMap<String, f64> {
    let mut out = BTreeMap::new();
    if let Some(obj) = v.as_object() {
        for (k, val) in obj {
            if let Some(n) = crate::util::json_f64(val) {
                out.insert(k.clone(), n);
            }
        }
    }
    out
}

/// Flopscan miner gate (miner_gate_ok): 1 ok / 0 hard skip / 2 soft skip.
/// Fail-open when the API read itself failed (None) — probe+live-offer
/// still gate. Capacity: calibrated headroom cap-reserved >=6000 G_n/s
/// only when both cap and reserved are present (fail-open no data).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MinerGate {
    Ok,
    HardSkip,
    SoftSkip,
    NeverAck, // PendingAck >=15min in recent sessions: cool 6h
}
/// Live capacity read from the flopscan miner JSON (Kriptolia
/// capacity re-read + ugoz calibration cap>0, #93). Per-session
/// cap rate is the pallet snapshotCap rate seen on recent
/// sessions (miner cap / concurrency slots: sampled divisors
/// 16/32/64); settleable Gn = rate x elapsed blocks at close.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Capacity {
    pub miner_cap: f64,
    pub session_cap_rate: f64,
    pub zero_cap_share: f64,
    pub recent: usize,
    pub open_count: usize,
    pub paid_share_2h: f64,
    pub committed: f64,
    pub in_flight: f64,
}
pub fn capacity_of(r: &Value, now_ms: i64) -> Capacity {
    let cal = r.get("calibration").cloned().unwrap_or(Value::Null);
    let miner_cap = cal
        .get("capGflopsPerSec")
        .and_then(crate::util::json_f64)
        .or_else(|| cal.get("gnMax").and_then(crate::util::json_f64))
        .unwrap_or(0.0);
    let sess = r
        .get("work")
        .and_then(|w| w.get("recentSessions"))
        .or_else(|| r.get("recentSessions"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut rates: Vec<f64> = sess
        .iter()
        .filter_map(|x| x.get("capGflopsPerSec").and_then(crate::util::json_f64))
        .collect();
    let zero = rates.iter().filter(|v| **v <= 0.0).count();
    let zero_cap_share = if rates.is_empty() { 0.0 } else { zero as f64 / rates.len() as f64 };
    rates.retain(|v| *v > 0.0);
    rates.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let session_cap_rate = rates.get(rates.len() / 2).copied().unwrap_or(0.0);
    let ts = |x: &Value| -> f64 {
        let v = x.get("updatedAt").and_then(crate::util::json_f64).unwrap_or(0.0);
        if v > 0.0 && v < 1e12 { v * 1000.0 } else { v }
    };
    let open_count = sess
        .iter()
        .filter(|x| matches!(x.get("status").and_then(|v| v.as_str()).unwrap_or("").to_lowercase().as_str(), "open" | "pendingack" | "pending_ack"))
        .count();
    let recent2h: Vec<&Value> = sess.iter().filter(|x| ts(x) > 0.0 && now_ms as f64 - ts(x) < 2.0 * 3600e3).collect();
    let paid = recent2h.iter().filter(|x| x.get("paymentStatus").and_then(|v| v.as_str()) == Some("PAID")).count();
    Capacity {
        miner_cap,
        session_cap_rate,
        zero_cap_share,
        recent: sess.len(),
        open_count,
        paid_share_2h: if recent2h.is_empty() { 1.0 } else { paid as f64 / recent2h.len() as f64 },
        committed: r.get("work").and_then(|w| w.get("committed")).and_then(crate::util::json_f64).unwrap_or(0.0),
        in_flight: r.get("work").and_then(|w| w.get("inFlight")).and_then(crate::util::json_f64).unwrap_or(0.0),
    }
}
/// Zero-capacity / overbooked / swamped gate (#93). Only fires
/// on present data; a failed API read stays fail-open upstream.
/// - calibration present but cap==0 (ugoz #3947): never settles.
/// - >=50% of recent sessions snapshotCap==0: zero-capacity.
/// - swamped: >=40 of last 50 still open and <15% paid in 2h.
/// - overbooked: committed x session rate > 1.5x miner cap.
pub fn capacity_blocked(c: &Capacity, calibration_present: bool) -> Option<&'static str> {
    if calibration_present && c.miner_cap <= 0.0 {
        return Some("calibration cap=0");
    }
    if c.recent >= 10 && c.zero_cap_share >= 0.5 {
        return Some("zero-capacity sessions >=50%");
    }
    if c.open_count >= 40 && c.paid_share_2h < 0.15 {
        return Some("swamped: open>=40 paid2h<15%");
    }
    if c.committed > 0.0 && c.session_cap_rate > 0.0 && c.miner_cap > 0.0
        && c.committed * c.session_cap_rate > 1.5 * c.miner_cap
    {
        return Some("overbooked: committed x rate > 1.5x cap");
    }
    None
}
/// Expected Gn per turn by model/context (measured: 14B@16k
/// settled canary 262k/turn; AirdropKor 32B = 2.42x Gn/token).
pub fn gn_per_turn_est(model_slug: &str, context_tokens: usize) -> f64 {
    let params = model_params_b(model_slug).unwrap_or(14.0);
    let factor = if params >= 30.0 { 2.42 } else { params / 14.0 };
    // #103: full-context 14B measured 1.245M Gn/turn @37.8k
    // prompt (19 Dec proof), ~1.31M @39.8k; the linear formula
    // gave 750k and over-admitted turns vs the cap ceiling.
    if params < 30.0 && context_tokens >= 36_000 {
        return 1_300_000.0 * (params / 14.0);
    }
    300_000.0 * factor * (context_tokens as f64 / 16_000.0).max(0.5)
}
/// Settle-rate-aware turn cap (Kriptolia pallet cap, #93):
/// expected Gn must fit cap_rate x (duration-900) blocks, the
/// bridge settleable ceiling (#110: bridge reserves 900s close;
/// duration-300 over-admitted turns that hit cap_ceiling).
/// Returns None when rate unknown (no sizing change), else the
/// max turns that can settle; caller skips when <2. The
/// stricter cap_rate x 240 variant bound 50/57 historical
/// wanted-turn picks (proxy) — too strict as a gate, kept as
/// the logged quick-settle preference number only.
pub fn settleable_turn_cap(session_cap_rate: f64, duration_secs: i64, model_slug: &str, context_tokens: usize) -> Option<usize> {
    if session_cap_rate <= 0.0 || duration_secs <= 900 {
        return None;
    }
    let settleable = session_cap_rate * (duration_secs - 900) as f64;
    Some((settleable / gn_per_turn_est(model_slug, context_tokens)).floor() as usize)
}
pub fn miner_gate(g: &Guards, r: Option<&Value>, now_ms: i64) -> MinerGate {
    let r = match r {
        None => return MinerGate::Ok,
        Some(r) if !r.is_object() || r.get("error").is_some() => return MinerGate::Ok,
        Some(r) => r,
    };
    if r.get("blacklisted").and_then(|v| v.as_bool()) == Some(true)
        || r.get("isActive").and_then(|v| v.as_bool()) == Some(false)
        || r.get("availability").and_then(|v| v.as_str()) == Some("unavailable")
    {
        return MinerGate::HardSkip;
    }
    let sess = r
        .get("work")
        .and_then(|w| w.get("recentSessions"))
        .or_else(|| r.get("recentSessions"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let ts = |x: &Value| -> f64 {
        let v = x
            .get("updatedAt")
            .and_then(crate::util::json_f64)
            .or_else(|| x.get("timestamp").and_then(crate::util::json_f64))
            .unwrap_or(0.0);
        if v > 0.0 && v < 1e12 {
            v * 1000.0
        } else {
            v
        }
    };
    let esc = |x: &Value| -> f64 {
        let v = x.get("escrow").and_then(crate::util::json_f64).unwrap_or(0.0);
        if v > 10_000.0 {
            v / 1e18
        } else {
            v
        }
    };
    let now = now_ms as f64;
    // #99 audit: recent finished-channel floor. A miner with
    // >=20 finished, shrunk settle rate <0.20 and no PAID in
    // 6h is provably dead right now (live: 0/25, 4/31 passed
    // every old gate because timeouts were >2h old). Soft skip.
    {
        let mut finished = 0f64; let mut settled_n = 0f64; let mut last_paid = 0f64;
        for x in &sess {
            let stt = x.get("status").and_then(|v| v.as_str()).unwrap_or("");
            let pay = x.get("paymentStatus").and_then(|v| v.as_str()).unwrap_or("");
            if stt == "settled" || stt == "timedout" { finished += 1.0; }
            if stt == "settled" { settled_n += 1.0; }
            if pay == "PAID" { last_paid = last_paid.max(ts(x)); }
        }
        let shrunk = (settled_n + 2.0) / (finished + 4.0);
        if finished >= 20.0 && shrunk < 0.20 && now - last_paid > 6.0 * 3600_000.0 {
            return MinerGate::SoftSkip;
        }
    }
    let paid: Vec<&Value> = sess
        .iter()
        .filter(|x| {
            x.get("paymentStatus").and_then(|v| v.as_str()) == Some("PAID")
                && now - ts(x) < 2.0 * 3600e3
        })
        .collect();
    let min_paid = paid.iter().map(|x| esc(x)).fold(None::<f64>, |a, b| {
        Some(a.map(|a: f64| a.min(b)).unwrap_or(b))
    });
    let refunded = sess
        .iter()
        .filter(|x| {
            x.get("paymentStatus").and_then(|v| v.as_str()) == Some("REFUNDED")
                && now - ts(x) < 2.0 * 3600e3
                && min_paid.map(|m| esc(x) >= m).unwrap_or(true)
        })
        .count();
    if refunded > 0 && refunded >= paid.len() {
        return MinerGate::SoftSkip;
    }
    let open_sess: Vec<&Value> = sess
        .iter()
        .filter(|x| {
            matches!(
                x.get("status")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_lowercase()
                    .as_str(),
                "open" | "pendingack" | "pending_ack"
            )
        })
        .collect();
    // Never-ack: a PendingAck session untouched >=15 min (updatedAt
    // is the last state change the indexer saw) = miner never
    // accepted. Unknown/zero timestamps never trigger this.
    let stale_ack = sess.iter().any(|x| {
        matches!(
            x.get("status").and_then(|v| v.as_str()).unwrap_or("").to_lowercase().as_str(),
            "pendingack" | "pending_ack"
        ) && ts(x) > 0.0
            && now - ts(x) >= PENDING_ACK_STALE_SECS as f64 * 1000.0
    });
    if stale_ack {
        return MinerGate::NeverAck;
    }
    if open_sess.len() >= 50 {
        return MinerGate::SoftSkip;
    }
    let cal = r.get("calibration").cloned().unwrap_or(Value::Null);
    let cap = cal
        .get("capGflopsPerSec")
        .and_then(crate::util::json_f64)
        .or_else(|| cal.get("gnMax").and_then(crate::util::json_f64))
        .unwrap_or(0.0);
    if cap > 0.0 {
        let reserved: f64 = open_sess
            .iter()
            .map(|x| {
                x.get("capGflopsPerSec")
                    .and_then(crate::util::json_f64)
                    .or_else(|| x.get("reservedGflopsPerSec").and_then(crate::util::json_f64))
                    .unwrap_or(0.0)
            })
            .sum();
        if reserved > 0.0 && cap - reserved < g.capacity_free_min_gn {
            return MinerGate::SoftSkip;
        }
    }
    // #93 capacity gates (zero-cap / swamped / overbooked /
    // calibration cap=0) on the same flopscan read.
    let cap_read = capacity_of(r, now_ms);
    if capacity_blocked(&cap_read, r.get("calibration").is_some()).is_some() {
        return MinerGate::SoftSkip;
    }
    MinerGate::Ok
}

/// Probe /session/info-proof response validation (ready, genesis, model).
pub fn probe_ok(resp: Option<&Value>, expected_model: &str) -> bool {
    let d = match resp {
        Some(d) if d.is_object() => d,
        _ => return false,
    };
    if d.get("ready").and_then(|v| v.as_bool()) != Some(true) {
        return false;
    }
    let genesis = d
        .get("genesisHash")
        .or_else(|| d.get("genesis_hash"))
        .or_else(|| d.get("genesis"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_lowercase();
    let genesis = genesis.strip_prefix("0x").unwrap_or(&genesis);
    if !genesis.is_empty()
        && genesis != "918abd58fb16306b30ef3886514cfaebffecb4de43e82b6f8ec4795c43cfd800"
    {
        return false;
    }
    let model = d
        .get("model")
        .or_else(|| d.get("modelSlug"))
        .or_else(|| d.get("model_slug"))
        .or_else(|| d.get("slug"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_lowercase();
    let expected = expected_model.to_lowercase();
    if !expected.is_empty() && !model.is_empty() && !model.contains(&expected) && !expected.contains(&model) {
        return false;
    }
    true
}

pub const PROMPT_POOL: [&str; 18] = [
    "Write a structured analysis of about 1,300 words on state-channel settlement and off-chain payment channels in decentralized inference networks. Use numbered sections covering: commitment schemes, HTLC/voucher metering, dispute windows, finality vs throughput, griefing vectors, mitigations. Include one comparison table and end with a prioritized checklist of concrete recommendations. Be specific and quantitative where possible; no generic filler.",
    "Write a structured analysis of about 1,300 words on verifiable compute and deterministic inference metering in peer-to-peer GPU networks. Use numbered sections covering: token accounting, attestation vs optimistic verification, latency overhead, Sybil defenses, fee markets. Include one comparison table and end with a prioritized checklist of concrete recommendations. Be specific and quantitative where possible; no generic filler.",
    "Write a structured analysis of about 1,300 words on mesh routing, NAT traversal and congestion control for AI inference workloads. Use numbered sections covering: DHT/gossip discovery, relay economics, backpressure, tail latency, fault-tolerant failover. Include one comparison table and end with a prioritized checklist of concrete recommendations. Be specific and quantitative where possible; no generic filler.",
    "Write a structured analysis of about 1,300 words on database index design for time-series workloads at scale. Use numbered sections covering: B-tree vs LSM trade-offs, compaction, write amplification, query planning, caching layers. Include one comparison table and end with a prioritized checklist of concrete recommendations. Be specific and quantitative where possible; no generic filler.",
    "Write a structured analysis of about 1,300 words on incident response for a distributed system with cascading failures. Use numbered sections covering: detection, blast-radius control, rollback strategy, communication, postmortem structure. Include one comparison table and end with a prioritized checklist of concrete recommendations. Be specific and quantitative where possible; no generic filler.",
    "Write a structured analysis of about 1,300 words on compiler optimization passes for a small language. Use numbered sections covering: IR design, constant folding, dead-code elimination, register allocation, correctness proofs. Include one comparison table and end with a prioritized checklist of concrete recommendations. Be specific and quantitative where possible; no generic filler.",
    "Write a structured analysis of about 1,300 words on threat modeling for a self-hosted home server. Use numbered sections covering: attack surface, authentication, network segmentation, backups, monitoring, update policy. Include one comparison table and end with a prioritized checklist of concrete recommendations. Be specific and quantitative where possible; no generic filler.",
    "Write a structured analysis of about 1,300 words on the economics of open-source infrastructure funding. Use numbered sections covering: maintainer burnout, sponsorship models, foundation governance, sustainability metrics. Include one comparison table and end with a prioritized checklist of concrete recommendations. Be specific and quantitative where possible; no generic filler.",
    "Write a structured analysis of about 1,300 words on designing a rate limiter for a public API. Use numbered sections covering: token bucket vs sliding window, distributed counters, fairness, abuse patterns, observability. Include one comparison table and end with a prioritized checklist of concrete recommendations. Be specific and quantitative where possible; no generic filler.",
    "Write a structured analysis of about 1,300 words on migrating a monolith to modular services without downtime. Use numbered sections covering: strangler pattern, data ownership, contract testing, deployment sequencing, rollback. Include one comparison table and end with a prioritized checklist of concrete recommendations. Be specific and quantitative where possible; no generic filler.",
    "Write a structured analysis of about 1,300 words on how vaccines train the immune system. Use numbered sections covering: antigen presentation, memory cells, herd effects, adjuvants, waning immunity. Include one comparison table and end with a prioritized checklist of concrete recommendations. Be specific and quantitative where possible; no generic filler.",
    "Write a structured analysis of about 1,300 words on the history and engineering of suspension bridges. Use numbered sections covering: load paths, cable materials, aerodynamics, inspection, notable failures and lessons. Include one comparison table and end with a prioritized checklist of concrete recommendations. Be specific and quantitative where possible; no generic filler.",
    "Write a structured analysis of about 1,300 words on soil health and regenerative agriculture practices. Use numbered sections covering: microbial networks, cover crops, water retention, carbon measurement, yield trade-offs. Include one comparison table and end with a prioritized checklist of concrete recommendations. Be specific and quantitative where possible; no generic filler.",
    "Write a structured analysis of about 1,300 words on designing a personal knowledge management system. Use numbered sections covering: capture, organization, retrieval, spaced repetition, tool lock-in risks. Include one comparison table and end with a prioritized checklist of concrete recommendations. Be specific and quantitative where possible; no generic filler.",
    "Write a structured analysis of about 1,300 words on the physics of ocean tides and coastal flooding. Use numbered sections covering: lunar forcing, resonance, storm surge, forecasting models, mitigation engineering. Include one comparison table and end with a prioritized checklist of concrete recommendations. Be specific and quantitative where possible; no generic filler.",
    "Write a structured analysis of about 1,300 words on evaluating a startup business model critically. Use numbered sections covering: unit economics, moats, distribution, churn, capital efficiency, failure modes. Include one comparison table and end with a prioritized checklist of concrete recommendations. Be specific and quantitative where possible; no generic filler.",
    "Write a structured analysis of about 1,300 words on accessibility engineering for web applications. Use numbered sections covering: semantic HTML, keyboard navigation, screen readers, contrast, testing workflows. Include one comparison table and end with a prioritized checklist of concrete recommendations. Be specific and quantitative where possible; no generic filler.",
    "Write a structured analysis of about 1,300 words on how GPS positioning actually works. Use numbered sections covering: trilateration, clock errors, atmospheric delay, multipath, augmentation systems. Include one comparison table and end with a prioritized checklist of concrete recommendations. Be specific and quantitative where possible; no generic filler.",
];

#[cfg(test)]
mod tests {
    use super::*;
    fn g() -> Guards {
        Guards::default()
    }
    #[test]
    fn reserve_bootstrap() {
        assert_eq!(effective_reserve(&g(), Some(0.85)), 0.05);
        assert_eq!(effective_reserve(&g(), Some(2.99)), 0.05);
        assert_eq!(effective_reserve(&g(), Some(3.0)), 1.2);
        assert_eq!(effective_reserve(&g(), Some(41.91)), 1.2);
    }
    #[test]
    fn fee_gates() {
        assert!(fee_too_high(&g(), 0.5, Some(0.26))); // ratio
        assert!(!fee_too_high(&g(), 0.5, Some(0.25)));
        assert!(fee_too_high(&g(), 2.5, Some(1.01))); // cap
        assert!(!fee_too_high(&g(), 2.5, Some(1.0)));
        assert!(fee_too_high(&g(), 2.5, None));
        assert!(fee_too_high(&g(), 0.0, Some(0.1)));
        assert!(ceiling_refuse(&g(), Some(49.0)));
        assert!(ceiling_refuse(&g(), Some(62.0)));
        assert!(!ceiling_refuse(&g(), Some(48.99)));
        // fail-closed: missing/stale multiplier refuses (race fix)
        assert!(ceiling_refuse(&g(), None));
        assert!(ceiling_refuse_path(&g(), None, true));
        // SDK path default: 85x, exactly 85 allowed, above refused
        assert!(!ceiling_refuse_path(&g(), Some(49.0), true));
        assert!(!ceiling_refuse_path(&g(), Some(85.0), true));
        assert!(ceiling_refuse_path(&g(), Some(85.01), true));
        assert!(ceiling_refuse_path(&g(), Some(99.9), true));
        // Funded SDK raise (#118): 110x/fee 1.38 ok, 111x refused;
        // CLI path unchanged at >=49x / fee 1.0 even with raised SDK caps.
        let mut raised = g();
        raised.sdk_ceiling_mult_refuse = 110.0;
        raised.sdk_fee_max = 1.38;
        assert!(!ceiling_refuse_path(&raised, Some(110.0), true), "exactly 110x allowed");
        assert!(ceiling_refuse_path(&raised, Some(110.01), true), "above 110x skip, zero burn");
        assert!(ceiling_refuse_path(&raised, Some(111.0), true));
        assert!(ceiling_refuse_path(&raised, Some(49.0), false), "cli unchanged");
        assert!(!ceiling_refuse_path(&raised, Some(48.99), false));
        let mut sdk_fee = raised.clone();
        sdk_fee.fee_max = sdk_fee.sdk_fee_max; // agent_guards(sdk) effective
        assert!(!fee_too_high(&sdk_fee, 5.0, Some(1.32396)), "110x fee 0.012036*110 passes 1.38 gate");
        assert!(!fee_too_high(&sdk_fee, 5.0, Some(1.38)));
        assert!(fee_too_high(&sdk_fee, 5.0, Some(1.39)));
        assert!(fee_too_high(&sdk_fee, 2.5, Some(1.39)), "ratio+cap");
        assert!(fee_too_high(&raised, 5.0, Some(1.01)), "cli fee cap 1.0 unchanged");
        assert!(!fee_too_high(&raised, 5.0, Some(1.0)));
        // Reserve at 100x = timeout-scaled 1.5016 (existing formula).
        assert!((funded_reserve(&raised, 74.58, Some(100.0)) - 1.5016).abs() < 1e-9);
        // timeout-reserve awareness (funded only)
        assert_eq!(funded_reserve(&g(), 74.58, Some(49.0)), 1.2);
        assert!((funded_reserve(&g(), 74.58, Some(85.0)) - 1.27636).abs() < 1e-9);
        assert_eq!(funded_reserve(&g(), 0.85, Some(85.0)), 0.05);
        assert_eq!(funded_reserve(&g(), 74.58, None), 1.2);
    }
    #[test]
    fn escrow_sizing_partial_and_low() {
        // MISTAKES #56: balance 3.79 fee 0.44 -> target 2.15; dip fee 0.09 -> 2.5
        let rf = ratio_floor(&g(), 0.6, 0.44);
        assert!((spend_target(&g(), 3.79, 0.44, 1.2, rf, false) - 2.15).abs() < 1e-9);
        let rf = ratio_floor(&g(), 0.6, 0.09);
        assert_eq!(spend_target(&g(), 3.79, 0.09, 1.2, rf, false), 2.5);
        // unaffordable ratio floor stays at ratio floor
        let rf = ratio_floor(&g(), 0.6, 0.9);
        assert_eq!(spend_target(&g(), 2.0, 0.9, 0.05, rf, false), rf);
        // low-balance never inherits cap
        assert_eq!(spend_target(&g(), 0.85, 0.09, 0.05, 0.5, true), 0.5);
        // low prefer 0.6 when affordable: bal 0.85 fee 0.09 res 0.05 -> 0.6+0.14=0.74 ok
        assert_eq!(low_balance_desired(&g(), 0.85, 0.09, 0.05, 0.5), 0.6);
        // bal 0.70 -> prefer not affordable -> 0.5
        assert_eq!(low_balance_desired(&g(), 0.70, 0.09, 0.05, 0.5), 0.5);
        // live_min above prefer wins
        assert_eq!(low_balance_desired(&g(), 2.0, 0.09, 0.05, 0.98), 0.98);
        // #58: fee 0.27 -> escrow max(0.5, 0.54)=0.54 (old 0.25 cap refused)
        assert!((low_balance_desired(&g(), 0.90, 0.27, 0.05, 0.5) - 0.54).abs() < 1e-9);
        assert!(!low_recheck_abort(&g(), Some(0.27), 0.54, 0.90, 0.05));
        assert!(low_recheck_abort(&g(), Some(0.27), 0.5, 0.90, 0.05), "ratio still gates");
        assert!(low_recheck_abort(&g(), None, 0.54, 0.90, 0.05));
        assert!(low_recheck_abort(&g(), Some(0.32), 0.54, 0.90, 0.05), "balance-fit");
        assert!(low_balance_eligible(true, false, 0.85));
        assert!(!low_balance_eligible(true, true, 0.85));
        assert!(!low_balance_eligible(false, false, 0.85));
        assert!(!low_balance_eligible(true, false, 3.0));
        assert!(spend_covered(&g(), Some(0.85), 0.6, 0.09, 0.05, 0.5));
        assert!(!spend_covered(&g(), Some(0.85), 0.6, 0.21, 0.05, 0.5));
        assert!(!spend_covered(&g(), None, 0.6, 0.09, 0.05, 0.5));
        assert!(!spend_covered(&g(), Some(99.0), 2.51, 0.09, 1.2, 0.6));
        // Per-agent cap 5: effective only on funded SDK path.
        assert_eq!(effective_escrow_cap(5.0, true), 5.0);
        assert_eq!(effective_escrow_cap(5.0, false), 2.5);
        assert_eq!(effective_escrow_cap(2.5, true), 2.5);
        let mut g5 = g(); g5.escrow_cap = effective_escrow_cap(5.0, true);
        assert_eq!(spend_target(&g5, 74.58, 0.56, 1.2, 1.12, false), 5.0);
        assert!(spend_covered(&g5, Some(74.58), 5.0, 0.56, 1.2, 0.6));
        assert!(!spend_covered(&g5, Some(74.58), 5.01, 0.56, 1.2, 0.6));
        // Adaptive sizing: 14B identified ~15.3 saturates at cap 5;
        // 4B sizes below cap; 1.7B lower; live_min buffer; regime B
        // measured value collapses sizing; affordability binds.
        assert_eq!(model_params_b("qwen/qwen3-14b"), Some(14.0));
        assert_eq!(model_params_b("qwen/qwen3-1.7b"), Some(1.7));
        assert_eq!(model_params_b("unknown"), None);
        let s = adaptive_escrow(&g5, 74.58, 0.56, 1.28, 1.12, 0.85, "qwen/qwen3-14b", 1600.0, None, None, None);
        assert_eq!(s.escrow, 5.0);
        assert!(s.identified_value > 14.0 && s.identified_value < 17.0, "{}", s.reason);
        let s4 = adaptive_escrow(&g5, 74.58, 0.56, 1.28, 1.12, 0.85, "qwen/qwen3-4b", 1600.0, None, None, None);
        assert!(s4.escrow > 4.3 && s4.escrow < 4.7, "{}", s4.reason);
        let s17 = adaptive_escrow(&g5, 74.58, 0.56, 1.28, 1.12, 0.5, "qwen/qwen3-1.7b", 1600.0, None, None, None);
        assert!(s17.escrow > 1.7 && s17.escrow < 2.1, "{}", s17.reason);
        // CLI cap 2.5 bounds adaptive too (friends funded path)
        let sc = adaptive_escrow(&g(), 74.58, 0.56, 1.2, 1.12, 0.85, "qwen/qwen3-14b", 1600.0, None, None, None);
        assert_eq!(sc.escrow, 2.5);
        // live_min near cap: buffer cannot exceed cap, escrow = cap
        let sl = adaptive_escrow(&g5, 74.58, 0.56, 1.28, 1.12, 4.95, "qwen/qwen3-1.7b", 1600.0, None, None, None);
        assert_eq!(sl.escrow, 5.0);
        // regime B measured value 0.9 -> escrow ~0.9225 (above live_min buffer)
        let sb = adaptive_escrow(&g5, 74.58, 0.1, 1.2, 0.6, 0.5, "qwen/qwen3-14b", 1600.0, None, Some(0.36), Some(0.9));
        assert!((sb.escrow - 0.9225).abs() < 1e-9, "{}", sb.reason);
        // affordability: balance 3.79 fee 0.44 reserve 1.2 -> ceiling 2.15
        let sa = adaptive_escrow(&g5, 3.79, 0.44, 1.2, 0.88, 0.85, "qwen/qwen3-14b", 1600.0, None, None, None);
        assert!((sa.escrow - 2.15).abs() < 1e-9, "{}", sa.reason);
        // per-miner rate clamped to IQR
        let sr = adaptive_escrow(&g5, 74.58, 0.56, 1.28, 1.12, 0.85, "qwen/qwen3-14b", 1600.0, Some(9.9), None, None);
        assert_eq!(sr.paid_per_gn, NETWORK_PAID_PER_GN_P75);
        // Regime detector: last-3 only. Live flip samples
        // [1, 1, 0.0002, 0.00019] must read regime B with measured
        // ~0.001, not ratio 1.0 / measured 5.0 (17 Dec 2026).
        let (r, m) = regime_from_samples(&[(1.0, 5.0), (1.0, 5.0), (0.0002, 0.001), (0.00019, 0.000932)]);
        assert!(r.unwrap() < 0.9, "{r:?}");
        assert!((m.unwrap() - 0.001).abs() < 1e-9, "{m:?}");
        // One contrary settle does not flip; steady A stays A.
        let (r, m) = regime_from_samples(&[(1.0, 5.0), (1.0, 5.0), (0.0002, 0.001)]);
        assert_eq!(r, Some(1.0));
        assert_eq!(m, None);
        assert_eq!(regime_from_samples(&[]), (None, None));
        // Regime B sizing collapses to the fee-ratio floor, not cap.
        let (r, m) = regime_from_samples(&[(1.0, 5.0), (1.0, 5.0), (0.0002, 0.001), (0.00019, 0.000932)]);
        let sreg = adaptive_escrow(&g5, 20.32, 0.425, 1.2, 0.85, 0.01, "qwen/qwen3-14b", 1600.0, None, r, m);
        assert!((sreg.escrow - 0.85).abs() < 1e-9, "{}", sreg.reason);
        // Joey-scale ceiling 27 (17 Dec, user approved): SDK only,
        // adaptive still identified+2.5% (~15.7 for 14B), never blind 27;
        // CLI/friends stay 2.5; regime B collapses to ratio floor.
        assert_eq!(effective_escrow_cap(27.0, true), 27.0);
        assert_eq!(effective_escrow_cap(27.0, false), 2.5);
        assert_eq!(effective_escrow_cap(99.0, true), 27.0);
        let mut g27 = g(); g27.escrow_cap = effective_escrow_cap(27.0, true);
        let sj = adaptive_escrow(&g27, 100.0, 1.1, 1.5, 2.2, 0.85, "qwen/qwen3-14b", 1600.0, None, Some(1.0), None);
        assert!(sj.escrow > 15.0 && sj.escrow < 16.5, "{}", sj.reason);
        let sb27 = adaptive_escrow(&g27, 100.0, 1.1, 1.5, 2.2, 0.01, "qwen/qwen3-14b", 1600.0, None, r, m);
        assert!((sb27.escrow - 2.2).abs() < 1e-9, "{}", sb27.reason);
        assert!(!sb27.excessive_live_min);
        let sx = adaptive_escrow(&g27, 7.516341, 0.05, 1.2, 0.6, 5.0, "qwen/qwen3-14b", 2032.0, None, r, m);
        assert!(sx.excessive_live_min, "{}", sx.reason);
        let sxa = adaptive_escrow(&g27, 100.0, 0.05, 1.2, 0.6, 5.0, "qwen/qwen3-14b", 2032.0, None, Some(1.0), None);
        assert!(!sxa.excessive_live_min, "{}", sxa.reason);
        let sxb = adaptive_escrow(&g27, 7.516341, 0.05, 1.2, 0.6, 1.25, "qwen/qwen3-14b", 2032.0, None, r, m);
        assert!(!sxb.excessive_live_min, "{}", sxb.reason);
    }
    #[test]
    fn attempts_rollover_and_pause() {
        let a = Attempts::today("2026-12-13", "24", "2026-12-14");
        assert_eq!(a.count, 0);
        assert!(!a.exhausted(&g()));
        let a = Attempts::today("2026-12-14", "24", "2026-12-14");
        assert!(a.exhausted(&g()));
        let a = Attempts::today("2026-12-14", "garbage", "2026-12-14");
        assert_eq!(a.count, 0);
        // Unknown counts toward the 60-min regime breaker (16 Dec).
        let mut t = FailTracker { consec: 0, consec_costly: 0, paused_until: 0, probe_pending: false };
        assert!(!t.note(&g(), Outcome::Failed, 1000));
        assert!(!t.note(&g(), Outcome::Unknown, 1000));
        assert_eq!(t.consec, 2);
        assert!(!t.note(&g(), Outcome::Preopen, 1000), "preopen never counts");
        assert_eq!(t.consec, 2);
        // #122 breaker: 3 consecutive, 600s pause, single probe.
        assert!(t.note(&g(), Outcome::Unknown, 1000));
        assert!(t.paused(1000 + 599));
        assert!(!t.paused(1000 + 600));
        assert!(t.probe_pending);
        // Non-settling probe re-pauses another 60 min.
        assert!(t.note(&g(), Outcome::Failed, 1000 + 600));
        assert!(t.paused(1000 + 600 + 599));
        assert!(t.probe_pending);
        // Settling probe clears the breaker.
        t.note(&g(), Outcome::Settled, 1000 + 7200);
        assert_eq!(t.consec, 0);
        assert!(!t.probe_pending);
    }
    #[test]
    #[test]
    fn reclaim_reserve_all_modes_and_dip_clear() {
        // nothing parked: bootstrap exempt (reserve 0 from reclaim)
        assert_eq!(reclaim_fee_reserve(0, Some(100.0)), 0.0);
        assert_eq!(spend_reserve(0.05, 0, Some(100.0)), 0.05);
        // parked at 12x: conservative 25x floor -> 0.3754, beats 0.05
        assert!((reclaim_fee_reserve(2, Some(12.0)) - 0.7508).abs() < 1e-9); // #98: 2 parked x 0.3754
        assert!((spend_reserve(0.05, 2, Some(12.0)) - 0.7508).abs() < 1e-9);
        // parked at 33x: 49.5x conservative
        assert!((reclaim_conservative_mult(Some(33.0)) - 49.5).abs() < 1e-9);
        // cap at 100x; unknown mult conservative 49x
        assert_eq!(reclaim_conservative_mult(Some(500.0)), 125.0); // #98 reserve margin
        assert_eq!(reclaim_conservative_mult(None), 49.0);
        // #127: reserve capped at 38x reclaim-trigger band, not 125x
        assert!((spend_reserve(1.2, 1, Some(100.0)) - 1.2).abs() < 1e-9); // base wins over 0.5706
        assert!((reclaim_fee_reserve(3, Some(100.0)) - 1.711824).abs() < 1e-9); // 3 x fee(38x), was 5.631
        assert!((spend_reserve(0.05, 3, Some(100.0)) - 1.711824).abs() < 1e-9);
        // #127 probe bounds: balance 8.174 fee 1.18 affordable, caps bind
        assert!(probe_allowed(8.174, 1.18, 0, 0.0));
        assert!(!probe_allowed(8.174, 1.18, 6, 0.0), "attempt cap");
        assert!(!probe_allowed(8.174, 1.18, 0, 3.54), "fee-loss sub-cap");
        assert!(!probe_allowed(5.43, 1.18, 0, 0.0), "hard free min 3.0 at escrow cap 1.26");
        assert!(probe_allowed(5.748, 1.18, 1, 2.36), "agent-01 probe2 after TOPLOC miss");
        // #131 probe escrow cap enforced with actual escrow/fee
        assert!(!probe_escrow_ok(5.8, 1.18, 2.5), "live-min 2.5 probe must not open");
        assert!(probe_escrow_ok(5.8, 1.18, 1.26), "escrow exactly cap passes");
        assert!(!probe_escrow_ok(5.8, 1.60, 1.26), "fee rise plan->prepare refuses");
        assert_eq!(probe_cap_escrow(2.5, 0.5), Some(1.26));
        assert_eq!(probe_cap_escrow(0.5, 2.5), None);
        assert_eq!(probe_effective_escrow_cap(27.0, true), 1.26);
        assert_eq!(probe_effective_escrow_cap(27.0, false), 27.0);
        // #127 canary ceiling: 100x allowed, >110 refused, cli unchanged
        assert!(!ceiling_refuse_path_canary(&g(), Some(100.0), false, true));
        assert!(ceiling_refuse_path_canary(&g(), Some(110.01), false, true));
        assert!(ceiling_refuse_path_canary(&g(), Some(100.0), false, false));
        // mult needed: 0.0526 free fits fee only below ~3.47x
        assert!((reclaim_mult_needed(Some(0.0526)).unwrap() - 3.468).abs() < 0.01);
        assert_eq!(reclaim_mult_needed(Some(0.0)), None);
        assert_eq!(reclaim_mult_needed(None), None);
        // below-3 extreme-mult deferral vs recovered
        assert!(reclaim_defer_below3(Some(1.0), Some(100.0), Some(2.5)), "fee 1.50 > 25% of 2.5");
        assert!(!reclaim_defer_below3(Some(1.0), Some(100.0), Some(10.0)), "parked >> fee proceeds");
        assert!(!reclaim_defer_below3(Some(1.0), Some(50.0), Some(0.5)), "not extreme");
        assert!(!reclaim_defer_below3(Some(5.0), Some(100.0), Some(0.5)), "funded uses reclaim_defer");
        assert!(reclaim_defer_below3(Some(0.5), Some(100.0), None), "unknown parked, extreme: defer");
        // pause clears on dip only
        let mut t = FailTracker { consec: 0, consec_costly: 0, paused_until: 5000, probe_pending: true };
        assert!(!t.clear_pause_on_dip(Some(0.50), 1000), "no dip, pause holds");
        assert!(t.paused(1000));
        assert!(t.clear_pause_on_dip(Some(0.24), 1000), "dip clears");
        assert!(!t.paused(1000) && !t.probe_pending);
        let mut t2 = FailTracker { consec: 0, consec_costly: 0, paused_until: 5000, probe_pending: false };
        assert!(!t2.clear_pause_on_dip(None, 1000), "unknown fee never clears");
    }
    #[test]
    fn path_gating_budgets_and_deferral() {
        assert!(catalog_allowed(Some(60.0), 99));
        assert!(catalog_allowed(Some(100.0), 1));
        assert!(!catalog_allowed(Some(100.0), 2), "catalog budget spent at 100x");
        assert!(!catalog_allowed(None, 0));
        assert!(force_allowed(Some(60.0)));
        assert!(!force_allowed(Some(60.1)));
        assert!(!force_allowed(None));
        assert!(!high_mult_budget_exhausted(Some(85.0), 24), "dip: full 24");
        assert!(!high_mult_budget_exhausted(Some(100.0), 199));
        assert!(high_mult_budget_exhausted(Some(100.0), 200), "#108 cap200 binds above 85x too");
        assert!(!high_mult_budget_exhausted(None, 24));
        // high-mult spacing >=30min between counted attempts >85x
        assert_eq!(high_mult_spacing_wait(Some(100.0), 1000, 1000), None, "#108 spacing removed");
        assert_eq!(high_mult_spacing_wait(Some(100.0), 1000, 2800), None);
        assert_eq!(high_mult_spacing_wait(Some(85.0), 1000, 1000), None, "at threshold: no spacing");
        assert_eq!(high_mult_spacing_wait(Some(50.0), 1000, 1000), None);
        assert_eq!(high_mult_spacing_wait(None, 1000, 1000), None);
        assert_eq!(high_mult_spacing_wait(Some(100.0), 0, 1000), None, "no prior counted attempt");
        // fee-loss budget min(2.0, 25% balance)
        assert_eq!(fee_loss_budget(Some(40.0)), Some(32.0));
        assert_eq!(fee_loss_budget(Some(4.0)), Some(3.2));
        assert_eq!(fee_loss_budget(Some(0.85)), Some(0.68));
        assert_eq!(fee_loss_budget(None), None);
        assert_eq!(fee_loss_budget(Some(-1.0)), None);
        assert!(fee_loss_budget_exhausted(32.0, Some(40.0)));
        assert!(!fee_loss_budget_exhausted(31.99, Some(40.0)));
        assert!(fee_loss_budget_exhausted(0.7, Some(0.85)), "80% of 0.85 = 0.68");
        assert!(!fee_loss_budget_exhausted(5.0, None), "unknown balance: no invented budget");
        // #97 raised budget: min(6.0, 25% balance) ONLY parallel-
        // proven AND mult<=30x; every other case stays base.
        assert_eq!(fee_loss_budget_for(Some(63.76), Some(30.0), true), Some(40.0));
        assert_eq!(fee_loss_budget_for(Some(63.76), Some(15.0), true), Some(40.0));
        assert_eq!(fee_loss_budget_for(Some(63.76), Some(30.0001), true), Some(40.0));
        assert_eq!(fee_loss_budget_for(Some(63.76), Some(100.0), true), Some(40.0));
        assert_eq!(fee_loss_budget_for(Some(63.76), Some(15.0), false), Some(40.0));
        assert_eq!(fee_loss_budget_for(Some(63.76), None, true), Some(40.0));
        assert_eq!(fee_loss_budget_for(Some(63.76), Some(f64::NAN), true), Some(40.0));
        assert_eq!(fee_loss_budget_for(Some(63.76), Some(-1.0), true), Some(40.0));
        // 25% balance ceiling still binds under the raise.
        assert_eq!(fee_loss_budget_for(Some(16.0), Some(15.0), true), Some(12.8));
        assert_eq!(fee_loss_budget_for(Some(8.0), Some(15.0), true), Some(6.4));
        assert_eq!(fee_loss_budget_for(Some(4.0), Some(15.0), true), Some(3.2));
        assert_eq!(fee_loss_budget_for(None, Some(15.0), true), None);
        // Exhaustion follows the same gate; relock (proven=false)
        // reverts to 2 even mid-day with 3.0 already lost.
        assert!(!fee_loss_budget_exhausted_for(39.0, Some(63.76), Some(15.0), true));
        assert!(fee_loss_budget_exhausted_for(40.0, Some(63.76), Some(15.0), true));
        assert!(!fee_loss_budget_exhausted_for(3.0, Some(63.76), Some(15.0), false));
        assert!(!fee_loss_budget_exhausted_for(3.0, Some(63.76), Some(31.0), true));
        assert!(fee_loss_raised_active(Some(30.0), true));
        assert!(!fee_loss_raised_active(Some(30.0), false));
        // Parallel batch slot cap under base vs raised budget:
        // fee 0.35 (30x), 1.5 already lost.
        let base = fee_loss_budget_for(Some(63.76), Some(30.0), false);
        let raised = fee_loss_budget_for(Some(63.76), Some(30.0), true);
        assert!(!fee_loss_batch_full(1.5, 0, 0.35, base), "first slot always allowed");
        assert!(!fee_loss_batch_full(1.5, 2, 0.35, base), "#108 budget 40: slots allowed");
        assert!(!fee_loss_batch_full(39.5, 1, 0.35, raised), "39.85 < 40");
        assert!(fee_loss_batch_full(39.5, 2, 0.35, raised), "40.20 >= 40: blocked");
        assert!(!fee_loss_batch_full(99.0, 3, 0.35, None), "unknown budget never blocks slots");
        // #118 live trap: ledger > shrunk 80%-of-balance budget,
        // balance above funded floor 10 -> headroom reopens.
        // agent-01: bal 19.597417 ledger 18.409258 old budget 15.677934
        assert!(fee_loss_budget_exhausted_for(18.409258, Some(19.597417), Some(100.0), false), "old formula refuses (trap)");
        let b01 = fee_loss_budget_above_floor(Some(19.597417), Some(10.0), 18.409258, Some(110.0), false).unwrap();
        assert!((b01 - (18.409258 + 0.8 * 9.597417)).abs() < 1e-9, "budget {b01}");
        assert!(!fee_loss_budget_exhausted_above_floor(18.409258, Some(19.597417), Some(10.0), Some(110.0), false));
        // agent-06: bal 25.861116 ledger 21.17 old budget 20.688893
        let b06 = fee_loss_budget_above_floor(Some(25.861116), Some(10.0), 21.17, Some(110.0), false).unwrap();
        assert!((b06 - (21.17 + 0.8 * 15.861116)).abs() < 1e-9, "budget {b06}");
        assert!(!fee_loss_budget_exhausted_above_floor(21.17, Some(25.861116), Some(10.0), Some(110.0), false));
        // Headroom -> 0 at the floor; absolute 40/day cap still binds;
        // friends (floor None) keep the old formula exactly.
        assert!(fee_loss_budget_exhausted_above_floor(18.409258, Some(10.0), Some(10.0), Some(110.0), false), "at floor: no headroom");
        assert_eq!(fee_loss_budget_above_floor(Some(100.0), Some(10.0), 39.0, Some(110.0), false), Some(40.0), "40/day absolute cap");
        assert!(fee_loss_budget_exhausted_above_floor(40.0, Some(100.0), Some(10.0), Some(110.0), false));
        assert_eq!(fee_loss_budget_above_floor(Some(19.597417), None, 18.409258, Some(100.0), false), fee_loss_budget_for(Some(19.597417), Some(100.0), false), "friends unchanged");
        assert_eq!(fee_loss_budget_above_floor(None, Some(10.0), 1.0, Some(110.0), false), None, "unknown balance: no invented budget");
        assert!(reclaim_defer(Some(15.0), Some(71.0), &[Some(3600)]));
        assert!(!reclaim_defer(Some(14.9), Some(100.0), &[Some(3600)]), "escrow needed");
        assert!(!reclaim_defer(Some(50.0), Some(70.0), &[Some(3600)]), "dip: submit");
        assert!(!reclaim_defer(Some(50.0), Some(100.0), &[Some(12 * 3600 + 1)]), "all channels old");
        // 19 Dec regression: one old channel must not disable
        // deferral for a young one; unknown age defers too.
        assert!(reclaim_defer(Some(63.0), Some(100.0), &[Some(20 * 3600), Some(3600)]), "young channel among old");
        assert!(reclaim_defer(Some(50.0), Some(100.0), &[None]), "unknown age defers at high mult");
        assert!(!reclaim_defer(Some(50.0), Some(100.0), &[]), "no channels");
        assert!(!reclaim_defer(None, Some(100.0), &[Some(1)]));
        assert!(miner_busy(Some(5), None, &g()));
        assert!(miner_busy(None, Some(10), &g()));
        assert!(!miner_busy(Some(4), Some(9), &g()));
        assert!(!miner_busy(None, None, &g()));
    }
    #[test]
    fn miner_demotion_and_tier() {
        let now = crate::util::parse_iso("2026-12-16T12:00:00Z").unwrap();
        let bad = MinerOutcome { settled: 1, failed: 2, last: "failed".into(), last_utc: "2026-12-16T11:00:00Z".into(), ..Default::default() };
        assert!(miner_demoted(Some(&bad), now), "<50% after 2+ tries, 2h cool");
        assert_eq!(miner_history_tier(Some(&bad)), 2);
        let stale = MinerOutcome { last_utc: "2026-12-16T09:59:59Z".into(), ..bad.clone() };
        assert!(!miner_demoted(Some(&stale), now), "cooldown expired");
        let good = MinerOutcome { settled: 3, failed: 1, last: "settled".into(), last_utc: "2026-12-16T11:00:00Z".into(), ..Default::default() };
        assert!(!miner_demoted(Some(&good), now));
        assert_eq!(miner_history_tier(Some(&good)), 0);
        let one = MinerOutcome { settled: 0, failed: 1, last: "failed".into(), last_utc: "2026-12-16T11:00:00Z".into(), ..Default::default() };
        assert!(!miner_demoted(Some(&one), now), "one try is not a pattern");
        assert_eq!(miner_history_tier(Some(&one)), 1);
        assert_eq!(miner_history_tier(None), 1);
    }
    #[test]
    fn blacklist_and_cooldown() {
        let now = crate::util::parse_iso("2026-12-14T00:00:00Z").unwrap();
        let e = MinerOutcome { settled: 0, failed: 3, last: "failed".into(), last_utc: "2026-12-13T12:00:00Z".into(), ..Default::default() };
        assert!(miner_blacklisted(&g(), Some(&e), now));
        let old = MinerOutcome { last_utc: "2026-12-12T23:59:59Z".into(), ..e.clone() };
        assert!(!miner_blacklisted(&g(), Some(&old), now));
        let settled = MinerOutcome { settled: 1, ..e.clone() };
        assert!(!miner_blacklisted(&g(), Some(&settled), now));
        let mut cooled = BTreeMap::new();
        cooled.insert("m1".to_string(), (now + 60) as f64);
        assert!(miner_cooled(&cooled, "m1", now));
        assert!(!miner_cooled(&cooled, "m2", now));
    }
    #[test]
    fn capacity_gate_fail_open() {
        let now_ms = 1_765_000_000_000i64;
        assert_eq!(miner_gate(&g(), None, now_ms), MinerGate::Ok);
        // no calibration data -> fail-open
        let v = serde_json::json!({"isActive": true});
        assert_eq!(miner_gate(&g(), Some(&v), now_ms), MinerGate::Ok);
        // cap 10000 reserved 5000 -> free 5000 <6000 soft skip
        let v = serde_json::json!({"calibration":{"capGflopsPerSec":10000},
            "recentSessions":[{"status":"open","capGflopsPerSec":5000,"updatedAt":now_ms}]});
        assert_eq!(miner_gate(&g(), Some(&v), now_ms), MinerGate::SoftSkip);
        // free exactly 6000 -> ok
        let v = serde_json::json!({"calibration":{"capGflopsPerSec":11000},
            "recentSessions":[{"status":"open","capGflopsPerSec":5000,"updatedAt":now_ms}]});
        assert_eq!(miner_gate(&g(), Some(&v), now_ms), MinerGate::Ok);
        let v = serde_json::json!({"blacklisted": true});
        assert_eq!(miner_gate(&g(), Some(&v), now_ms), MinerGate::HardSkip);
    }
    #[test]
    fn signed_high_min_146() {
        assert!(signed_high_min_ok(true,true,false,false,11.576,1.28,1.712,5.9,5.91));
        assert!(!signed_high_min_ok(true,true,false,false,11.576,1.28,1.712,10.0,10.01), "post-free <2");
        assert!(!signed_high_min_ok(false,true,false,false,11.576,1.28,1.712,5.9,5.91), "friend never");
        assert!(!signed_high_min_ok(true,false,false,false,11.576,1.28,1.712,5.9,5.91), "cli never");
        assert!(!signed_high_min_ok(true,true,true,false,11.576,1.28,1.712,5.9,5.91), "probe never");
        assert!(!signed_high_min_ok(true,true,false,false,11.576,1.28,1.712,5.9,7.0), "no blind extra");
        assert!(!signed_high_min_ok(true,true,false,false,11.576,1.28,1.712,1.6,1.61), "cheap unchanged");
    }
    #[test]
    fn probe_validation() {
        assert!(probe_ok(Some(&serde_json::json!({"ready":true,"model":"qwen/qwen3-14b"})), "qwen/qwen3-14b"));
        assert!(!probe_ok(Some(&serde_json::json!({"ready":false})), ""));
        assert!(!probe_ok(None, ""));
        assert!(!probe_ok(Some(&serde_json::json!({"ready":true,"genesisHash":"0xdead"})), ""));
    }
    #[test]
    fn stage_blacklist_and_domain() {
        // #93 ugoz stage-separated + Kriptolia neighbour domain.
        assert_eq!(failure_stage("toploc_evidence_missing", 0.0, "0x1"), "settle");
        assert_eq!(failure_stage("opened", 8.0, "0x1"), "settle");
        assert_eq!(failure_stage("discovery_503", 0.0, ""), "open");
        assert_eq!(failure_stage("ack_timeout", 0.0, "0x1"), "open");
        assert_eq!(failure_stage("opened", 0.0, "0x1"), "turn");
        let now = parse_iso("2026-12-17T12:00:00Z").unwrap();
        let settle2 = MinerOutcome { settled: 0, failed: 2, settle_failed: 2, last_utc: "2026-12-17T11:00:00Z".into(), ..Default::default() };
        assert!(miner_stage_blacklisted(Some(&settle2), now));
        let settle1 = MinerOutcome { settle_failed: 1, ..settle2.clone() };
        assert!(!miner_stage_blacklisted(Some(&settle1), now));
        let settled = MinerOutcome { settled: 1, ..settle2.clone() };
        assert!(!miner_stage_blacklisted(Some(&settled), now));
        assert_eq!(endpoint_domain("https://edge-07.f.tensormesh.app"), "edge-07.f.tensormesh.app"); // #111 per-host
        assert_eq!(endpoint_domain("https://m21.flopmesh.com:443/x"), "m21.flopmesh.com"); // #107 shared indexer fleet: per-host, one bad miner must not cool all flopmesh
        assert_eq!(endpoint_domain("https://62-169-158-229.sslip.io"), "62-169-158-229.sslip.io");
        assert_eq!(endpoint_domain(""), "");
        // #112 provider fleet key
        assert_eq!(provider_domain("https://m36.flop.outcrop.vc"), "flop.outcrop.vc");
        assert_eq!(provider_domain("https://s5.v7k2m9x4.flop.surf.computer"), "v7k2m9x4.flop.surf.computer");
        assert_eq!(provider_domain("https://miner4.flopturnriver.dev"), "miner4.flopturnriver.dev");
        assert_eq!(provider_domain("https://edge-07.f.tensormesh.app"), "edge.f.tensormesh.app");
        assert_eq!(provider_domain("https://flop-mining-9.thefmdev.com"), "flop-mining.thefmdev.com");
        assert_eq!(provider_domain("https://flop-mining-2.thefmdev.com"), provider_domain("https://flop-mining-9.thefmdev.com"));
    }
    #[test]
    fn capacity_gates_and_settleable_sizing() {
        // #93 Kriptolia/ugoz: cap=0, zero-cap, swamped, overbooked.
        let base = Capacity { miner_cap: 74862.0, session_cap_rate: 4159.0, zero_cap_share: 0.0, recent: 50, open_count: 10, paid_share_2h: 0.5, committed: 7.0, in_flight: 100.0 };
        assert_eq!(capacity_blocked(&base, true), None);
        assert!(capacity_blocked(&Capacity { miner_cap: 0.0, ..base }, true).is_some());
        assert_eq!(capacity_blocked(&Capacity { miner_cap: 0.0, ..base }, false), None, "no calibration data = fail-open");
        assert!(capacity_blocked(&Capacity { zero_cap_share: 0.6, ..base }, true).is_some());
        assert!(capacity_blocked(&Capacity { open_count: 45, paid_share_2h: 0.1, ..base }, true).is_some());
        assert!(capacity_blocked(&Capacity { committed: 52.0, ..base }, true).is_some(), "52x4159 > 1.5x74862");
        // #110 bridge ceiling: rate 4159 x 300 blocks / 300k = 4 turns
        assert_eq!(settleable_turn_cap(4159.0, 1200, "qwen/qwen3-14b", 16000), Some(4));
        // full-context 1200s rate2600: 2600x300/1.3M = 0 turns, cannot settle
        assert_eq!(settleable_turn_cap(2600.0, 1200, "qwen/qwen3-14b", 40000), Some(0));
        // full-context 2400s rate10488: 10488x1500/1.3M = 12 turns
        assert_eq!(settleable_turn_cap(10488.0, 2400, "qwen/qwen3-14b", 40000), Some(12));
        // rate 2237 (32B sample miner): 2237x300/(300k x2.42)=0 turns
        assert_eq!(settleable_turn_cap(2237.0, 1200, "qwen/qwen3-32b-fp8", 16000), Some(0));
        assert_eq!(settleable_turn_cap(0.0, 1200, "qwen/qwen3-14b", 16000), None);
        assert!(gn_per_turn_est("qwen/qwen3-32b-fp8", 16000) > 2.4 * gn_per_turn_est("qwen/qwen3-14b", 16000));
    }
    #[test]
    fn never_ack_and_slow_reply_rules() {
        assert!(is_never_ack_error("ack_timeout"));
        assert!(is_never_ack_error("force_open_expired"));
        assert!(!is_never_ack_error("fee_ceiling"));
        assert_eq!(NEVER_ACK_COOLDOWN_MINS, 360.0);
        assert!(!force_allowed(Some(60.1)), "force stays <=60x");
        // >60s engaged reply: no blacklist count; fast fail counts;
        // never-ack counts however long it hung.
        assert!(!counts_toward_blacklist(255, ""));
        assert!(!counts_toward_blacklist(61, "opened"));
        assert!(counts_toward_blacklist(60, ""));
        assert!(counts_toward_blacklist(900, "ack_timeout"));
        assert!(counts_toward_blacklist(3600, "toploc_evidence_missing"));
        assert!(counts_toward_blacklist(3600, "coop_close_stalled"));
        assert!(counts_toward_blacklist(3600, "ack_401"));
        // PendingAck stale >=15min -> NeverAck; fresh -> not.
        let now_ms = 1_765_000_000_000i64;
        let stale = serde_json::json!({"work":{"recentSessions":[
            {"status":"PendingAck","updatedAt":now_ms - 16*60*1000}]}});
        assert_eq!(miner_gate(&g(), Some(&stale), now_ms), MinerGate::NeverAck);
        let fresh = serde_json::json!({"work":{"recentSessions":[
            {"status":"PendingAck","updatedAt":now_ms - 5*60*1000}]}});
        assert_eq!(miner_gate(&g(), Some(&fresh), now_ms), MinerGate::Ok);
        let no_ts = serde_json::json!({"work":{"recentSessions":[
            {"status":"PendingAck"}]}});
        assert_eq!(miner_gate(&g(), Some(&no_ts), now_ms), MinerGate::Ok);
    }
    #[test]
    fn backlog_recency_gate_117() {
        let now_ms = 1_797_800_000_000i64;
        let mk = |rows: Vec<(&str, i64)>| {
            let sess: Vec<Value> = rows.iter().map(|(st, age_s)| serde_json::json!({
                "status": st, "updatedAt": now_ms - age_s * 1000,
            })).collect();
            serde_json::json!({"work": {"recentSessions": sess}})
        };
        // Healthy: 10 fresh open, 20 settled of 50, recent settle.
        let mut rows: Vec<(&str, i64)> = (0..10).map(|i| ("open", 60 + i)).collect();
        rows.extend((0..20).map(|i| ("settled", 600 + i * 60)));
        rows.extend((0..20).map(|i| ("timedout", 3600 + i * 60)));
        let st = backlog_stats(Some(&mk(rows)), now_ms).expect("stats");
        assert!(st.pass && st.fresh_open == 10 && st.settled == 20, "{st:?}");
        assert_eq!(backlog_tier(Some(st)), 0);
        // Backlogged: 30 fresh open, few settled -> fail.
        let mut rows: Vec<(&str, i64)> = (0..30).map(|i| ("open", 60 + i)).collect();
        rows.extend((0..5).map(|i| ("settled", 600 + i * 60)));
        rows.extend((0..15).map(|i| ("timedout", 3600 + i * 60)));
        let st = backlog_stats(Some(&mk(rows)), now_ms).expect("stats");
        assert!(!st.pass && backlog_tier(Some(st)) == 2, "{st:?}");
        // No settle in newest 15 -> fail even with ratio ok.
        let mut rows: Vec<(&str, i64)> = (0..15).map(|i| ("open", 60 + i)).collect();
        rows.extend((0..20).map(|i| ("settled", 7200 + i * 60)));
        rows.extend((0..15).map(|i| ("timedout", 9000 + i * 60)));
        let st = backlog_stats(Some(&mk(rows)), now_ms).expect("stats");
        assert!(!st.pass && st.settled15 == 0, "{st:?}");
        // Missing/thin data fail-open unknown.
        assert_eq!(backlog_stats(None, now_ms), None);
        assert_eq!(backlog_tier(None), 1);
        let thin = mk((0..5).map(|i| ("settled", i)).collect());
        assert_eq!(backlog_stats(Some(&thin), now_ms), None);
        // Granular bans.
        assert_eq!(granular_ban_mins("broken_da"), Some(120.0));
        assert_eq!(granular_ban_mins("coop_close_stalled"), Some(60.0));
        assert_eq!(granular_ban_mins("signer"), Some(30.0));
        assert_eq!(granular_ban_mins("gpu_busy"), None);
    }
    #[test]
    fn costly_breaker_125() {
        let g = g();
        let mut t = FailTracker { consec: 0, consec_costly: 0, paused_until: 0, probe_pending: false };
        assert!(!t.note_costly(&g, Outcome::Failed, true, 100));
        assert!(t.note_costly(&g, Outcome::Unknown, true, 200), "2 costly pause");
        assert!(t.paused(300) && t.probe_pending);
        // free failures need the full total streak (3)
        let mut t2 = FailTracker { consec: 0, consec_costly: 0, paused_until: 0, probe_pending: false };
        assert!(!t2.note_costly(&g, Outcome::Failed, false, 100));
        assert!(!t2.note_costly(&g, Outcome::Failed, false, 200));
        assert!(t2.note_costly(&g, Outcome::Failed, false, 300));
        // settle resets costly streak
        let mut t3 = FailTracker { consec: 0, consec_costly: 0, paused_until: 0, probe_pending: false };
        assert!(!t3.note_costly(&g, Outcome::Failed, true, 100));
        assert!(!t3.note_costly(&g, Outcome::Settled, false, 200));
        assert!(!t3.note_costly(&g, Outcome::Failed, true, 300));
        assert!(!t3.paused(300));
        // preopen never counts
        assert!(!t3.note_costly(&g, Outcome::Preopen, true, 400));
    }

}
