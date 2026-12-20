//! Automated problem detection (17 Dec 2026 user order: observe
//! all problems proper way, automated system). Pure detector over
//! recent session records + live state; engine writes
//! state/health.json every cycle, logs WARN on change, dashboard
//! surfaces it, 2h check reads it. Actions stay inside existing
//! guards: settle-failure pattern pauses spend 1h (breaker
//! already does 3-consecutive; this catches interleaved pattern),
//! everything else is visibility + existing auto-recovery
//! (miner cooldown/blacklist, RPC failover+stable-first order,
//! reclaim queue, fee-loss/balance guards, prompt fallback).
use serde_json::{json, Value};

pub fn detect(records: &[Value], balance: Option<f64>, parked: f64, nonsettled_fee: f64, now: i64) -> Value {
    let tail: Vec<&Value> = records.iter().rev().take(20).collect();
    let cnt = |f: &dyn Fn(&Value) -> bool| tail.iter().filter(|r| f(r)).count();
    // Structured fields only: stderr_tail carries recovered
    // evidence=none / 429 poll lines from sessions that then
    // settled, which tainted health counts (#96).
    let s = |r: &Value, k: &str| if k=="error" {
        format!("{} {} {}", r.get("error").and_then(|v| v.as_str()).unwrap_or(""),
          r.get("error_class").and_then(|v| v.as_str()).unwrap_or(""),
          r.get("stopped_reason").and_then(|v| v.as_str()).unwrap_or("")).to_lowercase()
      } else { r.get(k).and_then(|v| v.as_str()).unwrap_or("").to_lowercase() };
    let n = |r: &Value, k: &str| r.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0);
    let settle_fail = cnt(&|r| (s(r,"outcome")=="unknown"||s(r,"outcome")=="failed") && n(r,"verified_turns")>0.0
        && !r.get("settlement_pending").and_then(|v| v.as_bool()).unwrap_or(false));
    let toploc = cnt(&|r| s(r,"error").contains("toploc") || s(r,"error").contains("evidence"));
    let ack401 = cnt(&|r| s(r,"error").contains("401") || s(r,"error").contains("unauthorized"));
    let rpc429 = cnt(&|r| s(r,"error").contains("429") || s(r,"error").contains("rps"));
    let expiry = cnt(&|r| s(r,"error").contains("expir"));
    let no_offer = cnt(&|r| s(r,"error").contains("no live signed offer") || s(r,"error").contains("no_live_offer"));
    let disc503 = cnt(&|r| s(r,"error_class")=="discovery_503");
    let settle_stage = cnt(&|r| s(r,"failure_stage")=="settle" && s(r,"outcome")!="settled" && !r.get("settlement_pending").and_then(|v| v.as_bool()).unwrap_or(false));
    let open_unknown = cnt(&|r| s(r,"error").contains("open outcome unknown"));
    let settled = cnt(&|r| s(r,"outcome")=="settled");
    let mut problems: Vec<Value> = vec![];
    let mut add = |code:&str, sev:&str, detail:String, action:&str| problems.push(json!({"code":code,"severity":sev,"detail":detail,"action":action}));
    if settle_fail >= 3 { add("settle_failure_pattern","critical",format!("{settle_fail} verified-but-unsettled in last 20"),"auto-pause spend 1h, reclaim queue recovers escrow"); }
    else if settle_fail >= 1 { add("settle_failure","warn",format!("{settle_fail} verified-but-unsettled in last 20"),"acked-prefix settle + evidence poll; escrow to reclaim"); }
    if toploc > 0 { add("toploc_evidence","warn",format!("{toploc} TOPLOC/evidence errors"),"never force into missing evidence; poll then reclaim"); }
    if ack401 > 0 { add("miner_ack_401","warn",format!("{ack401} ack auth errors"),"session-auth refresh every 5 turns/10min"); }
    if rpc429 >= 2 { add("rpc_429","warn",format!("{rpc429} RPC rate-limit errors"),"stable-first RPC order + failover + 30min re-benchmark"); }
    if expiry >= 2 { add("offer_expiry","warn",format!("{expiry} expiry errors"),"expiry gate head+120, freshest-first sort"); }
    if no_offer >= 5 { add("offer_scarcity","warn",format!("{no_offer} no-live-offer preopens in last 20 (zero burn)"),"miner cooldown rotation; keep cycling"); }
    if open_unknown >= 2 { add("open_unknown","warn",format!("{open_unknown} open-outcome-unknown"),"channel tracked to reclaim, never blind retry"); }
    if disc503 >= 2 { add("discovery_503","warn",format!("{disc503} discovery 503 in last 20"),"miner instant cooldown 30m, no same-round retry"); }
    if settle_stage >= 2 { add("settle_stage_failures","warn",format!("{settle_stage} settle-stage failures in last 20"),"stage blacklist settle>=2 + neighbour domain 6h"); }
    if parked > 0.0 { add("parked_escrow","info",format!("{parked:.3} FLOP parked pending reclaim"),"automatic reclaim at timeout within fee budget"); }
    if nonsettled_fee > 1.0 { add("fee_loss_rising","warn",format!("non-settled fees today {nonsettled_fee:.3}"),"fee-loss budget funded ledger+80%(bal-floor10) cap40 #118, friends min(40,80% bal); balance floor is hard stop"); }
    match balance { None => add("balance_unread","warn","balance unread (never shown as zero)".into(),"retry next cycle, spend blocked on unknown"),
        Some(b) if b < 0.6 => add("balance_low","warn",format!("balance {b:.3}"),"faucet refill queue / dip-queue mode"), _ => {} }
    let status = if problems.iter().any(|p| p["severity"]=="critical") {"critical"}
        else if problems.iter().any(|p| p["severity"]=="warn") {"warn"} else {"ok"};
    json!({"status":status,"checked_epoch":now,"window":tail.len(),
      "counts":{"settled":settled,"settle_fail":settle_fail,"toploc":toploc,"ack401":ack401,"rpc429":rpc429,"expiry":expiry,"no_offer":no_offer,"open_unknown":open_unknown,"discovery_503":disc503,"settle_stage":settle_stage},
      "problems":problems,
      "auto_pause": settle_fail>=3})
}
#[cfg(test)]
mod tests {
    use super::*;
    fn rec(outcome:&str, vt:f64, err:&str)->Value{json!({"outcome":outcome,"verified_turns":vt,"error":err})}
    #[test] fn pattern_pauses() {
        let r=vec![rec("Unknown",15.0,"RequiredToplocEvidenceMissing"),rec("Settled",8.0,""),rec("Unknown",4.0,"401 unauthorized"),rec("Failed",2.0,"x")];
        let h=detect(&r,Some(50.0),2.5,0.5,100);
        assert_eq!(h["status"],"critical"); assert_eq!(h["auto_pause"],true);
        assert_eq!(h["counts"]["toploc"],1); assert_eq!(h["counts"]["ack401"],1);
    }
    #[test] fn pending_and_stderr_taint_do_not_pause() {
        // #96: settlement-pending records and recovered stderr
        // poll lines on settled records never auto-pause.
        let mut r=vec![];
        for _ in 0..3 { r.push(json!({"outcome":"Unknown","verified_turns":9.0,"error_class":"settlement_pending","settlement_pending":true,"failure_stage":"settle"})); }
        r.push(json!({"outcome":"Settled","verified_turns":12.0,"error_class":"opened","stderr_tail":"toploc evidence=none rpc 429 ack 401"}));
        let h=detect(&r,Some(50.0),0.0,0.0,100);
        assert_eq!(h["auto_pause"],false);
        assert_eq!(h["counts"]["settle_fail"],0);
        assert_eq!(h["counts"]["toploc"],0);
    }
    #[test] fn healthy_ok() {
        let r=vec![rec("Settled",20.0,""),rec("Preopen",0.0,"no live signed offer")];
        let h=detect(&r,Some(50.0),0.0,0.0,100);
        assert_eq!(h["status"],"ok"); assert_eq!(h["auto_pause"],false);
    }
    #[test] fn scarcity_and_429_warn() {
        let mut r=vec![]; for _ in 0..5 {r.push(rec("Preopen",0.0,"no live signed offer"));}
        r.push(rec("Preopen",0.0,"429 RPS")); r.push(rec("Preopen",0.0,"429"));
        let h=detect(&r,None,0.0,0.0,100);
        assert_eq!(h["status"],"warn");
    }
}
