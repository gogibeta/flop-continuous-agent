//! Offer candidate merge/sort/gates ported from offer_scan + spend_plan's
//! catalog / live-pick / offer paths: mailbox (300) + flopmesh offers +
//! flopmesh miners + catalog miners endpoint discovery, mailbox-present
//! first, duration>=1200, 14B preference, recent-paid freshness,
//! low-balance affordable-first re-sort before top-30 truncation.
//! Join is by miner address only (never enclaveKey); the mailbox signed
//! offer terms are binding, snapshot terms are only a pre-filter — every
//! spend still revalidates via the CLI live-offer check (catalog/offer)
//! or the fresh live-pick terms (force).
use crate::util::{flop_amount, json_f64};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub miner: String,
    pub model_slug: String,
    pub endpoint: String,
    pub model_hash: String,
    pub min_escrow: f64,
    pub max_duration: i64,
    pub routable: bool,
    pub source: String,
    pub mailbox_present: bool,
    pub mailbox_min_escrow: Option<f64>,
    pub settle_rate: Option<f64>,
    pub settled_count: f64,
    pub timeout_count: f64,
    pub recent_paid_at: Option<f64>,
    pub capacity_free_slots: Option<f64>,
    pub capacity_fits: Option<bool>,
    /// Catalog settledMinerPaid/settledGn for this miner (FLOP/Gn),
    /// adaptive escrow sizing input; None = network median.
    pub paid_per_gn: Option<f64>,
    pub blacklisted: bool,
    pub active: Option<bool>,
    /// Busy signals when the source row carries them (16 Dec opt:
    /// busy thresholds apply on every path, not just live-pick).
    pub in_progress: Option<i64>,
    pub waiting: Option<i64>,
    /// Miner calibration capGflopsPerSec when any source row
    /// carries it (catalog miners; regime-B research 17 Dec:
    /// cap>=1000 settles ~91% vs ~41% below). None = unknown:
    /// long mode deprioritises but does not gate on missing data.
    pub cap_gflops: Option<f64>,
    /// Mailbox reliability extras (live-verified 19 Dec 2026):
    /// offer opens that failed, voided + force-open-expired
    /// channels, upheld fraud. Lifetime settle_rate alone
    /// (settled/(settled+timeout)) ranked miners with hundreds
    /// of failed opens as equals; composite score below uses
    /// these. All zero when source carries no reliability.
    pub offer_open_failed: f64,
    pub voided_count: f64,
    pub force_expired: f64,
    pub fraud_upheld: f64,
    /// Catalog uptime.ready24h (0..1) when known (#116 EV input).
    pub ready24h: Option<f64>,
    /// Catalog endpoint latencyMs when known (#116 EV input;
    /// own-history latency EMA in engine overrides when present).
    pub endpoint_latency_ms: Option<f64>,
    /// Live signed-offer count when known (catalog offers);
    /// 0 = bare-only supply via info-proof (#116), offer path
    /// must not burn validation budget on it. Default 1.
    pub offer_count: f64,
    /// True when min_escrow is a real miner term (mailbox/
    /// flopmesh row or catalog minEscrow present), false for
    /// the catalog placeholder. Bare gate: miner rejects
    /// /session/open when escrow < its minimum (live 20 Dec,
    /// min 5.5 vs escrow 1.45, fee sunk) — known minimum
    /// above the bare cap is NOT bare supply.
    pub min_escrow_known: bool,
    /// #126 kiyocrypt flop-index vs_model (6h network score /
    /// model average, top-20 14B only). Soft ranking input
    /// only, never a gate; None = unknown/stale/API down
    /// (fail-open neutral).
    pub kiyo_vs_model: Option<f64>,
}
impl Candidate {
    /// Composite reliability: settled over all finished/failed
    /// attempts. Offer-open failures are weak-unattributed
    /// (mailbox evidence field), so weighted 0.25; timeouts,
    /// voided and force-expired count full. None = no data
    /// (fail-open: sorts as 0, never gated on missing data).
    /// 19 Dec sample of 300 mailbox offers: lifetime rate
    /// median 0.487 vs composite median ~0.38 — ranking only,
    /// no hard threshold, so a flaky/absent field cannot
    /// block all sessions (#94 lesson).
    pub fn reliability_score(&self) -> Option<f64> {
        let denom = self.settled_count
            + self.timeout_count
            + self.voided_count
            + self.force_expired
            + 0.25 * self.offer_open_failed;
        if denom > 0.0 {
            Some((self.settled_count + 1.0) / (denom + 2.0)) // Laplace-smoothed (#99)
        } else {
            None
        }
    }
    pub fn is_14b(&self) -> bool {
        self.model_slug.to_lowercase().contains("14b")
    }
}

fn inner(o: &Value) -> &Value {
    o.get("offer").unwrap_or(o)
}
fn s(v: Option<&Value>) -> String {
    v.and_then(|x| x.as_str()).unwrap_or("").to_string()
}
fn esc_of(v: Option<&Value>) -> f64 {
    v.and_then(flop_amount).unwrap_or(999.0)
}
fn dur_of(v: Option<&Value>) -> i64 {
    v.and_then(json_f64).map(|x| x as i64).unwrap_or(0)
}
fn busy_of(o: &Value, keys: &[&str]) -> Option<i64> {
    keys.iter()
        .find_map(|k| o.get(k).and_then(json_f64))
        .map(|v| v as i64)
}
pub const IN_PROGRESS_KEYS: [&str; 4] = ["in_progress", "inProgress", "inProgressSessions", "activeSessions"];
pub const WAITING_KEYS: [&str; 4] = ["waiting", "waitingCount", "queueLength", "queuedSessions"];

pub fn rows_of(d: &Value) -> Vec<Value> {
    if let Some(a) = d.as_array() {
        return a.clone();
    }
    for k in ["data", "offers", "items", "results", "miners"] {
        if let Some(a) = d.get(k).and_then(|v| v.as_array()) {
            return a.clone();
        }
    }
    Vec::new()
}

