//! HTTP via curl subprocess (same transport the master claim script uses:
//! it gives HTTPS + HTTP-proxy support without a TLS/async stack, and proxy
//! credentials travel in env, never argv/logs). Plus a fixture transport
//! for tests/simulation and a shared single-flight TTL cache so the fleet
//! polls fee/mailbox once, not 10x.
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: i64,
    pub body: String,
    pub retry_after: i64,
    /// curl process exit code (0 = transport OK). The Node claim bridge
    /// treats any non-zero curl exit as a transport error even if a
    /// partial HTTP response arrived; native faucet does the same.
    pub curl_exit: i32,
}
impl HttpResponse {
    pub fn json(&self) -> Option<Value> {
        serde_json::from_str(self.body.trim()).ok()
    }
}

/// #131 per-endpoint external buffering caps. curl
/// --max-filesize stops the transfer; the reader cap is the
/// belt-and-braces bound if a server lies about length.
pub const MAX_GET_BYTES: usize = 8 * 1024 * 1024; // mailbox/catalog pages
pub const MAX_POST_BYTES: usize = 1024 * 1024; // info-proof etc.
pub const MAX_FAUCET_BYTES: usize = 256 * 1024;
pub trait Transport: Send + Sync {
    fn get(&self, url: &str, timeout_secs: u64) -> Option<HttpResponse>;
    fn post_json(&self, url: &str, body: &Value, timeout_secs: u64) -> Option<HttpResponse>;
}

/// Counting semaphore smoothing child-process bursts on the 1.3 vCPU
/// sandbox: 10 agents cycling together otherwise spawn ~30 curl (or
/// Node bridges, engine-side) at once and throttle. Permits only
/// queue work; request/response semantics are unchanged.
pub struct Semaphore {
    state: Mutex<usize>,
    cond: Condvar,
    max: usize,
}
pub struct SemaphorePermit<'a> {
    sem: &'a Semaphore,
}
impl Semaphore {
    pub fn new(max: usize) -> Self {
        Semaphore { state: Mutex::new(0), cond: Condvar::new(), max: max.max(1) }
    }
    pub fn acquire(&self) -> SemaphorePermit<'_> {
        let mut n = self.state.lock().unwrap();
        while *n >= self.max {
            n = self.cond.wait(n).unwrap();
        }
        *n += 1;
        SemaphorePermit { sem: self }
    }
}
impl Drop for SemaphorePermit<'_> {
    fn drop(&mut self) {
        let mut n = self.sem.state.lock().unwrap();
        *n = n.saturating_sub(1);
        self.sem.cond.notify_one();
    }
}

pub struct CurlTransport {
    /// Proxy for claim-only egress: "user:pass@host:port". Passed via env.
    pub proxy: Option<String>,
    permits: Semaphore,
}
impl Default for CurlTransport {
    fn default() -> Self {
        CurlTransport { proxy: None, permits: Semaphore::new(8) }
    }
}
impl std::fmt::Debug for CurlTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CurlTransport").field("proxy", &self.proxy.is_some()).finish()
    }
}
impl CurlTransport {
    fn run(&self, args: &[String], timeout_secs: u64) -> Option<HttpResponse> {
        let _permit = self.permits.acquire();
        let mut cmd = Command::new("curl");
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if let Some(p) = &self.proxy {
            cmd.env("HTTPS_PROXY", format!("http://{}", p));
            cmd.env("HTTP_PROXY", format!("http://{}", p));
        }
        let mut child = cmd.spawn().ok()?;
        // Drain stdout concurrently: a mailbox page exceeds the 64KB
        // pipe buffer, and polling try_wait without reading would
        // block curl until the deadline kill.
        let mut stdout = child.stdout.take()?;
        let reader = std::thread::spawn(move || {
            crate::session::read_capped(stdout, MAX_GET_BYTES + 64 * 1024)
        });
        let deadline = Instant::now() + Duration::from_secs(timeout_secs + 5);
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) => {
                    if Instant::now() > deadline {
                        let _ = child.kill();
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(_) => return None,
            }
        }
        let _ = child.wait();
        let raw = String::from_utf8_lossy(&reader.join().ok()?).to_string();
        Some(parse_curl_output(&raw))
    }
}
pub fn parse_curl_output(raw: &str) -> HttpResponse {
    parse_curl_output_at(raw, crate::util::now_epoch())
}
pub fn parse_curl_output_at(raw: &str, now_epoch: i64) -> HttpResponse {
    // curl -D - : headers then body; last HTTP block wins (redirects/proxy)
    let sep = if raw.contains("\r\n\r\n") { "\r\n\r\n" } else { "\n\n" };
    let mut hdr = "";
    let mut body = raw;
    let mut offset = 0usize;
    for part in raw.split(sep) {
        if part.starts_with("HTTP/") {
            hdr = part;
            // Short/truncated response (e.g. bare "HTTP/1.1 502" with no
            // header/body separator): body start may lie past the end.
            // Guard it — panic=abort means an indexing panic here kills
            // the whole daemon (#130, 27 Dec 2026).
            let body_start = offset + part.len() + sep.len();
            body = if body_start <= raw.len() {
                &raw[body_start..]
            } else {
                ""
            };
        }
        offset += part.len() + sep.len();
    }
    let status = hdr
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    // Retry-After: delta-seconds OR HTTP-date (bridge handles both).
    let retry_after = hdr
        .lines()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            if !k.trim().eq_ignore_ascii_case("retry-after") {
                return None;
            }
            let v = v.trim();
            if let Ok(n) = v.parse::<i64>() {
                Some(n)
            } else {
                crate::util::parse_http_date(v).map(|t| (t - now_epoch).max(0))
            }
        })
        .unwrap_or(0);
    HttpResponse {
        status,
        body: body.trim().to_string(),
        retry_after,
        curl_exit: 0,
    }
}

