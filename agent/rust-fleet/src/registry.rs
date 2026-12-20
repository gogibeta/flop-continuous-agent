//! Fleet anti-herding registry: same JSON shape as the shell master
//! ({miner: {agent, expires, claimed_utc}}), flock-equivalent lock file,
//! fail-closed on lock timeout, corrupt file quarantined + rebuilt empty.
use crate::util::{atomic_write_str, iso_utc, FileLock};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct Registry {
    pub path: PathBuf,
    pub max_concurrent: usize,
    pub ttl_secs: i64,
}
impl Registry {
    pub fn new(path: PathBuf, max_concurrent: usize, ttl_secs: i64) -> Self {
        Registry { path, max_concurrent, ttl_secs }
    }
    fn lock_path(&self) -> PathBuf {
        PathBuf::from(format!("{}.lock", self.path.display()))
    }
    fn load(&self, now: i64) -> Map<String, Value> {
        match std::fs::read_to_string(&self.path) {
            Err(_) => Map::new(),
            Ok(text) => match serde_json::from_str::<Value>(&text) {
                Ok(Value::Object(m)) => m
                    .into_iter()
                    .filter(|(_, e)| {
                        e.get("expires")
                            .and_then(crate::util::json_f64)
                            .map(|x| x > now as f64)
                            .unwrap_or(false)
                    })
                    .collect(),
                _ => {
                    // quarantine corrupt registry, rebuild empty (master behaviour)
                    let _ = std::fs::rename(
                        &self.path,
                        format!("{}.corrupt.{}", self.path.display(), now),
                    );
                    Map::new()
                }
            },
        }
    }
    fn save(&self, m: &Map<String, Value>) {
        let _ = atomic_write_str(&self.path, &Value::Object(m.clone()).to_string());
    }
    /// True if a fleet-mate (not me) holds an unexpired claim. Fail-closed
    /// (true) on unreadable/corrupt data, matching fleet_miner_inuse.
    pub fn in_use_by_other(&self, miner: &str, me: &str, now: i64) -> bool {
        match std::fs::read_to_string(&self.path) {
            Err(_) => false,
            Ok(text) => match serde_json::from_str::<Value>(&text) {
                Ok(v) => {
                    let e = v.get(miner).cloned().unwrap_or(Value::Null);
                    let agent = e.get("agent").and_then(|a| a.as_str()).unwrap_or("");
                    !agent.is_empty()
                        && agent != me
                        && e.get("expires")
                            .and_then(crate::util::json_f64)
                            .map(|x| x > now as f64)
                            .unwrap_or(false)
                }
                Err(_) => true,
            },
        }
    }
    /// #103 startup sweep: a daemon restart mid-session killed
    /// the release thread and left a 5400s claim that blocked
    /// agent-01 (parallel=1) for 90 minutes live 19 Dec.
    /// Called only in run mode after single-instance flock.
    /// Clears claims claimed >2700s ago (a live big session
    /// restarted in its last minutes is the accepted risk;
    /// herding only, never double-spend: wallet lock + distinct
    /// miner claim still gate opens).
    pub fn sweep_stale(&self, now: i64) -> usize {
        let _lock = match FileLock::acquire(&self.lock_path(), Duration::from_secs(10), 120) {
            Some(l) => l,
            None => return 0,
        };
        let m = self.load(now);
        let before = m.len();
        let kept: Map<String, Value> = m.into_iter().filter(|(_, e)| {
            e.get("claimed_utc").and_then(|v| v.as_str())
                .and_then(crate::util::parse_iso)
                .map(|t| now - t <= 2700)
                .unwrap_or(false)
        }).collect();
        let removed = before - kept.len();
        if removed > 0 { self.save(&kept); }
        removed
    }
    pub fn active_agents(&self, now: i64) -> Option<std::collections::BTreeSet<String>> {
        match std::fs::read_to_string(&self.path) {
            Err(_) => Some(Default::default()),
            Ok(text) => match serde_json::from_str::<Value>(&text) {
                Ok(Value::Object(m)) => Some(
                    m.values()
                        .filter(|e| {
                            e.get("expires")
                                .and_then(crate::util::json_f64)
                                .map(|x| x > now as f64)
                                .unwrap_or(false)
                        })
                        .filter_map(|e| e.get("agent").and_then(|a| a.as_str()).map(String::from))
                        .collect(),
                ),
                _ => None,
            },
        }
    }
    /// Claim miner for me. Distinct miner per session (including
    /// my own parallel sessions), at most max_concurrent sessions
    /// fleet-wide, at most per_agent_max sessions for me.
    /// Fail-closed on lock timeout.
    pub fn claim(&self, miner: &str, me: &str, now: i64) -> bool {
        self.claim_with_limit(miner, me, now, 1)
    }
    pub fn claim_with_limit(&self, miner: &str, me: &str, now: i64, per_agent_max: usize) -> bool {
        self.claim_with_limit_ttl(miner, me, now, per_agent_max, self.ttl_secs)
    }
    /// Claim with an explicit TTL. Big channels run 2400-3600s
    /// plus close poll (wrapper duration+600); the old fixed
    /// 1900s TTL expired mid-session and voided the distinct-
    /// miner guarantee exactly on big parallel sessions (#96).
    pub fn claim_with_limit_ttl(&self, miner: &str, me: &str, now: i64, per_agent_max: usize, ttl_secs: i64) -> bool {
        if me.is_empty() || miner.is_empty() || per_agent_max == 0 {
            return false;
        }
        let _lock = match FileLock::acquire(&self.lock_path(), Duration::from_secs(10), 120) {
            Some(l) => l,
            None => return false,
        };
        let mut m = self.load(now);
        if m.contains_key(miner) {
            return false; // distinct miner per session, even parallel own
        }
        if m.len() >= self.max_concurrent {
            return false;
        }
        let mine = m.values()
            .filter(|e| e.get("agent").and_then(|a| a.as_str()) == Some(me))
            .count();
        if mine >= per_agent_max {
            return false;
        }
        m.insert(
            miner.to_string(),
            json!({"agent": me, "expires": now + ttl_secs, "claimed_utc": iso_utc(now)}),
        );
        self.save(&m);
        true
    }
    /// #111 extend my validation claim (900s) to session TTL
    /// once prepare succeeds; leaked validation claims expire
    /// in minutes instead of blocking fleet cap for 90m.
    pub fn refresh_claim(&self, miner: &str, me: &str, now: i64, ttl_secs: i64) {
        let _lock = match FileLock::acquire(&self.lock_path(), Duration::from_secs(10), 120) {
            Some(l) => l, None => return,
        };
        let mut m = self.load(now);
        if m.get(miner).and_then(|e| e.get("agent")).and_then(|a| a.as_str()) == Some(me) {
            m.insert(miner.to_string(), json!({"agent": me, "expires": now + ttl_secs, "claimed_utc": iso_utc(now)}));
            self.save(&m);
        }
    }
    pub fn release(&self, miner: &str, me: &str, now: i64) {
        if !self.path.exists() {
            return;
        }
        let _lock = match FileLock::acquire(&self.lock_path(), Duration::from_secs(10), 120) {
            Some(l) => l,
            None => return,
        };
        let mut m = self.load(now);
        if m.get(miner)
            .and_then(|e| e.get("agent"))
            .and_then(|a| a.as_str())
            == Some(me)
        {
            m.remove(miner);
        }
        self.save(&m);
    }
}