/// Merge mailbox + flopmesh offers with endpoint discovery from catalog
/// miners (first, broadest) overridden by flopmesh miners, then flopmesh
/// offers — the master's exact precedence. Candidates without endpoint
/// or slug, escrow outside (0,cap], duration<600, capacity-unfit,
/// blacklisted or inactive are dropped, exactly as the master.
/// `low_scan` selects the low-balance mailbox best-offer key (affordable
/// escrow beats long duration for a ~0.85 wallet).
pub fn merge_candidates(
    mailbox: &[Value],
    flopmesh: &[Value],
    flopmesh_miners: Option<&Value>,
    catalog_miners: Option<&Value>,
    cap: f64,
    low_scan: bool,
) -> Vec<Candidate> {
    merge_candidates_ex(mailbox, flopmesh, flopmesh_miners, catalog_miners, cap, low_scan, false)
}
/// #111: mailbox_stale (>900s snapshot) must not overwrite fresh
/// flopmesh/catalog terms. Stale mailbox escrow/duration/hash
/// previously replaced fresh flopmesh terms in enrich + dedup
/// kept cheaper stale row, so live validation chased dead offers
/// (no-live-offer funnel) while fresh terms were discarded.
pub fn merge_candidates_ex(
    mailbox: &[Value],
    flopmesh: &[Value],
    flopmesh_miners: Option<&Value>,
    catalog_miners: Option<&Value>,
    cap: f64,
    low_scan: bool,
    mailbox_stale: bool,
) -> Vec<Candidate> {
    let mut miner_endpoint: BTreeMap<String, String> = BTreeMap::new();
    let mut miner_slug: BTreeMap<String, String> = BTreeMap::new();
    let mut hash_slug: BTreeMap<String, String> = BTreeMap::new();
    let mut miner_paid_per_gn: BTreeMap<String, f64> = BTreeMap::new();
    let mut miner_cap_gflops: BTreeMap<String, f64> = BTreeMap::new();
    let mut miner_ready24h: BTreeMap<String, f64> = BTreeMap::new();
    let mut miner_latency_ms: BTreeMap<String, f64> = BTreeMap::new();
    let mut miner_offer_count: BTreeMap<String, f64> = BTreeMap::new();
    let cap_of = |o: &Value| -> Option<f64> {
        o.get("capGflopsPerSec").and_then(json_f64)
            .or_else(|| o.get("calibration").and_then(|c| c.get("capGflopsPerSec")).and_then(json_f64))
            .or_else(|| o.get("onChainFacts").and_then(|c| c.get("calibration")).and_then(|c| c.get("capGflopsPerSec")).and_then(json_f64))
            .filter(|v| *v > 0.0)
    };
    // Catalog endpoints first (broadest discovery).
    if let Some(cm) = catalog_miners {
        for c in rows_of(cm) {
            let miner = s(c.get("account"));
            if miner.is_empty() {
                continue;
            }
            if let Some(rel) = c.get("reliability") {
                let paid = rel.get("settledMinerPaid").and_then(flop_amount);
                let gn = rel.get("settledGn").and_then(json_f64);
                if let (Some(paid), Some(gn)) = (paid, gn) {
                    if paid > 0.0 && gn > 0.0 {
                        miner_paid_per_gn.insert(miner.clone(), paid / gn);
                    }
                }
            }
            if let Some(cap) = cap_of(&c) {
                miner_cap_gflops.insert(miner.clone(), cap);
            }
            if let Some(r) = c.get("uptime").and_then(|u| u.get("ready24h")).and_then(json_f64) {
                miner_ready24h.insert(miner.clone(), r);
            }
            if let Some(n) = c.get("offers").and_then(json_f64) {
                miner_offer_count.insert(miner.clone(), n);
            }
            let model = s(c.get("model"));
            let hash = s(c.get("modelHash"));
            if !hash.is_empty() && !model.is_empty() {
                hash_slug.insert(hash, model.clone());
            }
            if let Some(eps) = c.get("endpoints").and_then(|v| v.as_array()) {
                for e in eps {
                    let origin = s(e.get("origin"));
                    if !origin.is_empty() && s(e.get("status")) == "ok" {
                        if let Some(l) = e.get("latencyMs").and_then(json_f64).filter(|v| *v > 0.0) {
                            miner_latency_ms.insert(miner.clone(), l);
                        }
                        miner_endpoint.insert(miner.clone(), origin);
                        let slug = {
                            let m = s(e.get("model"));
                            if m.is_empty() {
                                model.clone()
                            } else {
                                m
                            }
                        };
                        miner_slug.insert(miner.clone(), slug);
                        break;
                    }
                }
            }
        }
    }
    // Flopmesh miners override catalog (fresher for their own fleet).
    if let Some(fm) = flopmesh_miners {
        for m in rows_of(fm) {
            let miner = s(m.get("miner"));
            if !miner.is_empty() {
                if let Some(cap) = cap_of(&m) {
                    miner_cap_gflops.insert(miner.clone(), cap);
                }
            }
            if miner.is_empty() {
                continue;
            }
            let ep = s(m.get("endpoint"));
            if !ep.is_empty() {
                miner_endpoint.insert(miner.clone(), ep);
            }
            let model = s(m.get("model"));
            if !model.is_empty() {
                miner_slug.insert(miner.clone(), model.clone());
                let hash = s(m.get("modelHash"));
                if !hash.is_empty() {
                    hash_slug.insert(hash, model);
                }
            }
        }
    }
    // Flopmesh offers override both.
    for o in flopmesh {
        let i = inner(o);
        let miner = s(i.get("miner").or_else(|| o.get("miner")));
        let slug = s(o.get("model_slug").or_else(|| o.get("model")).or_else(|| i.get("model")));
        let hash = s(i.get("modelHash").or_else(|| o.get("modelHash")));
        if !hash.is_empty() && !slug.is_empty() {
            hash_slug.insert(hash, slug.clone());
        }
        if !miner.is_empty() {
            let ep = s(o.get("endpoint"));
            if !ep.is_empty() {
                miner_endpoint.insert(miner.clone(), ep);
            }
            if !slug.is_empty() {
                miner_slug.insert(miner, slug);
            }
        }
    }
    // Known live 14B hash fallback (master).
    hash_slug
        .entry("0x4f8fcb1427199f8eaeaab751b6df123366a5792d021a695223c2c78e9e2634ce".into())
        .or_insert_with(|| "qwen/qwen3-14b".into());

    let mut mailbox_by_miner: BTreeMap<String, Vec<&Value>> = BTreeMap::new();
    for o in mailbox {
        let i = inner(o);
        let miner = s(i.get("miner").or_else(|| o.get("miner")));
        if !miner.is_empty() {
            mailbox_by_miner.entry(miner).or_default().push(o);
        }
    }

    let mut out: Vec<Candidate> = Vec::new();
    let add = |o: &Value, source: &str, out: &mut Vec<Candidate>| {
        let i = inner(o);
        let miner = s(i.get("miner").or_else(|| o.get("miner")));
        if miner.is_empty() {
            return;
        }
        let hash = s(i.get("modelHash").or_else(|| o.get("modelHash")));
        let mut slug = s(o
            .get("model_slug")
            .or_else(|| o.get("model"))
            .or_else(|| i.get("model")));
        if slug.is_empty() {
            slug = hash_slug.get(&hash).cloned().unwrap_or_default();
        }
        if slug.is_empty() {
            slug = miner_slug.get(&miner).cloned().unwrap_or_default();
        }
        let mut endpoint = s(o.get("endpoint"));
        if endpoint.is_empty() {
            if let Some(venue) = o.get("venue").and_then(|v| v.as_str()) {
                if venue.starts_with("https://") {
                    endpoint = venue.to_string();
                }
            }
        }
        if endpoint.is_empty() {
            endpoint = miner_endpoint.get(&miner).cloned().unwrap_or_default();
        }
        if endpoint.is_empty() || slug.is_empty() {
            return;
        }
        let mut cand = Candidate {
            miner: miner.clone(),
            model_slug: slug,
            endpoint,
            model_hash: hash.clone(),
            min_escrow: esc_of(
                i.get("minEscrow")
                    .or_else(|| o.get("minEscrow"))
                    .or_else(|| o.get("escrow")),
            ),
            max_duration: dur_of(i.get("maxDuration").or_else(|| o.get("maxDuration"))),
            routable: o
                .get("routable")
                .and_then(|v| v.as_bool())
                .unwrap_or(source == "mailbox"),
            source: source.to_string(),
            mailbox_present: false,
            mailbox_min_escrow: None,
            settle_rate: None,
            settled_count: 0.0,
            timeout_count: 0.0,
            recent_paid_at: None,
            capacity_free_slots: o
                .get("capacity_free_slots")
                .and_then(json_f64)
                .or_else(|| o.get("capacityFreeSlots").and_then(json_f64)),
            capacity_fits: o
                .get("capacity_fits")
                .and_then(|v| v.as_bool())
                .or_else(|| o.get("capacityFits").and_then(|v| v.as_bool())),
            blacklisted: false,
            active: None,
            in_progress: busy_of(o, &IN_PROGRESS_KEYS).or_else(|| busy_of(i, &IN_PROGRESS_KEYS)),
            waiting: busy_of(o, &WAITING_KEYS).or_else(|| busy_of(i, &WAITING_KEYS)),
            paid_per_gn: miner_paid_per_gn.get(&miner).copied(),
            cap_gflops: cap_of(o).or_else(|| cap_of(i)).or_else(|| miner_cap_gflops.get(&miner).copied()),
            offer_open_failed: 0.0,
            voided_count: 0.0,
            force_expired: 0.0,
            fraud_upheld: 0.0,
            ready24h: miner_ready24h.get(&miner).copied(),
            endpoint_latency_ms: miner_latency_ms.get(&miner).copied(),
            offer_count: miner_offer_count.get(&miner).copied().unwrap_or(1.0),
            min_escrow_known: true,
            kiyo_vs_model: None,
        };
        // #116: signed-offer terms do not bind bare-open, so a
        // miner whose minEscrow exceeds the scan cap is still
        // bare supply (info-proof enclave pin). Keep rows up to
        // the funded ceiling; offer path gates on escrow_cap.
        if cand.min_escrow <= 0.0 || cand.min_escrow > cap.max(27.0) || cand.max_duration < 600 {
            // Master drops on snapshot terms before enrich; mailbox terms
            // can only replace them for candidates that pass here. (A
            // flopmesh row above cap with a cheaper mailbox offer is
            // still represented by its mailbox row itself.)
            if source != "mailbox" {
                // fall through to enrich: mailbox binding terms may be
                // within cap even when the flopmesh snapshot is not —
                // but the master drops it; keep master behaviour.
                return;
            }
            return;
        }
        if cand.capacity_fits == Some(false) {
            return;
        }
        if cand.capacity_free_slots.map(|v| v <= 0.0).unwrap_or(false) {
            return;
        }
        // Mailbox binding terms for this miner (hash-matched when possible).
        if let Some(rows) = mailbox_by_miner.get(&miner) {
            let matching: Vec<&&Value> = if hash.is_empty() {
                Vec::new()
            } else {
                rows.iter()
                    .filter(|r| {
                        let ri = inner(r);
                        s(ri.get("modelHash").or_else(|| r.get("modelHash"))) == hash
                    })
                    .collect()
            };
            let usable_rows: Vec<&&Value> = if matching.is_empty() {
                rows.iter().collect()
            } else {
                matching
            };
            // Best mailbox row by the master's key.
            let mut best: Option<((i64, i64, f64, i64, f64, f64), &Value)> = None;
            for r in usable_rows {
                let ri = inner(r);
                let esc = esc_of(ri.get("minEscrow"));
                let dur = dur_of(ri.get("maxDuration"));
                let facts = r.get("onChainFacts").cloned().unwrap_or(Value::Null);
                let rel = facts
                    .get("reliability")
                    .cloned()
                    .unwrap_or_else(|| r.get("reliability").cloned().unwrap_or(Value::Null));
                let settled = rel.get("settledCount").and_then(json_f64).unwrap_or(0.0);
                let timeout = rel.get("timeoutCount").and_then(json_f64).unwrap_or(0.0);
                let rate = if settled + timeout > 0.0 {
                    settled / (settled + timeout)
                } else {
                    0.0
                };
                let recent = facts
                    .get("recentPaidSettlementAt")
                    .and_then(json_f64)
                    .or_else(|| rel.get("recentPaidSettlementAt").and_then(json_f64))
                    .map(|v| if v > 1e12 { v / 1000.0 } else { v })
                    .unwrap_or(0.0);
                let usable = esc <= cap && dur >= 600;
                let key = if low_scan {
                    (
                        if usable { 0 } else { 1 },
                        if esc <= 0.5 { 0 } else { 1 },
                        esc,
                        if dur >= 1200 { 0 } else { 1 },
                        -rate,
                        -recent,
                    )
                } else {
                    (
                        if usable { 0 } else { 1 },
                        if dur >= 1200 { 0 } else { 1 },
                        esc,
                        0,
                        -rate,
                        -recent,
                    )
                };
                let better = match &best {
                    None => true,
                    Some((bk, _)) => {
                        key.0 < bk.0
                            || (key.0 == bk.0
                                && (key.1 < bk.1
                                    || (key.1 == bk.1
                                        && (key.2 < bk.2
                                            || (key.2 == bk.2
                                                && (key.3 < bk.3
                                                    || (key.3 == bk.3
                                                        && (key.4 < bk.4
                                                            || (key.4 == bk.4
                                                                && key.5 < bk.5)))))))))
                    }
                };
                if better {
                    best = Some((key, r));
                }
            }
            if let Some((_, r)) = best {
                let ri = inner(r);
                let facts = r.get("onChainFacts").cloned().unwrap_or(Value::Null);
                let rel = facts
                    .get("reliability")
                    .cloned()
                    .unwrap_or_else(|| r.get("reliability").cloned().unwrap_or(Value::Null));
                let settled = rel.get("settledCount").and_then(json_f64).unwrap_or(0.0);
                let timeout = rel.get("timeoutCount").and_then(json_f64).unwrap_or(0.0);
                cand.mailbox_present = !mailbox_stale || source == "mailbox";
                cand.settled_count = settled;
                cand.timeout_count = timeout;
                cand.offer_open_failed = rel
                    .get("offerOpenFailedCount")
                    .and_then(json_f64)
                    .unwrap_or(0.0);
                cand.voided_count = rel.get("voidedCount").and_then(json_f64).unwrap_or(0.0);
                cand.force_expired = rel
                    .get("forceOpenExpiredCount")
                    .and_then(json_f64)
                    .unwrap_or(0.0);
                cand.fraud_upheld = rel.get("fraudUpheld").and_then(json_f64).unwrap_or(0.0);
                cand.settle_rate = if settled + timeout > 0.0 {
                    Some(settled / (settled + timeout))
                } else {
                    None
                };
                cand.recent_paid_at = facts
                    .get("recentPaidSettlementAt")
                    .and_then(json_f64)
                    .or_else(|| rel.get("recentPaidSettlementAt").and_then(json_f64))
                    .map(|v| if v > 1e12 { v / 1000.0 } else { v });
                cand.blacklisted = facts
                    .get("blacklisted")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                cand.active = facts.get("active").and_then(|v| v.as_bool());
                if cand.cap_gflops.is_none() {
                    cand.cap_gflops = cap_of(r).or_else(|| miner_cap_gflops.get(&miner).copied());
                }
                // #111 stale mailbox: reliability facts may inform
                // ranking, but escrow/duration/hash terms of a
                // fresh flopmesh/catalog row are never overwritten.
                if !(mailbox_stale && source != "mailbox") {
                    let mb_esc = esc_of(ri.get("minEscrow"));
                    cand.mailbox_min_escrow = Some(mb_esc);
                    if mb_esc < 999.0 {
                        cand.min_escrow = mb_esc;
                    }
                    let mb_dur = dur_of(ri.get("maxDuration"));
                    if mb_dur > 0 {
                        cand.max_duration = mb_dur;
                    }
                    let mb_hash = s(ri.get("modelHash").or_else(|| r.get("modelHash")));
                    if !mb_hash.is_empty() {
                        cand.model_hash = mb_hash;
                    }
                }
            }
        }
        if cand.min_escrow > cap.max(27.0) || cand.blacklisted || cand.active == Some(false) {
            return;
        }
        out.push(cand);
    };
    for o in flopmesh {
        if o.get("routable").and_then(|v| v.as_bool()).unwrap_or(false) {
            add(o, "flopmesh", &mut out);
        }
    }
    for o in mailbox {
        add(o, "mailbox", &mut out);
    }
    // #109 catalog miners as candidates: mailbox 502 + flopmesh
    // list only ~38 offers starved the fleet while catalog had
    // 389 ready 14B miners (337 with offers>0, 20 Dec). Catalog
    // terms are unknown (minEscrow may be null, no duration):
    // placeholder escrow 0.5 / duration 0, live-offer CLI check
    // still binds before any spend. Reliability/cap from catalog.
    if let Some(cm) = catalog_miners {
        for c in rows_of(cm) {
            let miner = s(c.get("account"));
            let model = s(c.get("model")).to_lowercase();
            if miner.is_empty() || !model.contains("qwen3-14b") { continue; }
            if s(c.get("status")) != "ok" { continue; }
            // #116: offers=0 miners are bare-only supply (no
            // signed offer exists; enclave pinned via info-proof).
            // Offer path skips offer_count==0 catalog rows.
            let endpoint = miner_endpoint.get(&miner).cloned().unwrap_or_default();
            if endpoint.is_empty() { continue; }
            let rel = c.get("reliability").cloned().unwrap_or(Value::Null);
            let settled = rel.get("settled").and_then(json_f64).unwrap_or(0.0);
            let timeouts = rel.get("timeouts").and_then(json_f64).unwrap_or(0.0);
            let esc = c.get("minEscrow").and_then(flop_amount).filter(|v| *v > 0.0).unwrap_or(0.5);
            if esc > cap.max(27.0) { continue; } // #116 bare supply, see add()
            out.push(Candidate {
                miner: miner.clone(),
                model_slug: s(c.get("model")),
                endpoint,
                model_hash: s(c.get("modelHash")),
                min_escrow: esc.max(0.5),
                max_duration: 0,
                routable: true,
                source: "catalog".into(),
                mailbox_present: false,
                mailbox_min_escrow: None,
                settle_rate: if settled + timeouts > 0.0 { Some(settled / (settled + timeouts)) } else { None },
                settled_count: settled,
                timeout_count: timeouts,
                recent_paid_at: None,
                capacity_free_slots: None,
                capacity_fits: None,
                paid_per_gn: miner_paid_per_gn.get(&miner).copied(),
                cap_gflops: cap_of(&c).or_else(|| miner_cap_gflops.get(&miner).copied()),
                offer_open_failed: rel.get("offerOpenFailed").and_then(json_f64).unwrap_or(0.0),
                voided_count: rel.get("voided").and_then(json_f64).unwrap_or(0.0),
                force_expired: rel.get("forceOpenExpired").and_then(json_f64).unwrap_or(0.0),
                fraud_upheld: rel.get("fraudUpheld").and_then(json_f64).unwrap_or(0.0),
                blacklisted: false,
                active: Some(true),
                in_progress: None,
                waiting: None,
                ready24h: miner_ready24h.get(&miner).copied()
                    .or_else(|| c.get("uptime").and_then(|u| u.get("ready24h")).and_then(json_f64)),
                endpoint_latency_ms: miner_latency_ms.get(&miner).copied(),
                offer_count: c.get("offers").and_then(json_f64).unwrap_or(0.0),
                min_escrow_known: c.get("minEscrow").and_then(flop_amount)
                    .map(|v| v > 0.0).unwrap_or(false),
                kiyo_vs_model: None,
            });
        }
    }
    // Dedup by (miner, modelHash or slug) keeping cheaper/longer (master).
    let mut dedup: BTreeMap<(String, String), Candidate> = BTreeMap::new();
    for c in out {
        let key = (
            c.miner.clone(),
            if c.model_hash.is_empty() {
                c.model_slug.clone()
            } else {
                c.model_hash.clone()
            },
        );
        let rank = |s: &str| if mailbox_stale { match s { "flopmesh" => 0, "catalog" => 1, _ => 2 } } else { 0 };
        match dedup.get(&key) {
            Some(old)
                if (rank(&old.source), old.min_escrow, -old.max_duration)
                    <= (rank(&c.source), c.min_escrow, -c.max_duration) => {}
            _ => {
                dedup.insert(key, c);
            }
        }
    }
    dedup.into_values().collect()
}