/// Escape a value for a curl --config file double-quoted string.
pub fn curl_config_escape(v: &str) -> String {
    v.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Native faucet transport: same curl invocation shape as the Node
/// bridge's curlJson (Accept: application/json, no UA override, -D -,
/// proxy via env) with two hardening differences: the POST body
/// (signature) and the poll bearer receipt travel via stdin, never
/// argv (the bridge puts both in argv, visible in ps). Returns
/// Err(curl_exit) on transport failure, mirroring execFileSync throw.
pub fn curl_faucet(
    method: &str,
    url: &str,
    body_json: Option<&str>,
    bearer: Option<&str>,
    proxy: Option<&str>,
    timeout_secs: u64,
) -> Result<HttpResponse, i32> {
    let mut cmd = Command::new("curl");
    cmd.args([
        "-sS",
        "-m",
        &timeout_secs.to_string(),
        "--max-filesize",
        &MAX_FAUCET_BYTES.to_string(),
        "-D",
        "-",
        "-X",
        method,
        "-H",
        "Accept: application/json",
        "-H",
        "User-Agent: Mozilla/5.0", // #139 claim POST/poll had curl UA (CF edge); /limits already Mozilla
    ]);
    if bearer.is_some() {
        // header via --config on stdin: receipt never in argv
        cmd.args(["--config", "-"]);
    }
    if body_json.is_some() {
        cmd.args(["-H", "Content-Type: application/json", "--data-binary", "@-"]);
    }
    cmd.arg(url)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(p) = proxy {
        cmd.env("HTTPS_PROXY", format!("http://{}", p));
        cmd.env("HTTP_PROXY", format!("http://{}", p));
    }
    let mut child = cmd.spawn().map_err(|_| -1)?;
    if let Some(mut stdin) = child.stdin.take() {
        if let Some(b) = bearer {
            let _ = writeln!(
                stdin,
                "header = \"Authorization: Bearer {}\"",
                curl_config_escape(b)
            );
        }
        if let Some(body) = body_json {
            let _ = stdin.write_all(body.as_bytes());
        }
    }
    // curl -m bounds the wait; drain capped (#131).
    let stdout = child.stdout.take().ok_or(-1)?;
    let reader = std::thread::spawn(move || crate::session::read_capped(stdout, MAX_FAUCET_BYTES + 64 * 1024));
    let status = child.wait().map_err(|_| -1)?;
    let out_stdout = reader.join().map_err(|_| -1)?;
    let exit = status.code().unwrap_or(-1);
    let mut resp = parse_curl_output(&String::from_utf8_lossy(&out_stdout));
    if exit != 0 && resp.status == 0 {
        return Err(exit);
    }
    // #139: curl exit!=0 (e.g. 63 max-filesize on a big CF 502 page)
    // with a parseable HTTP status: keep status/reason, don't discard.
    resp.curl_exit = exit;
    Ok(resp)
}
impl Transport for CurlTransport {
    fn get(&self, url: &str, timeout_secs: u64) -> Option<HttpResponse> {
        self.run(
            &[
                "-sS".into(),
                "-m".into(),
                timeout_secs.to_string(),
                "--max-filesize".into(),
                MAX_GET_BYTES.to_string(),
                "-D".into(),
                "-".into(),
                "-H".into(),
                "User-Agent: Mozilla/5.0".into(),
                "-H".into(),
                "Accept: application/json".into(),
                url.to_string(),
            ],
            timeout_secs,
        )
    }
    fn post_json(&self, url: &str, body: &Value, timeout_secs: u64) -> Option<HttpResponse> {
        let _permit = self.permits.acquire();
        // Body via stdin (--data-binary @-) so signatures never hit argv.
        let mut cmd = Command::new("curl");
        cmd.args([
            "-sS",
            "-m",
            &timeout_secs.to_string(),
            "--max-filesize",
            &MAX_POST_BYTES.to_string(),
            "-D",
            "-",
            "-X",
            "POST",
            "-H",
            "User-Agent: Mozilla/5.0",
            "-H",
            "Content-Type: application/json",
            "--data-binary",
            "@-",
            url,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
        if let Some(p) = &self.proxy {
            cmd.env("HTTPS_PROXY", format!("http://{}", p));
            cmd.env("HTTP_PROXY", format!("http://{}", p));
        }
        let mut child = cmd.spawn().ok()?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(body.to_string().as_bytes());
        }
        let stdout = child.stdout.take()?;
        let reader = std::thread::spawn(move || crate::session::read_capped(stdout, MAX_POST_BYTES + 64 * 1024));
        let _ = child.wait();
        let buf = reader.join().ok()?;
        Some(parse_curl_output(&String::from_utf8_lossy(&buf)))
    }
}

/// Recorded-fixture transport: URL substring -> response. Counts calls so
/// simulation can prove the shared cache collapses fleet polling.
#[derive(Debug, Default)]
pub struct FixtureTransport {
    pub routes: Vec<(String, HttpResponse)>,
    pub calls: Mutex<Vec<String>>,
}
impl FixtureTransport {
    pub fn new(routes: Vec<(String, i64, String)>) -> Self {
        FixtureTransport {
            routes: routes
                .into_iter()
                .map(|(u, s, b)| {
                    (
                        u,
                        HttpResponse {
                            status: s,
                            body: b,
                            retry_after: 0,
                            curl_exit: 0,
                        },
                    )
                })
                .collect(),
            calls: Mutex::new(Vec::new()),
        }
    }
    pub fn call_count(&self) -> usize {
        self.calls.lock().unwrap().len()
    }
    fn lookup(&self, url: &str) -> Option<HttpResponse> {
        self.calls.lock().unwrap().push(url.to_string());
        self.routes
            .iter()
            .find(|(pat, _)| url.contains(pat.as_str()))
            .map(|(_, r)| r.clone())
    }
}
impl Transport for FixtureTransport {
    fn get(&self, url: &str, _t: u64) -> Option<HttpResponse> {
        self.lookup(url)
    }
    fn post_json(&self, url: &str, _b: &Value, _t: u64) -> Option<HttpResponse> {
        self.lookup(url)
    }
}

/// Shared polling cache: one snapshot per key fleet-wide, TTL + single-flight
/// (the fetching thread holds the per-key lock; waiters reuse its result).
pub struct SharedCache {
    inner: Mutex<BTreeMap<String, (Instant, Value)>>,
    locks: Mutex<BTreeMap<String, Arc<Mutex<()>>>>,
}
impl Default for SharedCache {
    fn default() -> Self {
        Self::new()
    }
}
impl SharedCache {
    pub fn new() -> Self {
        SharedCache {
            inner: Mutex::new(BTreeMap::new()),
            locks: Mutex::new(BTreeMap::new()),
        }
    }
    pub fn get_or_fetch<F: FnOnce() -> Option<Value>>(
        &self,
        key: &str,
        ttl: Duration,
        fetch: F,
    ) -> Option<Value> {
        if let Some(v) = self.fresh(key, ttl) {
            return Some(v);
        }
        let lock = {
            let mut locks = self.locks.lock().unwrap();
            locks
                .entry(key.to_string())
                .or_insert_with(|| Arc::new(Mutex::new(())))
                .clone()
        };
        let _guard = lock.lock().unwrap();
        if let Some(v) = self.fresh(key, ttl) {
            return Some(v); // another thread fetched while we waited
        }
        let v = fetch()?;
        self.inner
            .lock()
            .unwrap()
            .insert(key.to_string(), (Instant::now(), v.clone()));
        Some(v)
    }
    fn fresh(&self, key: &str, ttl: Duration) -> Option<Value> {
        let inner = self.inner.lock().unwrap();
        inner
            .get(key)
            .filter(|(t, _)| t.elapsed() < ttl)
            .map(|(_, v)| v.clone())
    }
    pub fn age_secs(&self, key: &str) -> Option<i64> {
        self.inner
            .lock()
            .unwrap()
            .get(key)
            .map(|(t, _)| t.elapsed().as_secs() as i64)
    }
    /// Drop a cached snapshot so the next read refetches. Required after
    /// a session/claim: proven-outcome and grant verification must read
    /// post-action MintFleet values, never the pre-action cache.
    pub fn invalidate(&self, key: &str) {
        self.inner.lock().unwrap().remove(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    #[test]
    fn parse_curl_headers() {
        let raw = "HTTP/2 429\r\nretry-after: 900\r\ncontent-type: application/json\r\n\r\n{\"reason\":\"ip_cooldown\"}";
        let r = parse_curl_output(raw);
        assert_eq!(r.status, 429);
        assert_eq!(r.retry_after, 900);
        assert_eq!(r.json().unwrap()["reason"], "ip_cooldown");
    }
    #[test]
    fn parse_curl_short_truncated_response() {
        // #130: bare status line, no separator — must not panic.
        let r = parse_curl_output("HTTP/1.1 502");
        assert_eq!(r.status, 502);
        assert_eq!(r.body, "");
        let r = parse_curl_output("HTTP/2 503");
        assert_eq!(r.status, 503);
        assert_eq!(r.body, "");
        let r = parse_curl_output("");
        assert_eq!(r.status, 0);
    }
    #[test]
    fn retry_after_http_date_and_config_escape() {
        let raw = "HTTP/2 429\r\nretry-after: Wed, 21 Oct 2015 07:28:00 GMT\r\n\r\n{}";
        let r = parse_curl_output_at(raw, 1_445_412_480 - 90);
        assert_eq!(r.retry_after, 90);
        assert_eq!(curl_config_escape("a\"b\\c"), "a\\\"b\\\\c");
    }
    #[test]
    fn semaphore_caps_concurrency() {
        let sem = Arc::new(Semaphore::new(2));
        let cur = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let peak = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut hs = Vec::new();
        for _ in 0..8 {
            let (sem, cur, peak) = (sem.clone(), cur.clone(), peak.clone());
            hs.push(std::thread::spawn(move || {
                let _p = sem.acquire();
                let n = cur.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                peak.fetch_max(n, std::sync::atomic::Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(30));
                cur.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            }));
        }
        for h in hs { h.join().unwrap(); }
        assert!(peak.load(std::sync::atomic::Ordering::SeqCst) <= 2);
    }
    #[test]
    fn cache_single_flight() {
        let cache = Arc::new(SharedCache::new());
        let fetches = Arc::new(AtomicUsize::new(0));
        let mut hs = Vec::new();
        for _ in 0..10 {
            let c = cache.clone();
            let f = fetches.clone();
            hs.push(std::thread::spawn(move || {
                c.get_or_fetch("fee", Duration::from_secs(30), || {
                    f.fetch_add(1, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(50));
                    Some(serde_json::json!({"fee":0.09}))
                })
            }));
        }
        for h in hs {
            assert!(h.join().unwrap().is_some());
        }
        assert_eq!(fetches.load(Ordering::SeqCst), 1, "10 agents, 1 fetch");
    }
}