pub fn registry_at(root: &Path) -> Registry {
    Registry::new(root.join("flop-fleet-miner-inuse.json"), 8, 1900)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("flop-reg-test-{}", crate::util::rand_u64()));
        std::fs::create_dir_all(&d).unwrap();
        d.join("reg.json")
    }
    #[test]
    fn claim_distinct_and_cap() {
        let r = Registry::new(tmp(), 5, 1900);
        let now = 1_000_000;
        assert!(r.claim("m1", "a1", now));
        assert!(!r.claim("m1", "a2", now), "same miner, other agent");
        assert!(!r.claim("m1", "a1", now), "same miner distinct even for own parallel");
        assert!(r.in_use_by_other("m1", "a2", now));
        assert!(!r.in_use_by_other("m1", "a1", now));
        for i in 2..=5 {
            assert!(r.claim(&format!("m{}", i), &format!("a{}", i), now));
        }
        assert!(!r.claim("m6", "a6", now), "6th concurrent refused");
        r.release("m1", "a1", now);
        assert!(r.claim("m6", "a6", now));
    }
    #[test]
    fn ttl_expiry_and_corrupt() {
        let p = tmp();
        let r = Registry::new(p.clone(), 5, 1900);
        assert!(r.claim("m1", "a1", 1000));
        assert!(r.claim("m1", "a2", 1000 + 1901), "expired claim frees miner");
        std::fs::write(&p, "not json").unwrap();
        assert!(r.in_use_by_other("m1", "a1", 2000), "corrupt = fail-closed in_use");
        assert!(r.claim("m9", "a9", 2000), "claim quarantines + rebuilds");
    }
    #[test]
    fn concurrent_claims_one_winner() {
        let p = tmp();
        let mut handles = Vec::new();
        for i in 0..8 {
            let p = p.clone();
            handles.push(std::thread::spawn(move || {
                let r = Registry::new(p, 5, 1900);
                r.claim("same-miner", &format!("agent-{}", i), 5000)
            }));
        }
        let wins = handles.into_iter().map(|h| h.join().unwrap()).filter(|w| *w).count();
        assert_eq!(wins, 1);
    }

    #[test]
    fn parallel_per_agent_limit_and_fleet_session_cap() {
        let r = Registry::new(tmp(), 8, 1900);
        let now = 2_000_000;
        // funded agent: 3 distinct miners ok, 4th refused, same miner refused
        for m in ["p1","p2","p3"] { assert!(r.claim_with_limit(m, "funded", now, 3)); }
        assert!(!r.claim_with_limit("p4", "funded", now, 3), "per-agent 3 cap");
        assert!(!r.claim_with_limit("p1", "funded", now, 3), "distinct miner");
        // friend limit 1
        assert!(r.claim_with_limit("f1", "friend", now, 1));
        assert!(!r.claim_with_limit("f2", "friend", now, 1));
        // fleet session cap 8 total
        for i in 0..4 { assert!(r.claim_with_limit(&format!("x{}",i), &format!("a{}",i), now, 1)); }
        assert!(!r.claim_with_limit("x9", "a9", now, 1), "fleet 8 session cap");
    }
    #[test]
    fn long_ttl_claim_survives_big_session() {
        // #96: 3600s channel + close poll outlived 1900s TTL.
        let r = Registry::new(tmp(), 8, 1900);
        let now = 3_000_000;
        assert!(r.claim_with_limit_ttl("big", "a1", now, 3, 5400));
        assert!(!r.claim_with_limit_ttl("big", "a2", now + 2000, 3, 5400), "still claimed mid-session");
        assert!(!r.claim_with_limit_ttl("big", "a2", now + 4200, 3, 5400));
        assert!(r.claim_with_limit_ttl("big", "a2", now + 5401, 3, 5400), "expires after TTL");
    }

}
