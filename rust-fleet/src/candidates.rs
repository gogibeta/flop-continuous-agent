//! Offer candidate merge/sort/gates ported from offer_scan + spend_plan's
//! offer path: mailbox (300) + flopmesh + catalog endpoint discovery,
//! mailbox-present first, 14B preference, recent-paid freshness, low-balance
//! affordable-first re-sort before truncation.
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
    pub recent_paid_at: Option<f64>,
    pub capacity_free_slots: Option<f64>,
    pub capacity_fits: Option<bool>,
    pub blacklisted: bool,
    pub active: Option<bool>,
}
impl Candidate {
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

pub fn rows_of(d: &Value) -> Vec<Value> {
    if let Some(a) = d.as_array() {
        return a.clone();
    }
    for k in ["data", "offers", "items", "results"] {
        if let Some(a) = d.get(k).and_then(|v| v.as_array()) {
            return a.clone();
        }
    }
    Vec::new()
}

/// Merge mailbox + flopmesh rows with endpoint discovery maps (catalog
/// endpoints first, then flopmesh). Candidates without endpoint or slug are
/// unusable and dropped, exactly as the master.
pub fn merge_candidates(
    mailbox: &[Value],
    flopmesh: &[Value],
    catalog_endpoints: &BTreeMap<String, (String, String)>, // miner -> (origin, slug)
    cap: f64,
) -> Vec<Candidate> {
    let mut miner_endpoint: BTreeMap<String, String> = BTreeMap::new();
    let mut miner_slug: BTreeMap<String, String> = BTreeMap::new();
    let mut hash_slug: BTreeMap<String, String> = BTreeMap::new();
    for (miner, (origin, slug)) in catalog_endpoints {
        miner_endpoint.insert(miner.clone(), origin.clone());
        if !slug.is_empty() {
            miner_slug.insert(miner.clone(), slug.clone());
        }
    }
    for o in flopmesh {
        let i = inner(o);
        let miner = s(i.get("miner").or_else(|| o.get("miner")));
        let slug = s(o.get("model_slug").or_else(|| o.get("model")).or_else(|| i.get("model")));
        let hash = s(i.get("modelHash").or_else(|| o.get("modelHash")));
        if !hash.is_empty() && !slug.is_empty() {
            hash_slug.insert(hash, slug.clone());
        }
        if !miner.is_empty() {
            if let Some(ep) = o.get("endpoint").and_then(|v| v.as_str()) {
                miner_endpoint.entry(miner.clone()).or_insert(ep.to_string());
            }
            if !slug.is_empty() {
                miner_slug.entry(miner).or_insert(slug);
            }
        }
    }
    // mailbox facts by miner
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
        let facts = o.get("facts").cloned().unwrap_or(Value::Null);
        let rel = o.get("reliability").cloned().unwrap_or(Value::Null);
        let settled = rel.get("settledCount").and_then(json_f64).unwrap_or(0.0);
        let timeout = rel.get("timeoutCount").and_then(json_f64).unwrap_or(0.0);
        let rate = if settled + timeout > 0.0 {
            Some(settled / (settled + timeout))
        } else {
            None
        };
        let recent = facts
            .get("recentPaidSettlementAt")
            .and_then(json_f64)
            .or_else(|| rel.get("recentPaidSettlementAt").and_then(json_f64))
            .map(|v| if v > 1e12 { v / 1000.0 } else { v });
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
            settle_rate: rate,
            settled_count: settled,
            recent_paid_at: recent,
            capacity_free_slots: o
                .get("capacity_free_slots")
                .and_then(json_f64)
                .or_else(|| o.get("capacityFreeSlots").and_then(json_f64)),
            capacity_fits: o
                .get("capacity_fits")
                .and_then(|v| v.as_bool())
                .or_else(|| o.get("capacityFits").and_then(|v| v.as_bool())),
            blacklisted: facts
                .get("blacklisted")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            active: facts.get("active").and_then(|v| v.as_bool()),
        };
        // mailbox binding terms for this miner (hash-matched when possible)
        if let Some(rows) = mailbox_by_miner.get(&miner) {
            let matching: Vec<&&Value> = rows
                .iter()
                .filter(|r| {
                    let ri = inner(r);
                    let rh = s(ri.get("modelHash").or_else(|| r.get("modelHash")));
                    hash.is_empty() || rh == hash
                })
                .collect();
            let usable: Vec<(f64, i64, String)> = matching
                .iter()
                .map(|r| {
                    let ri = inner(r);
                    (
                        esc_of(ri.get("minEscrow")),
                        dur_of(ri.get("maxDuration")),
                        s(ri.get("modelHash").or_else(|| r.get("modelHash"))),
                    )
                })
                .filter(|(esc, dur, _)| *esc <= cap && *dur >= 600)
                .collect();
            if let Some(best) = usable.iter().min_by(|a, b| {
                a.0.partial_cmp(&b.0)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then(b.1.cmp(&a.1))
            }) {
                cand.mailbox_present = true;
                cand.mailbox_min_escrow = Some(best.0);
                cand.min_escrow = best.0;
                cand.max_duration = best.1;
                if cand.model_hash.is_empty() {
                    cand.model_hash = best.2.clone();
                }
            }
        }
        out.push(cand);
    };
    for o in flopmesh {
        add(o, "flopmesh", &mut out);
    }
    for o in mailbox {
        add(o, "mailbox", &mut out);
    }
    // dedup by (miner, model_hash, endpoint) keeping mailbox-present first
    out.sort_by(|a, b| b.mailbox_present.cmp(&a.mailbox_present));
    let mut seen = std::collections::BTreeSet::new();
    out.retain(|c| seen.insert((c.miner.clone(), c.model_hash.clone(), c.endpoint.clone())));
    out
}