/// Candidate gates before probe/live-offer: routable, duration>=600,
/// min_escrow<=cap, capacity fits/slots, not blacklisted/inactive.
/// #111 hard tier: rung>=2 or funded sessions only spend
/// validation/open budget on cap>=100k OR reliability>=0.45
/// miners. Low-cap unknown miners capacity-abort / timeout
/// after minutes of validation (0/7 settle post-#109).
/// Unknown cap+reliability fails for hard tier (catalog carries
/// both, so supply remains); friends rung0-1 keep low-cap pool.
pub fn hard_tier_ok_111(c: &Candidate, rung: Option<u8>, funded: bool) -> bool {
    if !(funded || rung.map(|r| r >= 2).unwrap_or(false)) {
        return true;
    }
    c.cap_gflops.map(|v| v >= 100_000.0).unwrap_or(false)
        || c.reliability_score().map(|r| r >= 0.45).unwrap_or(false)
}
/// #114 settle-evidence gate, big rung only (rung>=2, >=10M Gn):
/// 19-20 Dec funded verified>=8: settled scores 0.592-0.652,
/// unsettled 0.518-0.529; cap did not separate (losses
/// 189k/204k). #111 cap-OR-rel>=0.45 passed all three losses.
/// Require composite reliability>=0.55 AND settled>=500 AND
/// cap>=100k. Friends rung0-1 and funded rung<2 keep #111 tier
/// (flopmesh settles 6/7 at score 0.34-0.54 there). Engine
/// falls back to #111 tier when <3 candidates pass, so a thin
/// pool cannot stall earning entirely.
pub fn hard_tier_ok(c: &Candidate, rung: Option<u8>, funded: bool) -> bool {
    if !rung.map(|r| r >= 2).unwrap_or(false) {
        return hard_tier_ok_111(c, rung, funded);
    }
    c.reliability_score().map(|r| r >= 0.55).unwrap_or(false)
        && c.settled_count >= 500.0
        && c.cap_gflops.map(|v| v >= 100_000.0).unwrap_or(false)
}
/// #111 reserved-share: low-cap friend rung0-1 sessions need
/// reserved<=50% of cap; proven high-cap (cap>=300k and
/// reliability>=0.65) exempt — their reserved pool still
/// settles (fast miner evidence 19-20 Dec).
pub fn reserved_share_ok(cap: f64, reserved: f64, cand_cap: Option<f64>, reliability: Option<f64>, rung: Option<u8>, funded: bool) -> bool {
    if cap <= 0.0 || reserved <= 0.0 {
        return true;
    }
    // Reserved ~95% of cap is NORMAL for busy high-cap miners
    // (30 live reservations x rate; live 20 Dec share 0.94-0.95
    // fits=true) — gating funded/rung>=2 on share blocks all.
    // Gate only friends low-cap rung0-1; cap>=300k exempt.
    if cand_cap.map(|v| v >= 300_000.0).unwrap_or(false)
        || reliability.map(|r| r >= 0.65).unwrap_or(false) {
        return true;
    }
    if funded || rung.map(|r| r >= 2).unwrap_or(false) {
        return true;
    }
    reserved / cap <= 0.50
}
/// #115/#116 bare-open (unconsented channel, caller-set terms).
/// Proven agent-06 20 Dec: 12/12 turns, Gn 15.943M, +0.3189
/// voucher, escrow 1.15, fee ~1.18, cycle 59m (38m allowance
/// wait). Signed-offer terms (minEscrow/maxDuration/expiry) do
/// not bind; the on-chain escrow floor does:
///   floor = reservationRate * duration * tariff
/// tariff = unconsentedReservationTariff raw 41335978835 / 1e18
/// (live 20 Dec). Settle allowance = rate * elapsed, so the
/// voucher ceiling per hour is rate * 3600 * 2e-8 = rate*7.2e-5
/// and settle cannot land before target_gn / rate seconds from
/// open regardless of how fast turns finish.
pub const BARE_TARIFF: f64 = 41_335_978_835.0 / 1e18;
pub const BARE_ESCROW_CAP: f64 = 1.5;
pub const BARE_TURNS: usize = 12;
pub const BARE_TARGET_GN: f64 = 15_900_000.0;
pub const BARE_MIN_RATE: f64 = 7_000.0;
pub const BARE_FAST_RATE: f64 = 12_000.0;
pub const VOUCHER_PER_GN: f64 = 2e-8;

#[derive(Debug, Clone, PartialEq)]
pub struct BarePlan {
    pub duration: u32,
    pub escrow: f64,
    pub floor: f64,
    pub allowance_gn: f64,
    /// Seconds from open until allowance covers target Gn.
    pub settle_wait_secs: f64,
    /// Estimated open->settled cycle: max(turn time, allowance
    /// wait) + evidence/close allowance (420s proven ~7m;
    /// close-early overlaps it with the wait, see bridge).
    pub cycle_secs: f64,
    pub expected_voucher: f64,
    pub cost_flop: f64,
    /// Expected voucher per hour (ranking score, #116 EV).
    pub ev_per_hour: f64,
    /// Expected voucher per FLOP spent (fee + tariff payable).
    pub ev_per_flop: f64,
    /// #117 adaptive shape: turns/target sized to this miner's
    /// rate + duration (not the fixed 12t/15.9M #116 shape).
    pub turns: usize,
    pub target_gn: f64,
    /// #117 tier flags (sipalingnode ideas, reimplemented):
    /// effRate>=8000, duration 900-1800, safeMaxV>=0.18.
    pub eff_rate: f64,
    pub tier_ok: bool,
    pub safe_max_v: f64,
}

/// #117 settle margin in blocks (~seconds): max(380, 30% of
/// duration). Evidence/DA/TOPLOC retirement must land inside
/// the channel; the old flat 900s reserve was half an 1800s
/// channel yet too thin for 3600s (30% = 1080).
pub fn settle_margin_blocks(duration_secs: i64) -> i64 {
    380.max((duration_secs as f64 * 0.30).ceil() as i64)
}
/// #117 adaptive Gn target: min(cap allowance inside the
/// settle margin, escrow headroom at pricePerGn, ceiling).
/// price_per_gn is FLOP/Gn (tariff ~2.05e-8); <=0 = unknown,
/// term dropped. Bridge mirrors this with live cap/price.
pub fn adaptive_target_gn(cap_rate: f64, duration_secs: i64, escrow: f64, price_per_gn: f64, ceiling_gn: f64) -> f64 {
    let window = (duration_secs - settle_margin_blocks(duration_secs)).max(0) as f64;
    let mut target = cap_rate.max(0.0) * window;
    if price_per_gn > 0.0 {
        target = target.min(((escrow - 0.02).max(0.0)) / price_per_gn);
    }
    if ceiling_gn > 0.0 {
        target = target.min(ceiling_gn);
    }
    target.max(0.0)
}
/// #117 cheap escrow: minEscrow+0.01, floor 0.5 (faucet refill
/// unlock), ceiling 1.05 where the tariff term allows it.
/// A known miner minimum above 1.05 still binds (open would
/// reject below it) — caller ranks those behind cheap supply.
/// Anti-rollover: escrow above 1.75x expected payable is
/// lockup that buys nothing; reported, not capped below a
/// binding minimum.
pub fn cheap_escrow(min_escrow: f64, min_known: bool, tariff_floor: f64) -> f64 {
    let want = if min_known { (min_escrow + 0.01).max(tariff_floor) } else { tariff_floor };
    let capped = if want <= 1.05 { want } else if min_known && min_escrow > 1.05 { want } else { 1.05 };
    (capped.max(0.5) * 100.0).ceil() / 100.0
}
pub fn anti_rollover_ok(escrow: f64, target_gn: f64) -> bool {
    let payable = target_gn.max(0.0) * VOUCHER_PER_GN;
    escrow <= (1.75 * payable).max(0.5) + 1e-9
}
/// #117 max_tokens A/B arm by attempt: 2x2 factorial with the
/// #116 close-early parity (even attempts), so the 8-vs-256
/// comparison is not confounded with close timing. Same
/// genuine 39.8k dossier either arm.
pub fn max_tokens_ab(attempts: u32) -> u32 {
    if (attempts / 2) % 2 == 1 { 8 } else { 256 }
}

