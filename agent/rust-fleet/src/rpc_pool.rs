//! RPC pool: periodic (30 min) re-benchmark, fastest-healthy wins.
//! Endpoints come from FLOP_RPC_URLS (comma-separated, env/box-only —
//! keyed URLs never in git/logs; only host is logged). Benchmark:
//! 3x HTTPS chain_getHeader per endpoint, median latency, height lag
//! vs pool max <=5 blocks, >=2 successes = healthy. Current choice is
//! read by engine for every session/reclaim RPC use; failover happens
//! at next benchmark or immediately via mark_bad() on transport error.
use std::sync::RwLock;
use std::time::{Duration, Instant};

static CURRENT: RwLock<Option<String>> = RwLock::new(None);
/// Last benchmark ranking for dashboard (host only, never keyed URL).
static RANKING: RwLock<Option<(i64, Vec<(String, Option<u128>, Option<u64>, usize)>, Option<String>)>> = RwLock::new(None);
pub fn ranking_json() -> serde_json::Value {
    match RANKING.read().unwrap().as_ref() {
        Some((ts, rows, chosen)) => serde_json::json!({
            "benchmark_ts": ts, "chosen_host": chosen,
            "endpoints": rows.iter().map(|(h, ms, ht, ok)| serde_json::json!({"host": h, "median_ms": ms, "height": ht, "ok": ok})).collect::<Vec<_>>(),
        }),
        None => serde_json::json!({"benchmark_ts": null, "chosen_host": null, "endpoints": []}),
    }
}
pub const BENCH_INTERVAL_SECS: u64 = 1800; // 30 minutes, user order

pub fn current(fallback: &str) -> String {
    CURRENT
        .read()
        .unwrap()
        .clone()
        .unwrap_or_else(|| fallback.to_string())
}

pub fn host_of(url: &str) -> String {
    let rest = url.split("://").nth(1).unwrap_or(url);
    rest.split('/').next().unwrap_or(rest).to_string()
}

fn https_of(url: &str) -> String {
    if let Some(r) = url.strip_prefix("wss://") {
        format!("https://{}", r)
    } else if let Some(r) = url.strip_prefix("ws://") {
        format!("http://{}", r)
    } else {
        url.to_string()
    }
}

#[derive(Debug, Clone)]
pub struct Bench {
    pub url: String,
    pub median_ms: Option<u128>,
    pub height: Option<u64>,
    pub ok: usize,
    pub err: usize,
}

fn probe(url: &str) -> (Option<u128>, Option<u64>) {
    let t = Instant::now();
    let out = std::process::Command::new("curl")
        .args([
            "-s",
            "--max-time",
            "8",
            "-H",
            "Content-Type: application/json",
            "-d",
            r#"{"jsonrpc":"2.0","id":1,"method":"chain_getHeader","params":[]}"#,
            &https_of(url),
        ])
        .output();
    let ms = t.elapsed().as_millis();
    match out {
        Ok(o) if o.status.success() => {
            let v: Option<serde_json::Value> = serde_json::from_slice(&o.stdout).ok();
            let h = v
                .as_ref()
                .and_then(|v| v["result"]["number"].as_str().map(|s| s.to_string()))
                .and_then(|s| u64::from_str_radix(s.trim_start_matches("0x"), 16).ok());
            if h.is_some() {
                (Some(ms), h)
            } else {
                (None, None)
            }
        }
        _ => (None, None),
    }
}

pub fn benchmark(urls: &[String]) -> Vec<Bench> {
    urls.iter()
        .map(|u| {
            let mut samples = Vec::new();
            let mut height = None;
            let mut err = 0;
            for _ in 0..3 {
                match probe(u) {
                    (Some(ms), h) => {
                        samples.push(ms);
                        height = h;
                    }
                    _ => err += 1,
                }
            }
            samples.sort_unstable();
            Bench {
                url: u.clone(),
                median_ms: samples.get(samples.len() / 2).copied(),
                height,
                ok: samples.len(),
                err,
            }
        })
        .collect()
}

/// Fastest healthy: >=2 ok, height within 5 of pool max.
pub fn pick(benches: &[Bench]) -> Option<String> {
    let max_h = benches.iter().filter_map(|b| b.height).max()?;
    benches
        .iter()
        .filter(|b| b.ok >= 2 && b.height.map(|h| max_h.saturating_sub(h) <= 5).unwrap_or(false))
        .min_by_key(|b| b.median_ms.unwrap_or(u128::MAX))
        .map(|b| b.url.clone())
}

pub fn run_benchmark(urls: &[String]) -> Option<String> {
    let benches = benchmark(urls);
    let chosen = pick(&benches);
    let ranking: Vec<String> = benches
        .iter()
        .map(|b| {
            format!(
                "{}:{}ms/h{}",
                host_of(&b.url),
                b.median_ms.map(|m| m.to_string()).unwrap_or_else(|| "err".into()),
                b.height.map(|h| h.to_string()).unwrap_or_else(|| "?".into())
            )
        })
        .collect();
    println!(
        "rpc_pool benchmark [{}] chosen={}",
        ranking.join(" "),
        chosen.as_deref().map(host_of).unwrap_or_else(|| "none-keep-current".into())
    );
    if let Some(c) = &chosen {
        *CURRENT.write().unwrap() = Some(c.clone());
    }
    *RANKING.write().unwrap() = Some((
        crate::util::now_epoch(),
        benches.iter().map(|b| (host_of(&b.url), b.median_ms, b.height, b.ok)).collect(),
        chosen.as_deref().map(host_of),
    ));
    chosen
}

/// Spawn 30-min re-benchmark thread (immediate first run).
pub fn spawn(urls: Vec<String>) {
    if urls.len() < 2 {
        return;
    }
    std::thread::spawn(move || loop {
        run_benchmark(&urls);
        std::thread::sleep(Duration::from_secs(BENCH_INTERVAL_SECS));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    fn b(url: &str, ms: Option<u128>, h: Option<u64>, ok: usize) -> Bench {
        Bench { url: url.into(), median_ms: ms, height: h, ok, err: 3 - ok }
    }
    #[test]
    fn pick_fastest_healthy() {
        let v = vec![
            b("wss://a.example/key", Some(80), Some(100), 3),
            b("wss://b.example/key", Some(50), Some(99), 3),
            b("wss://c.example", Some(10), Some(80), 3), // lagging
            b("wss://d.example", Some(5), Some(100), 1), // unhealthy
        ];
        assert_eq!(pick(&v).unwrap(), "wss://b.example/key");
    }
    #[test]
    fn host_redacts_key() {
        assert_eq!(host_of("wss://api.example/secretkey"), "api.example");
        assert_eq!(https_of("wss://x.example/k"), "https://x.example/k");
    }
}