/// Candidate gates before probe/live-offer: routable, duration>=600,
/// min_escrow<=cap, capacity fits/slots, not blacklisted/inactive.
pub fn candidate_gate(c: &Candidate, cap: f64) -> Result<(), &'static str> {
    if !c.routable {
        return Err("not routable");
    }
    if c.max_duration < 600 {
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
    if c.active == Some(false) {
        return Err("inactive (facts)");
    }
    Ok(())
}

fn recent_fresh(c: &Candidate, now: i64) -> bool {
    c.recent_paid_at
        .map(|t| now as f64 - t <= 1800.0)
        .unwrap_or(false)
}
/// Funded sort: mailbox-present, 14B, recent-fresh, quality, escrow.
pub fn sort_funded(cands: &mut [Candidate], now: i64) {
    cands.sort_by(|a, b| {
        b.mailbox_present
            .cmp(&a.mailbox_present)
            .then(b.is_14b().cmp(&a.is_14b()))
            .then(recent_fresh(b, now).cmp(&recent_fresh(a, now)))
            .then(
                b.settle_rate
                    .unwrap_or(0.0)
                    .partial_cmp(&a.settle_rate.unwrap_or(0.0))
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
/// Low-balance sort: mailbox-present, affordable min_escrow first.
pub fn sort_low(cands: &mut [Candidate], now: i64) {
    cands.sort_by(|a, b| {
        b.mailbox_present
            .cmp(&a.mailbox_present)
            .then(
                a.min_escrow
                    .partial_cmp(&b.min_escrow)
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
            .then(b.is_14b().cmp(&a.is_14b()))
            .then(recent_fresh(b, now).cmp(&recent_fresh(a, now)))
            .then(b.max_duration.cmp(&a.max_duration))
    });
}

/// Best live mailbox offer from CLI `session offers --json` output.
/// Returns (live_min_escrow, max_duration). Low-balance prefers
/// affordable escrow; funded prefers duration>=1200 then cheap.
pub fn best_live_offer(cli_json: &Value, low_eligible: bool) -> Option<(f64, i64)> {
    let offers = rows_of(cli_json);
    let mut best: Option<((i64, f64, i64, i64), f64, i64)> = None;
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
        let key = if low_eligible {
            (
                if esc <= 0.5 { 0 } else { 1 },
                esc,
                if dur >= 1200 { 0 } else { 1 },
                -dur,
            )
        } else {
            (if dur >= 1200 { 0 } else { 1 }, esc, 0, -dur)
        };
        if best.as_ref().map(|(k, _, _)| key < *k).unwrap_or(true) {
            best = Some((key, esc, dur));
        }
    }
    best.map(|(_, e, d)| (e, d))
}

/// Catalog 14B pick parsing: ready24h>=0.55, escrow in (0,cap], duration>=600,
/// sorted ready desc, latency asc, escrow asc; up to 3 gated candidates.
#[derive(Debug, Clone, PartialEq)]
pub struct CatalogChoice {
    pub account: String,
    pub origin: String,
    pub model: String,
    pub model_hash: String,
    pub min_escrow: f64,
    pub ready24h: f64,
    pub latency_ms: f64,
}
pub fn catalog_choices(d: &Value, cap: f64) -> Vec<CatalogChoice> {
    let rows = rows_of(d);
    let mut out = Vec::new();
    for c in &rows {
        let account = s(c.get("account").or_else(|| c.get("miner")).or_else(|| c.get("address")));
        let origin = s(c.get("origin").or_else(|| c.get("endpoint")));
        let ready = c.get("ready24h").and_then(json_f64).unwrap_or(0.0);
        let esc = c
            .get("minEscrow")
            .and_then(flop_amount)
            .or_else(|| c.get("escrow").and_then(flop_amount))
            .or_else(|| {
                c.get("price")
                    .and_then(|p| p.get("minEscrow"))
                    .and_then(flop_amount)
            })
            .unwrap_or(0.0);
        let dur = dur_of(c.get("maxDuration"));
        if account.is_empty() || origin.is_empty() || ready < 0.55 || esc <= 0.0 || esc > cap {
            continue;
        }
        if dur > 0 && dur < 600 {
            continue;
        }
        out.push(CatalogChoice {
            account,
            origin,
            model: "qwen/qwen3-14b".to_string(),
            model_hash: s(c.get("modelHash")),
            min_escrow: esc,
            ready24h: ready,
            latency_ms: c.get("latencyMs").and_then(json_f64).unwrap_or(999_999.0),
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
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn fixture() -> (Vec<Value>, Vec<Value>) {
        let mailbox = vec![
            json!({"offer":{"miner":"m14","modelHash":"h14","minEscrow":"980000000000000000","maxDuration":1200},"endpoint":"https://m14.example","model":"qwen/qwen3-14b"}),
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
        let cands = merge_candidates(&mb, &fm, &BTreeMap::new(), 2.5);
        assert!(cands.iter().all(|c| c.miner != "mnoep"));
        let m14 = cands.iter().find(|c| c.miner == "m14").unwrap();
        assert!(m14.mailbox_present);
        assert!((m14.min_escrow - 0.98).abs() < 1e-9);
        assert!(candidate_gate(m14, 2.5).is_ok());
    }
    #[test]
    fn sort_funded_14b_first_low_cheap_first() {
        let (mb, fm) = fixture();
        let mut cands = merge_candidates(&mb, &fm, &BTreeMap::new(), 2.5);
        sort_funded(&mut cands, 1_765_000_000);
        assert_eq!(cands[0].miner, "m14");
        sort_low(&mut cands, 1_765_000_000);
        assert_eq!(cands[0].miner, "mcheap");
    }
    #[test]
    fn gates_and_live_offer() {
        let (mb, fm) = fixture();
        let cands = merge_candidates(&mb, &fm, &BTreeMap::new(), 2.5);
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
    }
    #[test]
    fn catalog_filter_sort() {
        let d = json!({"data":[
            {"account":"a1","origin":"https://a1","ready24h":0.9,"minEscrow":1.48,"maxDuration":1200,"latencyMs":500},
            {"account":"a2","origin":"https://a2","ready24h":0.4,"minEscrow":0.8,"maxDuration":1200},
            {"account":"a3","origin":"https://a3","ready24h":0.95,"minEscrow":3.0,"maxDuration":1200}
        ]});
        let ch = catalog_choices(&d, 2.5);
        assert_eq!(ch.len(), 1);
        assert_eq!(ch[0].account, "a1");
    }
}