/// Hard bare gate (#114 evidence tier, no soft fallback: bare
/// has no signed-offer race to fall back to, and escrow locks
/// until settle/reclaim). min_escrow / max_duration / mailbox
/// presence deliberately NOT gated — that is the supply bare
/// unlocks. 14B only (full-context dossier shape proven).
pub fn bare_gate_ok(c: &Candidate) -> bool {
    c.is_14b()
        && c.endpoint.starts_with("https://")
        && c.reliability_score().map(|r| r >= 0.55).unwrap_or(false)
        && c.settled_count >= 500.0
        && c.cap_gflops.map(|v| v >= 100_000.0).unwrap_or(false)
        && !c.blacklisted
        && c.fraud_upheld <= 0.0
        && c.active != Some(false)
        && c.capacity_fits != Some(false)
        // #145 fail closed: unknown-min bare opens now get
        // rejected at miner session/open ("deposit too low",
        // evidence-fee minimum 5.9-10) AFTER channel+fee lock.
        && c.min_escrow_known && c.min_escrow <= BARE_ESCROW_CAP
}

/// Size a bare session for a miner with live reservation
/// `rate` (on-chain MinerCapacityReservationRate). Default
/// proven shape duration 3600; fast shape rate>=12000 uses
/// 2400 (A/B: same settle wait, less escrow lockup, tighter
/// expiry). Escrow = floor x1.05 rounded up to cents (proven
/// 1.15 on floors 1.089/1.103), hard cap 1.5; when 3600 busts
/// the cap but 2400 fits with cycle headroom, use 2400.
/// `latency_secs` = expected seconds per turn (own EMA or
/// default), `fee` = live open fee estimate.
/// p_settle shrinks composite reliability toward the gate
/// floor and blends ready24h: backtest 20 Dec on 158 own
/// channel records showed raw rel/ready/cap do NOT predict
/// our settles (AUC 0.41-0.49; latency 0.62), so EV ranking
/// is mechanical (rate/cycle/cost) inside the hard gate,
/// never a claim that reliability predicts settlement.
pub fn bare_plan(c: &Candidate, rate: f64, fee: f64, latency_secs: f64) -> Option<BarePlan> {
    if !bare_gate_ok(c) || rate < BARE_MIN_RATE || fee <= 0.0 {
        return None;
    }
    let lat = if latency_secs > 0.0 { latency_secs } else { 60.0 };
    let rel = c.reliability_score().unwrap_or(0.55).clamp(0.0, 1.0);
    let ready = c.ready24h.unwrap_or(0.8).clamp(0.0, 1.0);
    let p_settle = ((0.55 + 0.45 * rel) * (0.7 + 0.3 * ready) * kiyo_factor(c)).min(0.98);
    // #117 duration search (sipalingnode 900-1800 tier first in
    // effect via EV): shorter channel = lower escrow floor
    // (rate*duration*tariff) and shorter allowance wait, at a
    // smaller adaptive target. Choose max EV/hour subject to
    // turns fitting inside duration-margin and escrow cap.
    // GN_PER_TURN: measured 1.31M @39.8k dossier (#103).
    const GN_PER_TURN: f64 = 1_310_000.0;
    let mut best: Option<BarePlan> = None;
    for duration in [900u32, 1200, 1500, 1800, 2400, 3600] {
        let margin = settle_margin_blocks(duration as i64) as f64;
        let floor = rate * duration as f64 * BARE_TARIFF;
        let need = if c.min_escrow_known { (floor * 1.05).max(c.min_escrow) } else { floor * 1.05 };
        let escrow = (need.max(0.5) * 100.0).ceil() / 100.0;
        if escrow > BARE_ESCROW_CAP { continue; }
        let target = adaptive_target_gn(rate, duration as i64, escrow, 2.05e-8, BARE_TARGET_GN);
        if target < 4.0 * GN_PER_TURN * 0.8 { continue; }
        let turns = ((target / GN_PER_TURN).ceil() as usize).clamp(4, BARE_TURNS);
        let turn_secs = turns as f64 * lat;
        if turn_secs > duration as f64 - margin { continue; }
        let settle_wait = target / rate;
        let cycle_secs = turn_secs.max(settle_wait) + 420.0;
        let expected_voucher = p_settle * target * VOUCHER_PER_GN;
        let cost_flop = fee + p_settle * target * VOUCHER_PER_GN;
        let safe_max_v = target * VOUCHER_PER_GN;
        let plan = BarePlan {
            duration,
            escrow,
            floor,
            allowance_gn: rate * duration as f64,
            settle_wait_secs: settle_wait,
            cycle_secs,
            expected_voucher,
            cost_flop,
            ev_per_hour: expected_voucher / (cycle_secs / 3600.0),
            ev_per_flop: expected_voucher / cost_flop,
            turns,
            target_gn: target,
            eff_rate: rate,
            tier_ok: rate >= 8_000.0 && (900..=1800).contains(&duration) && safe_max_v >= 0.18,
            safe_max_v,
        };
        // Tier plans (eff>=8000, 900-1800, safeMaxV>=0.18)
        // beat non-tier regardless of raw EV: the 15.9M
        // ceiling makes 2400s look equal-EV while locking
        // escrow longer. EV argmax inside each class.
        let better = match &best {
            None => true,
            Some(b) if plan.tier_ok && !b.tier_ok => true,
            Some(b) if b.tier_ok && !plan.tier_ok => false,
            Some(b) => plan.ev_per_hour > b.ev_per_hour,
        };
        if better {
            best = Some(plan);
        }
    }
    best
}

/// Signed-offer EV estimate for the bare-vs-offer mix (#116):
/// same p_settle shrink, rung target, cycle = max(turn time,
/// allowance wait at `rate` when known) + evidence. Unknown
/// rate uses the proven 59m cycle. Bare wins only on higher
/// expected voucher/hour; ties keep the signed path.
pub fn offer_ev_per_hour(c: &Candidate, target_gn: f64, rate: Option<f64>, latency_secs: f64, turns: usize) -> f64 {
    let rel = c.reliability_score().unwrap_or(0.4).clamp(0.0, 1.0);
    let ready = c.ready24h.unwrap_or(0.8).clamp(0.0, 1.0);
    let p_settle = ((0.55 + 0.45 * rel) * (0.7 + 0.3 * ready) * kiyo_factor(c)).min(0.98);
    let lat = if latency_secs > 0.0 { latency_secs } else { 60.0 };
    let wait = rate.filter(|r| *r > 0.0).map(|r| target_gn / r).unwrap_or(2280.0);
    let cycle = (turns as f64 * lat).max(wait) + 420.0;
    p_settle * target_gn * VOUCHER_PER_GN / (cycle / 3600.0)
}

/// #125 (KriptoliaTR 0.1.26 mechanisms, reimplemented): free
/// places = whole extra sessions the miner capacity can still
/// reserve, floor((cap-reserved)/rate). Roomy >=3 places means
/// our open is not racing the last slot (ack/settle leak in the
/// 21-23 Dec audit: 38% opens ack0 on saturated miners).
pub fn free_places(cap: u64, reserved: u64, rate: u64) -> i64 {
    if rate == 0 || cap <= reserved { return 0; }
    ((cap - reserved) / rate) as i64
}
pub fn roomy(free: i64) -> bool { free >= 3 }
/// #125 value tier: expected voucher per FLOP-equivalent cost,
/// cost = escrow + fee + 1 FLOP/hour of cycle time (Kriptolia
/// valueTier shape). p_settle already inside expected_voucher.
pub fn value_tier(expected_voucher: f64, escrow: f64, fee: f64, cycle_secs: f64) -> f64 {
    let cost = escrow.max(0.0) + fee.max(0.0) + (cycle_secs.max(0.0) / 3600.0);
    if cost <= 0.0 { 0.0 } else { expected_voucher.max(0.0) / cost }
}
/// #125 pace: Gn/min the session can actually bank — the lower
/// of allowance pace (rate Gn/s) and turn pace (Gn/turn over
/// latency). Fast-miner scan ordering input, ranking only.
pub fn pace_gn_per_min(rate: f64, latency_secs: f64, gn_per_turn: f64) -> f64 {
    let allowance = rate.max(0.0) * 60.0;
    let turn = if latency_secs > 0.0 { gn_per_turn.max(0.0) * 60.0 / latency_secs } else { allowance };
    allowance.min(turn)
}
/// #125 bare-vs-signed evidence discount: audit 21-23 Dec bare
/// acked settle 30% vs signed 83%; bare EV in the mix is
/// discounted by that ratio so signed wins unless bare is
/// >~2.5x better or no signed supply exists (signed_ev=0).
pub const BARE_EV_DISCOUNT: f64 = 0.40;
/// #126 flop-index soft factor: vs_model 1.0 neutral,
/// 2.0 (his live top ~2.14) -> x1.20 EV, 0 -> x0.80.
/// Unknown = 1.0. Clamped so one unofficial source can
/// never dominate evidence gate / roomy / escrow terms.
pub fn kiyo_factor(c: &Candidate) -> f64 {
    match c.kiyo_vs_model {
        Some(v) if v.is_finite() && v > 0.0 => 0.80 + 0.20 * v.clamp(0.0, 2.0),
        _ => 1.0,
    }
}
pub fn kiyo_factor_vs(vs: Option<f64>) -> f64 {
    match vs {
        Some(v) if v.is_finite() && v > 0.0 => 0.80 + 0.20 * v.clamp(0.0, 2.0), // same as kiyo_factor
        _ => 1.0,
    }
}

pub fn candidate_gate(c: &Candidate, cap: f64) -> Result<(), &'static str> {
    if !c.routable {
        return Err("not routable");
    }
    if c.max_duration < 600 && c.source != "catalog" {
        return Err("duration<600");
    }
    if c.min_escrow > cap {
        return Err("min_escrow>cap");
    }
    if c.capacity_fits == Some(false) {
        return Err("capacity does not fit");
    }
    if c.capacity_free_slots.map(|v| v <= 0.0).unwrap_or(false) {
        return Err("no capacity slots");
    }
    if c.blacklisted {
        return Err("blacklisted (facts)");
    }
    if c.fraud_upheld > 0.0 {
        return Err("fraud upheld (facts)");
    }
    if c.active == Some(false) {
        return Err("inactive (facts)");
    }
    Ok(())
}

/// 32B promotion gate (AirdropKor 2.42x Gn/token, #93): a 32B
/// miner is preferred ONLY when reliability/capacity/context
/// pass — settle rate>=50% on >=500 settled, paid within 30m,
/// calibration cap known >=20000, min escrow <=1.0 (escrow
/// toward min). Unproven 32B (incl. cap~190 broken-calibration
/// cluster) ranks below 14B, never promoted blindly. Catalog
/// now: 27/49 32B pass reliability+cap.
pub fn is_32b(c: &Candidate) -> bool {
    c.model_slug.to_lowercase().contains("32b")
}
pub fn passes_32b(c: &Candidate, now: i64) -> bool {
    is_32b(c)
        && c.settle_rate.map(|r| r >= 0.50).unwrap_or(false)
        && c.settled_count >= 500.0
        && recent_fresh(c, now)
        && c.cap_gflops.map(|v| v >= 20_000.0).unwrap_or(false)
        && c.min_escrow <= 1.0
}
/// Model tier: 0 passing 32B, 1 14B, 2 unproven 32B, 3 other.
pub fn model_tier(c: &Candidate, now: i64) -> i64 {
    if passes_32b(c, now) {
        0
    } else if c.is_14b() {
        1
    } else if is_32b(c) {
        2
    } else {
        3
    }
}
fn recent_fresh(c: &Candidate, now: i64) -> bool {
    c.recent_paid_at
        .map(|t| t > 0.0 && now as f64 - t <= 1800.0)
        .unwrap_or(false)
}
/// Funded sort: mailbox-present, duration>=1200, model tier
/// (passing 32B > 14B > unproven 32B > other, #93),
/// recent-fresh, settle rate, chosen-normal escrow, min escrow, duration.
pub fn sort_funded(cands: &mut [Candidate], now: i64) {
    cands.sort_by(|a, b| {
        b.mailbox_present
            .cmp(&a.mailbox_present)
            .then((b.max_duration >= 1200).cmp(&(a.max_duration >= 1200)))
            .then(model_tier(a, now).cmp(&model_tier(b, now)))
            .then(recent_fresh(b, now).cmp(&recent_fresh(a, now)))
            .then(
                b.reliability_score()
                    .unwrap_or(0.0)
                    .partial_cmp(&a.reliability_score().unwrap_or(0.0))
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
            .then(
                a.min_escrow
                    .max(0.6)
                    .partial_cmp(&b.min_escrow.max(0.6))
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
            .then(
                a.min_escrow
                    .partial_cmp(&b.min_escrow)
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
            .then(b.max_duration.cmp(&a.max_duration))
    });
}
/// Low-balance sort before top-30 truncation (master low_sort_key):
/// mailbox-present, affordable min_escrow first, then duration/model.
pub fn sort_low(cands: &mut [Candidate], now: i64) {
    cands.sort_by(|a, b| {
        b.mailbox_present
            .cmp(&a.mailbox_present)
            .then((b.min_escrow <= 0.5).cmp(&(a.min_escrow <= 0.5)))
            .then(
                a.min_escrow
                    .max(0.5)
                    .partial_cmp(&b.min_escrow.max(0.5))
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
            .then(
                a.min_escrow
                    .partial_cmp(&b.min_escrow)
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
            .then((b.max_duration >= 1200).cmp(&(a.max_duration >= 1200)))
            .then(b.is_14b().cmp(&a.is_14b()))
            .then(recent_fresh(b, now).cmp(&recent_fresh(a, now)))
            .then(
                b.reliability_score()
                    .unwrap_or(0.0)
                    .partial_cmp(&a.reliability_score().unwrap_or(0.0))
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
            .then(b.max_duration.cmp(&a.max_duration))
    });
}
fn model_rank(slug: &str) -> i64 {
    let s = slug.to_lowercase();
    let has = |pat: &str| -> bool {
        // (?<![0-9])pat — not preceded by a digit
        let mut start = 0;
        while let Some(pos) = s[start..].find(pat) {
            let idx = start + pos;
            if idx == 0 || !s.as_bytes()[idx - 1].is_ascii_digit() {
                return true;
            }
            start = idx + 1;
        }
        false
    };
    // Gn/token measured (kvzuobai #3898): 32B ~78 > 14B ~32.2 >
    // 8B 17 > 4B 9 > 1.7B 4 — rank by compute value per attempt.
    if has("32b") {
        0
    } else if has("14b") {
        1
    } else if has("8b") {
        2
    } else if has("4b") {
        3
    } else if s.contains("1.7b") || s.contains("1_7b") {
        4
    } else {
        5
    }
}
/// Low-balance offer-path re-sort (master spend_plan low_key): preference
/// only — every gate still applies per candidate afterwards.
pub fn sort_low_offer(cands: &mut [Candidate], now: i64) {
    let quality = |c: &Candidate| -> i64 {
        let ok = c.settle_rate.map(|r| r >= 0.60).unwrap_or(false)
            && c.settled_count >= 500.0
            && c.recent_paid_at
                .map(|t| t > 0.0 && now as f64 - t <= 1800.0)
                .unwrap_or(false);
        if ok {
            0
        } else {
            1
        }
    };
    cands.sort_by(|a, b| {
        b.mailbox_present
            .cmp(&a.mailbox_present)
            .then((b.min_escrow <= 0.5).cmp(&(a.min_escrow <= 0.5)))
            .then(
                a.min_escrow
                    .partial_cmp(&b.min_escrow)
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
            .then((b.max_duration >= 1200).cmp(&(a.max_duration >= 1200)))
            .then(quality(a).cmp(&quality(b)))
            .then(model_rank(&a.model_slug).cmp(&model_rank(&b.model_slug)))
            .then(
                b.reliability_score()
                    .unwrap_or(0.0)
                    .partial_cmp(&a.reliability_score().unwrap_or(0.0))
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
            .then(b.max_duration.cmp(&a.max_duration))
    });
}

/// Regime-B long sort (17 Dec research): 14B primary (89 offers /
/// 50 miners at duration3600+maxTurns>=64+minEscrow<=1.6 vs 32B
/// ~1 miner), 32B opportunistic second, other models last;
/// capGflopsPerSec>=1000 first, unknown next, known <1000 last
/// (engine gates known <1000 out of long entirely); then
/// duration>=3600, minEscrow<=1.6, settle rate, escrow.
pub fn sort_long_offer(cands: &mut [Candidate], _now: i64) {
    sort_long_offer_fc(cands, _now, false)
}
/// #103 full-context big rungs: 14B first (32B context 16384
/// cannot take the 39.8k dossier), duration>=3600 before
/// reliability so the gated budget is spent on viable miners.
fn rel_bucket(c: &Candidate) -> i64 {
    match c.reliability_score() {
        Some(r) if r >= 0.65 => 0,
        Some(r) if r >= 0.55 => 1,
        Some(_) => 2,
        None => 3,
    }
}
pub fn sort_long_offer_fc(cands: &mut [Candidate], _now: i64, full_context: bool) {
    // #93: passing 32B first (2.42x Gn/token), then 14B, then
    // unproven 32B, then other — same gate as funded sort.
    let model_tier = |c: &Candidate| -> i64 {
        if full_context {
            if c.is_14b() { 0 } else if is_32b(c) { 2 } else { 3 }
        } else { model_tier(c, _now) }
    };
    // #110 graded cap tier: settleable ceiling = rate*(dur-900),
    // rate tracks burst cap (cap75k->rate~2600 cannot settle
    // full-context 2400s 5t; cap167k->rate10488 can). Cheapest-
    // escrow-first picked low-cap miners that capacity-aborted
    // after minutes of CLI validation. High cap first.
    let cap_tier = |c: &Candidate| -> i64 {
        match c.cap_gflops {
            Some(v) if v >= 300_000.0 => 0,
            Some(v) if v >= 150_000.0 => 1,
            Some(v) if v >= 100_000.0 => 2,
            Some(v) if v >= 1000.0 => 3,
            Some(_) => 5,
            None => 4,
        }
    };
    cands.sort_by(|a, b| {
        b.mailbox_present.cmp(&a.mailbox_present)
            .then(model_tier(a).cmp(&model_tier(b)))
            .then((b.max_duration >= 3600).cmp(&(a.max_duration >= 3600)))
            // #114 reliability bucket before cap tier: cap did
            // not separate settles from settle-evidence losses
            // (losses cap 189k/204k ranked ahead of proven).
            .then(rel_bucket(a).cmp(&rel_bucket(b)))
            .then(cap_tier(a).cmp(&cap_tier(b)))
            // #125 roomy: >=3 free slots first inside the
            // evidence bucket (unknown slots neutral, never gated).
            .then((b.capacity_free_slots.map(|v| v >= 3.0).unwrap_or(false))
                .cmp(&(a.capacity_free_slots.map(|v| v >= 3.0).unwrap_or(false))))
            // #126 flop-index 6h score inside evidence bucket
            // (unknown neutral 1.0, never a gate).
            .then(b.kiyo_vs_model.unwrap_or(1.0).partial_cmp(&a.kiyo_vs_model.unwrap_or(1.0)).unwrap_or(std::cmp::Ordering::Equal))
            .then(recent_fresh(b, _now).cmp(&recent_fresh(a, _now)))
            .then((b.min_escrow <= 1.6).cmp(&(a.min_escrow <= 1.6)))
            // atoms_res 19 Dec (escrow buys no vouchers): inside
            // a proven reliability bucket, cheapest min-escrow
            // wins — raw reliability ordering paid 1.15-1.25
            // escrow for work a 0.5-escrow proven miner settles.
            .then(a.min_escrow.partial_cmp(&b.min_escrow).unwrap_or(std::cmp::Ordering::Equal))
            .then(b.reliability_score().unwrap_or(0.0).partial_cmp(&a.reliability_score().unwrap_or(0.0)).unwrap_or(std::cmp::Ordering::Equal))
            .then(b.max_duration.cmp(&a.max_duration))
    });
}

/// Best live mailbox offer from CLI `session offers --json` output.
/// Returns (live_min_escrow, max_duration). Low-balance prefers
/// affordable escrow; funded prefers duration>=1200 then cheap.
pub fn best_live_offer(cli_json: &Value, low_eligible: bool) -> Option<(f64, i64)> {
    best_live_offer_turns(cli_json, low_eligible, 1)
}

/// Multi-turn variant: when min_turns > 1 the signed offer must
/// explicitly grant maxTurns >= min_turns (98/100 live offers
/// grant 1024, 17 Dec 2026); a missing maxTurns field fails
/// closed for multi-turn, never assumed.
pub fn best_live_offer_turns(cli_json: &Value, low_eligible: bool, min_turns: usize) -> Option<(f64, i64)> {
    best_live_offer_full(cli_json, low_eligible, min_turns).map(|(e, d, _)| (e, d))
}
/// Full live terms incl. offer maxTurns (0 when field absent:
/// multi-turn fails closed, long-turn strategy caps at it).
/// Multi-turn picks by HEADROOM first (duration tier 3600 >
/// 2400 > 1200, then maxTurns>=64), escrow second: the old
/// cheapest-first key handed auto/long sessions a 1200s offer
/// from a miner that also had a 3600s offer, and the duration
/// gate then skipped the miner entirely (#95). Single-turn
/// keeps the legacy low/funded keys.
pub fn best_live_offer_full(cli_json: &Value, low_eligible: bool, min_turns: usize) -> Option<(f64, i64, i64)> {
    let offers = rows_of(cli_json);
    let mut best: Option<((i64, i64, f64, i64, i64), f64, i64, i64)> = None;
    for o in &offers {
        let i = inner(o);
        let esc = match i.get("minEscrow").and_then(flop_amount) {
            Some(e) => e,
            None => continue,
        };
        let dur = dur_of(i.get("maxDuration"));
        if esc <= 0.0 || dur < 600 {
            continue;
        }
        // Regime-B long channel: offer must grant
        // maxDuration>=2400 (headroom sort prefers 3600) and
        // minEscrow<=1.6.
        if min_turns >= 17 && (dur < 2400 || esc > 1.6) {
            continue;
        }
        if min_turns > 1 {
            let mt = i.get("maxTurns").and_then(json_f64).unwrap_or(0.0);
            if min_turns >= 17 && mt < 64.0 { continue; }
            if mt < min_turns as f64 {
                continue;
            }
        }
        let mt_val = i.get("maxTurns").and_then(json_f64).unwrap_or(0.0);
        let key = if min_turns > 1 {
            (
                if dur >= 3600 { 0 } else if dur >= 2400 { 1 } else if dur >= 1200 { 2 } else { 3 },
                if mt_val >= 64.0 { 0 } else { 1 },
                esc,
                0,
                -dur,
            )
        } else if low_eligible {
            (
                if esc <= 0.5 { 0 } else { 1 },
                if dur >= 1200 { 0 } else { 1 },
                esc,
                0,
                -dur,
            )
        } else {
            (if dur >= 1200 { 0 } else { 1 }, 0, esc, 0, -dur)
        };
        if best.as_ref().map(|(k, _, _, _)| key < *k).unwrap_or(true) {
            let mt = i.get("maxTurns").and_then(json_f64).unwrap_or(0.0) as i64;
            best = Some((key, esc, dur, mt));
        }
    }
    best.map(|(_, e, d, mt)| (e, d, mt))
}

/// Catalog 14B pick parsing (master catalog_pick): pick + fallbacks[],
/// price{minEscrow,maxDuration,seenAt}, ready24h>=0.55, escrow in
/// (0,cap], duration>=600, dedup by account, sorted ready desc, latency
/// asc, escrow asc, top 5. Catalog price is only a pre-filter (may be
/// stale); live mailbox terms still bind before spend.
#[derive(Debug, Clone, PartialEq)]
pub struct CatalogChoice {
    pub account: String,
    pub origin: String,
    pub model: String,
    pub model_hash: String,
    pub min_escrow: f64,
    pub max_duration: i64,
    pub ready24h: f64,
    pub latency_ms: f64,
    pub in_progress: Option<i64>,
    pub waiting: Option<i64>,
    pub cap_gflops: Option<f64>,
    pub kiyo_vs_model: Option<f64>, // #131 annotated in engine
}
pub fn catalog_choices(d: &Value, cap: f64) -> Vec<CatalogChoice> {
    let mut rows: Vec<Value> = Vec::new();
    if let Some(p) = d.get("pick") {
        if p.is_object() {
            rows.push(p.clone());
        }
    }
    if let Some(f) = d.get("fallbacks").and_then(|v| v.as_array()) {
        rows.extend(f.iter().cloned());
    }
    if rows.is_empty() {
        rows = rows_of(d);
    }
    let mut out: Vec<CatalogChoice> = Vec::new();
    let mut seen: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for c in &rows {
        let account = s(c.get("account").or_else(|| c.get("miner")).or_else(|| c.get("address")));
        let origin = s(c.get("origin").or_else(|| c.get("endpoint")));
        if account.is_empty() || origin.is_empty() || !seen.insert(account.clone()) {
            continue;
        }
        let price = c.get("price").cloned().unwrap_or(Value::Null);
        let esc = price
            .get("minEscrow")
            .and_then(flop_amount)
            .or_else(|| c.get("minEscrow").and_then(flop_amount))
            .or_else(|| c.get("escrow").and_then(flop_amount))
            .unwrap_or(0.0);
        let ready = c.get("ready24h").and_then(json_f64).unwrap_or(0.0);
        let dur = {
            let d = dur_of(price.get("maxDuration").or_else(|| c.get("maxDuration")));
            if d == 0 {
                1200
            } else {
                d
            }
        };
        if ready < 0.55 || esc <= 0.0 || esc > cap || dur < 600 {
            continue;
        }
        out.push(CatalogChoice {
            account,
            origin,
            model: "qwen/qwen3-14b".to_string(),
            model_hash: s(c.get("modelHash")),
            min_escrow: esc,
            max_duration: dur,
            ready24h: ready,
            latency_ms: c.get("latencyMs").and_then(json_f64).unwrap_or(999_999.0),
            in_progress: busy_of(c, &IN_PROGRESS_KEYS),
            waiting: busy_of(c, &WAITING_KEYS),
            kiyo_vs_model: None,
            cap_gflops: c.get("capGflopsPerSec").and_then(json_f64)
                .or_else(|| c.get("calibration").and_then(|x| x.get("capGflopsPerSec")).and_then(json_f64))
                .filter(|v| *v > 0.0),
        });
    }
    out.sort_by(|a, b| {
        b.ready24h
            .partial_cmp(&a.ready24h)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(
                a.latency_ms
                    .partial_cmp(&b.latency_ms)
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
            .then(
                a.min_escrow
                    .partial_cmp(&b.min_escrow)
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
    });
    out.truncate(10); // #109 pick n=10
    out
}

/// Catalog path mailbox-snapshot presence gate (master): any mailbox row
/// for this miner with 0 < minEscrow <= cap. No gated attempt is burned
/// when the catalog miner is absent from the binding index.
pub fn mailbox_snapshot_has(mailbox: &[Value], miner: &str, cap: f64) -> bool {
    mailbox.iter().any(|o| {
        let i = inner(o);
        if s(i.get("miner").or_else(|| o.get("miner"))) != miner {
            return false;
        }
        match i.get("minEscrow").and_then(flop_amount) {
            Some(esc) => esc > 0.0 && esc <= cap,
            None => false,
        }
    })
}

/// Resolve modelHash from flopmesh/mailbox snapshots (master
/// offer_model_hash): slug match wins; a row omitting slug is a fallback.
pub fn resolve_model_hash(
    flopmesh: &[Value],
    mailbox: &[Value],
    miner: &str,
    slug: &str,
) -> String {
    let mut fallback = String::new();
    for rows in [flopmesh, mailbox] {
        for o in rows {
            let i = inner(o);
            if s(i.get("miner").or_else(|| o.get("miner"))) != miner {
                continue;
            }
            let h = s(i.get("modelHash").or_else(|| o.get("modelHash")));
            if h.is_empty() {
                continue;
            }
            let row_slug = s(o
                .get("model_slug")
                .or_else(|| o.get("model"))
                .or_else(|| i.get("model")));
            if slug.is_empty() || row_slug == slug {
                return h;
            }
            if row_slug.is_empty() && fallback.is_empty() {
                fallback = h;
            }
        }
    }
    fallback
}

/// Fresh live-pick force candidate (master spend_plan step 2). The pick
/// is only usable at age<=180s with miner/model/endpoint/escrow present;
/// busy thresholds in_progress>=5 / waiting>=10 skip to the offer path.
#[derive(Debug, Clone, PartialEq)]
pub struct LivePick {
    pub miner: String,
    pub model: String,
    pub endpoint: String,
    pub rpc: String,
    pub min_escrow: f64,
    pub waiting: Option<i64>,
    pub in_progress: Option<i64>,
    pub kiyo_vs_model: Option<f64>,
}
pub fn parse_live_pick(d: &Value) -> Option<LivePick> {
    let miner = s(d.get("miner"));
    let model = s(d.get("model")).to_lowercase();
    let endpoint = s(d.get("endpoint"));
    let esc = d
        .get("min_escrow_flop")
        .and_then(json_f64)
        .or_else(|| d.get("max_flop").and_then(json_f64))?;
    if miner.is_empty() || model.is_empty() || endpoint.is_empty() || esc <= 0.0 {
        return None;
    }
    Some(LivePick {
        miner,
        model,
        endpoint,
        rpc: s(d.get("rpc")),
        min_escrow: esc,
        waiting: d.get("waiting").and_then(json_f64).map(|v| v as i64),
        in_progress: d.get("in_progress").and_then(json_f64).map(|v| v as i64),
        kiyo_vs_model: d.get("kiyo_vs_model").and_then(json_f64).filter(|x| x.is_finite() && *x > 0.0),
    })
}
impl LivePick {
    pub fn busy(&self, max_in_progress: i64, max_waiting: i64) -> bool {
        self.in_progress.map(|v| v >= max_in_progress).unwrap_or(false)
            || self.waiting.map(|v| v >= max_waiting).unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn fixture() -> (Vec<Value>, Vec<Value>) {
        let mailbox = vec![
            json!({"offer":{"miner":"m14","modelHash":"h14","minEscrow":"980000000000000000","maxDuration":1200},"endpoint":"https://m14.example","model":"qwen/qwen3-14b",
                   "onChainFacts":{"active":true,"blacklisted":false,"recentPaidSettlementAt":1765000000,
                                   "reliability":{"settledCount":600,"timeoutCount":40,"recentPaidSettlementAt":1765000000}}}),
            json!({"offer":{"miner":"mcheap","modelHash":"h4","minEscrow":0.5,"maxDuration":900},"endpoint":"https://mc.example","model":"qwen/qwen3-4b"}),
            json!({"offer":{"miner":"mnoep","modelHash":"h4","minEscrow":0.5,"maxDuration":900},"model":"qwen/qwen3-4b"}),
        ];
        let flopmesh = vec![
            json!({"miner":"m14","model":"qwen/qwen3-14b","modelHash":"h14","endpoint":"https://m14.example","minEscrow":0.98,"maxDuration":1200,"routable":true}),
        ];
        (mailbox, flopmesh)
    }
    #[test]
    fn merge_drops_no_endpoint_and_binds_mailbox() {
        let (mb, fm) = fixture();
        let cands = merge_candidates(&mb, &fm, None, None, 2.5, false);
        assert!(cands.iter().all(|c| c.miner != "mnoep"));
        let m14 = cands.iter().find(|c| c.miner == "m14").unwrap();
        assert!(m14.mailbox_present);
        assert!((m14.min_escrow - 0.98).abs() < 1e-9);
        assert_eq!(m14.settled_count, 600.0);
        assert!(m14.settle_rate.unwrap() > 0.93);
        assert!(candidate_gate(m14, 2.5).is_ok());
    }
    #[test]
    fn stale_mailbox_does_not_overwrite_flopmesh_111() {
        let mb = vec![json!({"offer":{"miner":"m1","modelHash":"h14","minEscrow":0.5,"maxDuration":1200},"endpoint":"https://m1.example","model":"qwen/qwen3-14b"})];
        let fm = vec![json!({"miner":"m1","model":"qwen/qwen3-14b","modelHash":"h14","endpoint":"https://m1.example","minEscrow":0.47,"maxDuration":3600,"routable":true})];
        let fresh = merge_candidates_ex(&mb, &fm, None, None, 2.5, false, false);
        assert_eq!(fresh[0].max_duration, 1200, "fresh mailbox binds");
        let stale = merge_candidates_ex(&mb, &fm, None, None, 2.5, false, true);
        assert_eq!(stale.len(), 1);
        assert_eq!(stale[0].source, "flopmesh");
        assert_eq!(stale[0].max_duration, 3600, "stale mailbox must not overwrite fresh duration");
        assert!((stale[0].min_escrow - 0.47).abs() < 1e-9);
        assert!(!stale[0].mailbox_present);
    }
    #[test]
    fn hard_tier_and_reserved_share_111() {
        let (mb, fm) = fixture();
        let mut cands = merge_candidates(&mb, &fm, None, None, 2.5, false);
        let c = &mut cands[0];
        c.cap_gflops = Some(50_000.0); c.settled_count = 10.0; c.timeout_count = 90.0;
        assert!(!hard_tier_ok(c, Some(2), false), "low cap+low rel blocked rung2");
        assert!(hard_tier_ok(c, Some(1), false), "friend rung1 pool kept");
        c.cap_gflops = Some(150_000.0);
        assert!(!hard_tier_ok(c, Some(2), false), "#114 cap alone no longer passes big rung");
        assert!(hard_tier_ok_111(c, Some(2), false), "#111 fallback tier unchanged");
        // Loss profile 20 Dec: score ~0.52, cap 204k -> blocked.
        c.settled_count = 600.0; c.timeout_count = 550.0; c.cap_gflops = Some(204_000.0);
        assert!(!hard_tier_ok(c, Some(2), true), "#114 loss-profile miner blocked");
        // Settled profile: score ~0.60, settled>=500, cap>=100k.
        c.timeout_count = 400.0; c.cap_gflops = Some(150_000.0);
        assert!(hard_tier_ok(c, Some(2), true), "#114 proven miner passes");
        assert!(hard_tier_ok(c, Some(1), false), "friend rung1 pool kept");
        assert!(!reserved_share_ok(100_000.0, 60_000.0, Some(50_000.0), Some(0.3), Some(1), false));
        assert!(reserved_share_ok(400_000.0, 300_000.0, Some(400_000.0), Some(0.8), Some(1), false), "proven high-cap exempt");
    }
    #[test]
    fn merge_catalog_endpoint_discovery() {
        // Mailbox-only signed offer with no endpoint/slug becomes usable
        // via catalog miners (MISTAKES #53: 1 usable -> 39 with endpoints).
        let (mb, fm) = fixture();
        let catalog = json!({"miners":[
            {"account":"mnoep","model":"qwen/qwen3-4b","modelHash":"h4","capGflopsPerSec":73289,
             "endpoints":[{"origin":"https://mnoep.example","status":"ok","model":"qwen/qwen3-4b"}]}
        ]});
        let cands = merge_candidates(&mb, &fm, None, Some(&catalog), 2.5, false);
        let c = cands.iter().find(|c| c.miner == "mnoep").expect("catalog endpoint");
        assert_eq!(c.endpoint, "https://mnoep.example");
        assert!(c.mailbox_present);
        assert_eq!(c.cap_gflops, Some(73289.0), "catalog capGflopsPerSec carried");
        // flopmesh miners override catalog endpoint (fresher)
        let fm_miners = json!({"data":[{"miner":"mnoep","endpoint":"https://fresh.example","model":"qwen/qwen3-4b","modelHash":"h4"}]});
        let cands = merge_candidates(&mb, &fm, Some(&fm_miners), Some(&catalog), 2.5, false);
        // mailbox row carries no endpoint, so discovery map decides
        let c = cands.iter().find(|c| c.miner == "mnoep").unwrap();
        assert_eq!(c.endpoint, "https://fresh.example");
    }
    #[test]
    fn merge_catalog_miners_as_candidates_109() {
        let catalog = json!({"miners":[
            {"account":"cat1","model":"qwen/qwen3-14b","modelHash":"h14","status":"ok","offers":3,
             "capGflopsPerSec":300000,"minEscrow":null,
             "reliability":{"settled":900,"timeouts":100,"offerOpenFailed":50,"voided":0,"forceOpenExpired":0,"fraudUpheld":0},
             "endpoints":[{"origin":"https://cat1.example","status":"ok","model":"qwen/qwen3-14b"}]},
            {"account":"cat2","model":"qwen/qwen3-14b","modelHash":"h14","status":"not-ready","offers":3,
             "endpoints":[{"origin":"https://cat2.example","status":"ok","model":"qwen/qwen3-14b"}]},
            {"account":"cat3","model":"qwen/qwen3-14b","modelHash":"h14","status":"ok","offers":0,
             "endpoints":[{"origin":"https://cat3.example","status":"ok","model":"qwen/qwen3-14b"}]}
        ]});
        let cands = merge_candidates(&[], &[], None, Some(&catalog), 2.5, false);
        // cat2 not-ready dropped; cat3 offers=0 kept as bare-only (#116)
        assert_eq!(cands.len(), 2);
        assert!(cands.iter().any(|c| c.miner == "cat3" && c.offer_count == 0.0));
        assert_eq!(cands[0].source, "catalog");
        assert_eq!(cands[0].max_duration, 0);
        assert!(candidate_gate(&cands[0], 2.5).is_ok());
        assert!(cands[0].reliability_score().unwrap() > 0.85);
    }
    #[test]
    fn merge_low_scan_prefers_affordable_mailbox_terms() {
        let mb = vec![
            json!({"offer":{"miner":"m1","modelHash":"h","minEscrow":0.98,"maxDuration":1200},"endpoint":"https://m1.example","model":"qwen/qwen3-14b"}),
            json!({"offer":{"miner":"m1","modelHash":"h","minEscrow":0.5,"maxDuration":600},"endpoint":"https://m1.example","model":"qwen/qwen3-14b"}),
        ];
        let funded = merge_candidates(&mb, &[], None, None, 2.5, false);
        assert_eq!(funded[0].min_escrow, 0.98, "funded prefers duration>=1200");
        let low = merge_candidates(&mb, &[], None, None, 2.5, true);
        assert_eq!(low[0].min_escrow, 0.5, "low prefers affordable escrow");
    }
    #[test]
    fn sort_funded_14b_first_low_cheap_first() {
        let (mb, fm) = fixture();
        let mut cands = merge_candidates(&mb, &fm, None, None, 2.5, false);
        sort_funded(&mut cands, 1_765_000_000);
        assert_eq!(cands[0].miner, "m14");
        sort_low(&mut cands, 1_765_000_000);
        assert_eq!(cands[0].miner, "mcheap");
    }
    #[test]
    fn sort_32b_only_when_passing() {
        // #93 AirdropKor: passing 32B > 14B > unproven 32B.
        let (mb, fm) = fixture();
        let base = merge_candidates(&mb, &fm, None, None, 2.5, false);
        let m14 = base.iter().find(|c| c.miner == "m14").unwrap().clone();
        let now = 1_765_000_000i64;
        let mut good32 = m14.clone();
        good32.miner = "m32good".into();
        good32.model_slug = "qwen/qwen3-32b-fp8".into();
        good32.settle_rate = Some(0.64);
        good32.settled_count = 2194.0;
        good32.recent_paid_at = Some(now as f64 - 60.0);
        good32.cap_gflops = Some(71588.0);
        good32.min_escrow = 0.5;
        let mut bad32 = good32.clone();
        bad32.miner = "m32bad".into();
        bad32.cap_gflops = Some(190.0); // broken-calibration cluster
        assert!(passes_32b(&good32, now));
        assert!(!passes_32b(&bad32, now));
        let mut cands = vec![bad32, m14, good32];
        sort_funded(&mut cands, now);
        assert_eq!(cands[0].miner, "m32good");
        assert_eq!(cands[1].miner, "m14");
        assert_eq!(cands[2].miner, "m32bad");
    }
    #[test]
    fn gates_and_live_offer() {
        let (mb, fm) = fixture();
        let cands = merge_candidates(&mb, &fm, None, None, 2.5, false);
        let mut bad = cands[0].clone();
        bad.capacity_fits = Some(false);
        assert!(candidate_gate(&bad, 2.5).is_err());
        bad.capacity_fits = None;
        bad.capacity_free_slots = Some(0.0);
        assert!(candidate_gate(&bad, 2.5).is_err());
        let cli = json!({"offers":[
            {"offer":{"minEscrow":0.98,"maxDuration":1200}},
            {"offer":{"minEscrow":0.5,"maxDuration":900}},
            {"offer":{"minEscrow":0.4,"maxDuration":300}}
        ]});
        assert_eq!(best_live_offer(&cli, true), Some((0.5, 900)));
        assert_eq!(best_live_offer(&cli, false), Some((0.98, 1200)));
        // Multi-turn: maxTurns>=N required, missing field fails closed.
        let multi = serde_json::json!({"data":[
            {"offer":{"minEscrow":"460000000000000000","maxDuration":1200,"maxTurns":1}},
            {"offer":{"minEscrow":"980000000000000000","maxDuration":1200,"maxTurns":1024}},
            {"offer":{"minEscrow":"500000000000000000","maxDuration":1200}}
        ]});
        assert_eq!(best_live_offer_turns(&multi, false, 2), Some((0.98, 1200)));
        assert_eq!(best_live_offer_turns(&multi, false, 1), Some((0.46, 1200)));
        // Regime-B long: duration>=3600, maxTurns>=64, minEscrow<=1.6.
        let long = serde_json::json!({"data":[
            {"offer":{"minEscrow":0.49,"maxDuration":1200,"maxTurns":1024}},
            {"offer":{"minEscrow":0.49,"maxDuration":3600,"maxTurns":32}},
            {"offer":{"minEscrow":1.7,"maxDuration":3600,"maxTurns":1024}},
            {"offer":{"minEscrow":0.98,"maxDuration":3600,"maxTurns":64}}
        ]});
        assert_eq!(best_live_offer_full(&long, false, 17), Some((0.98, 3600, 64)));
        assert_eq!(best_live_offer_full(&long, false, 30), Some((0.98, 3600, 64)));
        // Headroom beats cheap for multi-turn (#95): a 3600s
        // offer wins over a cheaper 1200s offer from the same
        // miner, funded and low alike.
        let headroom = serde_json::json!({"data":[
            {"offer":{"minEscrow":0.49,"maxDuration":1200,"maxTurns":1024}},
            {"offer":{"minEscrow":0.98,"maxDuration":3600,"maxTurns":1024}},
            {"offer":{"minEscrow":0.60,"maxDuration":2400,"maxTurns":1024}}
        ]});
        assert_eq!(best_live_offer_full(&headroom, false, 12), Some((0.98, 3600, 1024)));
        assert_eq!(best_live_offer_full(&headroom, true, 12), Some((0.98, 3600, 1024)));
        assert_eq!(best_live_offer_full(&headroom, false, 1), Some((0.49, 1200, 1024)), "single keeps cheap-first");
    }
    #[test]
    fn catalog_real_shape_pick_fallbacks() {
        let d = json!({
            "pick":{"account":"a1","origin":"https://a1","ready24h":0.9,"modelHash":"h14","latencyMs":500,
                    "price":{"minEscrow":"1480000000000000000","maxDuration":1200,"seenAt":"2026-12-14T00:00:00Z"}},
            "fallbacks":[
                {"account":"a2","origin":"https://a2","ready24h":0.4,"price":{"minEscrow":0.8,"maxDuration":1200}},
                {"account":"a3","origin":"https://a3","ready24h":0.95,"price":{"minEscrow":3.0,"maxDuration":1200}},
                {"account":"a1","origin":"https://dup","ready24h":0.99,"price":{"minEscrow":0.6,"maxDuration":1200}},
                {"account":"a4","origin":"https://a4","ready24h":0.8,"latencyMs":100,"price":{"minEscrow":0.98,"maxDuration":900}},
                {"account":"a5","origin":"https://a5","ready24h":0.9,"price":{"minEscrow":0.7,"maxDuration":300}}
            ]});
        let ch = catalog_choices(&d, 2.5);
        assert_eq!(ch.len(), 2, "ready/escrow/duration/dedup filters: {:?}", ch);
        assert_eq!(ch[0].account, "a1");
        assert!((ch[0].min_escrow - 1.48).abs() < 1e-9);
        assert_eq!(ch[0].max_duration, 1200);
        assert_eq!(ch[1].account, "a4");
    }
    #[test]
    fn live_pick_parse_and_busy() {
        let d = json!({"miner":"m1","model":"Qwen/Qwen3-14B","endpoint":"https://m1.example",
                       "rpc":"wss://rpc.example","min_escrow_flop":0.98,"waiting":3,"in_progress":4,
                       "network_open_fee_flop_now":0.09});
        let p = parse_live_pick(&d).unwrap();
        assert_eq!(p.model, "qwen/qwen3-14b");
        assert!(!p.busy(5, 10));
        let busy = parse_live_pick(&json!({"miner":"m1","model":"qwen/qwen3-14b","endpoint":"https://m1",
                                           "max_flop":0.5,"in_progress":5,"waiting":0})).unwrap();
        assert!(busy.busy(5, 10), "in_progress>=5 busy");
        let busy2 = parse_live_pick(&json!({"miner":"m1","model":"qwen/qwen3-14b","endpoint":"https://m1",
                                            "min_escrow_flop":0.5,"waiting":10})).unwrap();
        assert!(busy2.busy(5, 10), "waiting>=10 busy");
        assert!(parse_live_pick(&json!({"miner":"m1"})).is_none());
        assert!(parse_live_pick(&json!({"miner":"m1","model":"x","endpoint":"https://m1","min_escrow_flop":0})).is_none());
    }
    #[test]
    fn mailbox_has_and_resolve_hash() {
        let (mb, fm) = fixture();
        assert!(mailbox_snapshot_has(&mb, "m14", 2.5));
        assert!(!mailbox_snapshot_has(&mb, "absent", 2.5));
        assert!(!mailbox_snapshot_has(&mb, "m14", 0.5), "above cap");
        assert_eq!(resolve_model_hash(&fm, &mb, "m14", "qwen/qwen3-14b"), "h14");
        assert_eq!(resolve_model_hash(&[], &mb, "mcheap", "qwen/qwen3-4b"), "h4");
        assert_eq!(resolve_model_hash(&fm, &mb, "absent", "qwen/qwen3-14b"), "");
    }
    #[test]
    fn composite_reliability_and_fraud_gate() {
        // #98: same lifetime settle rate, but one miner has
        // hundreds of failed opens + voided channels — the
        // composite score must rank it below the clean miner,
        // and upheld fraud is a hard gate. Missing data = None
        // (fail-open, never blocks all sessions).
        let (mb, fm) = fixture();
        let base = merge_candidates(&mb, &fm, None, None, 2.5, false);
        let mut clean = base.iter().find(|c| c.miner == "m14").unwrap().clone();
        clean.settled_count = 400.0;
        clean.timeout_count = 400.0;
        clean.offer_open_failed = 0.0;
        clean.voided_count = 0.0;
        clean.force_expired = 0.0;
        let mut dirty = clean.clone();
        dirty.miner = "mdirty".into();
        dirty.offer_open_failed = 800.0;
        dirty.voided_count = 100.0;
        dirty.force_expired = 50.0;
        assert!((clean.reliability_score().unwrap() - 0.5).abs() < 0.01);
        assert!(dirty.reliability_score().unwrap() < 0.35);
        let mut cands = vec![dirty.clone(), clean.clone()];
        sort_long_offer(&mut cands, 1_765_000_000);
        assert_eq!(cands[0].miner, "m14", "clean miner first in ladder sort");
        dirty.fraud_upheld = 1.0;
        assert_eq!(candidate_gate(&dirty, 2.5), Err("fraud upheld (facts)"));
        let mut nodata = clean.clone();
        nodata.settled_count = 0.0;
        nodata.timeout_count = 0.0;
        assert_eq!(nodata.reliability_score(), None);
        assert!(candidate_gate(&nodata, 2.5).is_ok(), "no data never gates");
    }
    #[test]
    fn bare_plan_proven_shape_and_gates_116() {
        let (mb, fm) = fixture();
        let base = merge_candidates(&mb, &fm, None, None, 2.5, false);
        let mut c = base.iter().find(|c| c.miner == "m14").unwrap().clone();
        c.settled_count = 2000.0; c.timeout_count = 1200.0;
        c.offer_open_failed = 0.0; c.voided_count = 0.0; c.force_expired = 0.0;
        c.cap_gflops = Some(237_107.0); c.ready24h = Some(0.95);
        c.min_escrow = 9.0; c.min_escrow_known = true;
        assert!(!bare_gate_ok(&c), "known minEscrow>cap rejected at miner open, not supply");
        c.min_escrow_known = false; // catalog placeholder: unknown minimum
        assert!(!bare_gate_ok(&c), "#145 unknown minimum rejected: miner deposit-too-low after lock");
        c.min_escrow = 0.5; c.min_escrow_known = true;
        // #117 adaptive shape at proven scale2 rate 7409: the
        // duration search beats the fixed 3600s/15.9M shape on
        // EV/hour with cheaper escrow (floor scales with
        // duration). Exact pick is EV-argmax, assert invariants.
        let plan = bare_plan(&c, 7409.0, 1.18, 60.0).expect("bare plan");
        assert!(plan.duration <= 3600 && plan.escrow <= BARE_ESCROW_CAP);
        assert!(plan.target_gn >= 4_000_000.0 && plan.target_gn <= BARE_TARGET_GN);
        assert!(plan.turns >= 4 && plan.turns <= BARE_TURNS);
        assert!(plan.ev_per_hour > 0.15 && plan.ev_per_hour < 7409.0 * 7.2e-5, "ev/h {}", plan.ev_per_hour);
        // Fast miner: 900-1800 tier, safeMaxV>=0.18, cheap escrow.
        let fast = bare_plan(&c, 12_500.0, 1.18, 45.0).expect("fast plan");
        assert!((900..=1800).contains(&fast.duration), "fast duration {}", fast.duration);
        assert!(fast.tier_ok && fast.safe_max_v >= 0.18, "tier safeMaxV {}", fast.safe_max_v);
        assert!(fast.escrow <= 1.05, "cheap escrow {}", fast.escrow);
        assert!(fast.cycle_secs < plan.cycle_secs);
        // Rate below floor / escrow busting cap at both durations.
        assert!(bare_plan(&c, 6_999.0, 1.18, 60.0).is_none());
        // #117: rate 20000 now fits via short duration (floor
        // scales with duration); absurd rate still busts cap.
        assert!(bare_plan(&c, 20_000.0, 1.18, 30.0).is_some());
        assert!(bare_plan(&c, 60_000.0, 1.18, 30.0).is_none(), "floor busts 1.5 cap");
        // Hard gate: low reliability / settled / cap never bare.
        let mut weak = c.clone(); weak.timeout_count = 4000.0;
        assert!(!bare_gate_ok(&weak));
        let mut few = c.clone(); few.settled_count = 499.0;
        assert!(!bare_gate_ok(&few));
        let mut lowcap = c.clone(); lowcap.cap_gflops = Some(99_999.0);
        assert!(!bare_gate_ok(&lowcap));
        // EV order: higher rate (shorter allowance wait) wins
        // inside the gate; voucher/h ceiling = rate*7.2e-5.
        let slow = bare_plan(&c, 7_100.0, 1.18, 60.0).unwrap();
        assert!(plan.ev_per_hour > slow.ev_per_hour);
        assert!(plan.ev_per_hour < 7409.0 * 7.2e-5);
    }
    #[test]
    fn bare_supply_offers_zero_and_high_minescrow_116() {
        let catalog = json!({"miners":[
            {"account":"bareonly","model":"qwen/qwen3-14b","modelHash":"h14","status":"ok","offers":0,
             "capGflopsPerSec":300000,"minEscrow":9.0,
             "uptime":{"ready24h":0.9},
             "reliability":{"settled":2000,"timeouts":1000,"offerOpenFailed":0,"voided":0,"forceOpenExpired":0,"fraudUpheld":0},
             "endpoints":[{"origin":"https://bareonly.example","status":"ok","model":"qwen/qwen3-14b","latencyMs":500}]}
        ]});
        let cands = merge_candidates(&[], &[], None, Some(&catalog), 2.5, false);
        let c = cands.iter().find(|c| c.miner == "bareonly").expect("offers=0 kept");
        assert_eq!(c.offer_count, 0.0);
        assert_eq!(c.ready24h, Some(0.9));
        assert!(!bare_gate_ok(c), "known catalog minEscrow 9.0 > bare cap: miner would reject open");
        assert!(candidate_gate(c, 2.5).is_err(), "offer path still gates minEscrow");
    }

    #[test]
    fn sipaling117_pure_math() {
        // Margin: max(380, 30% duration).
        assert_eq!(settle_margin_blocks(900), 380);
        assert_eq!(settle_margin_blocks(1800), 540);
        assert_eq!(settle_margin_blocks(3600), 1080);
        // Adaptive target: cap window binds at rate 8000/1800.
        let t = adaptive_target_gn(8000.0, 1800, 1.05, 2.05e-8, 15_900_000.0);
        assert!((t - 8000.0 * 1260.0).abs() < 1.0, "target {t}");
        assert!(t * VOUCHER_PER_GN >= 0.18, "safeMaxV tier");
        // Escrow headroom binds when escrow tiny.
        let t2 = adaptive_target_gn(8000.0, 3600, 0.3, 2.05e-8, 15_900_000.0);
        assert!((t2 - 0.28 / 2.05e-8).abs() < 1.0);
        // Ceiling binds.
        assert_eq!(adaptive_target_gn(50_000.0, 3600, 27.0, 0.0, 15_900_000.0), 15_900_000.0);
        // Cheap escrow: min+0.01, floor 0.5, ceil 1.05, binding min kept.
        assert_eq!(cheap_escrow(0.5, true, 0.34), 0.51);
        assert_eq!(cheap_escrow(0.2, true, 0.34), 0.5);
        assert_eq!(cheap_escrow(0.9, true, 0.34), 0.91);
        assert_eq!(cheap_escrow(2.5, true, 0.34), 2.51);
        assert_eq!(cheap_escrow(9.0, false, 0.34), 0.5);
        // Anti-rollover: 1.75x payable, refill floor exempt.
        assert!(anti_rollover_ok(0.5, 15_000_000.0));
        assert!(!anti_rollover_ok(1.05, 15_000_000.0));
        assert!(anti_rollover_ok(1.05, 40_000_000.0));
        // A/B arms alternate in pairs (factorial vs close-early).
        assert_eq!([0,1,2,3,4].map(max_tokens_ab), [256,256,8,8,256]);
    }
    #[test]
    fn roomy_value_pace_125() {
        assert_eq!(free_places(100_000, 40_000, 10_000), 6);
        assert!(roomy(6) && roomy(3) && !roomy(2));
        assert_eq!(free_places(10_000, 10_000, 5_000), 0);
        assert_eq!(free_places(10_000, 0, 0), 0);
        // Kriptolia shape: 0.340 voucher, escrow .997 fee .943, 36m
        let v = value_tier(0.340, 0.997, 0.943, 2160.0);
        assert!(v > 0.13 && v < 0.15, "{v}");
        assert!(value_tier(0.34, 0.5, 0.1, 2160.0) > v, "cheaper cost wins");
        assert_eq!(pace_gn_per_min(10_000.0, 60.0, 1_310_000.0), 600_000.0);
        assert!(pace_gn_per_min(10_000.0, 180.0, 1_310_000.0) < 600_000.0);
        assert!(BARE_EV_DISCOUNT < 0.5);
    }
    #[test]
    fn kiyo_factor_126_soft_only() {
        let (mb, fm) = fixture();
        let base = merge_candidates(&mb, &fm, None, None, 2.5, false);
        let mut c = base.iter().find(|c| c.miner == "m14").unwrap().clone();
        assert_eq!(kiyo_factor(&c), 1.0, "unknown neutral fail-open");
        c.kiyo_vs_model = Some(1.0); assert!((kiyo_factor(&c)-1.0).abs()<1e-9);
        c.kiyo_vs_model = Some(2.14); assert!((kiyo_factor(&c)-1.20).abs()<1e-9, "clamped top");
        c.kiyo_vs_model = Some(0.0); assert_eq!(kiyo_factor(&c), 1.0, "bad data neutral");
        // EV rises with kiyo, gate unchanged either way.
        c.settled_count=2000.0; c.timeout_count=1200.0;
        c.offer_open_failed=0.0; c.voided_count=0.0; c.force_expired=0.0;
        c.cap_gflops=Some(237_107.0); c.ready24h=Some(0.95);
        c.min_escrow=0.5; c.min_escrow_known=true;
        c.kiyo_vs_model=None;
        let plain = bare_plan(&c, 7409.0, 1.18, 60.0).unwrap();
        c.kiyo_vs_model=Some(2.0);
        let boosted = bare_plan(&c, 7409.0, 1.18, 60.0).unwrap();
        assert!(boosted.ev_per_hour > plain.ev_per_hour);
        assert!(bare_gate_ok(&c));
    }

}
