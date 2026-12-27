//! Small std-only helpers: UTC time, atomic writes, lock files, SHA-256,
//! base64, randomness. SHA-256/base64 are implemented here (and unit-tested
//! against known vectors) so the dependency surface stays serde-only.
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub fn now_epoch() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Civil-from-days (Howard Hinnant's algorithm), proleptic Gregorian.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let mp = if m > 2 { m - 3 } else { m + 9 } as u64;
    let doy = (153 * mp + 2) / 5 + d as u64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

pub fn iso_utc(epoch: i64) -> String {
    let days = epoch.div_euclid(86_400);
    let secs = epoch.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        y,
        m,
        d,
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60
    )
}
/// ISO-8601 UTC with milliseconds, JS Date.toISOString() shape
/// (claim-file nextAt/updatedAt parity with the Node bridge).
pub fn iso_ms(epoch_ms: i64) -> String {
    let secs = epoch_ms.div_euclid(1000);
    let ms = epoch_ms.rem_euclid(1000);
    let base = iso_utc(secs);
    format!("{}.{:03}Z", &base[..base.len() - 1], ms)
}
/// Parse an HTTP-date (IMF-fixdate, e.g. "Wed, 21 Oct 2015 07:28:00 GMT")
/// to epoch secs. Retry-After may be a date, not just seconds (the Node
/// bridge handles both; native must too).
pub fn parse_http_date(s: &str) -> Option<i64> {
    let months = ["Jan","Feb","Mar","Apr","May","Jun","Jul","Aug","Sep","Oct","Nov","Dec"];
    let parts: Vec<&str> = s.trim().split_whitespace().collect();
    // [Wed,] 21 Oct 2015 07:28:00 GMT
    let p: &[&str] = if parts.len() == 6 { &parts[1..] } else if parts.len() == 5 { &parts[..] } else { return None };
    let d: u32 = p[0].parse().ok()?;
    let mo = months.iter().position(|m| *m == p[1])? as u32 + 1;
    let y: i64 = p[2].parse().ok()?;
    let hms: Vec<&str> = p[3].split(':').collect();
    if hms.len() != 3 { return None; }
    let (h, mi, se): (i64, i64, i64) = (hms[0].parse().ok()?, hms[1].parse().ok()?, hms[2].parse().ok()?);
    Some(days_from_civil(y, mo, d) * 86_400 + h * 3600 + mi * 60 + se)
}
/// Char-boundary-safe prefix: first `n` chars, never a byte slice
/// through a multibyte char (#131: external strings under
/// panic=abort — catalog account / miner / sig_hash).
pub fn truncate_chars(s: &str, n: usize) -> &str {
    match s.char_indices().nth(n) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}
pub fn date_utc(epoch: i64) -> String {
    let (y, m, d) = civil_from_days(epoch.div_euclid(86_400));
    format!("{:04}-{:02}-{:02}", y, m, d)
}
/// Parse `YYYY-MM-DDTHH:MM:SS[.fff][Z|+HH:MM]` (and bare dates) to epoch secs.
pub fn parse_iso(s: &str) -> Option<i64> {
    let s = s.trim();
    if s.len() < 10 {
        return None;
    }
    let y: i64 = s.get(0..4)?.parse().ok()?;
    let mo: u32 = s.get(5..7)?.parse().ok()?;
    let d: u32 = s.get(8..10)?.parse().ok()?;
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) {
        return None;
    }
    let mut secs = days_from_civil(y, mo, d) * 86_400;
    if s.len() >= 19 && (s.as_bytes()[10] == b'T' || s.as_bytes()[10] == b' ') {
        let h: i64 = s.get(11..13)?.parse().ok()?;
        let mi: i64 = s.get(14..16)?.parse().ok()?;
        let se: i64 = s.get(17..19)?.parse().ok()?;
        secs += h * 3600 + mi * 60 + se;
        // timezone offset (#131: .get + digit/range validation —
        // byte-slicing external tz text panicked on multibyte).
        let rest = s.get(19..)?;
        if let Some(pos) = rest.rfind(['+', '-']) {
            let off = &rest[pos..];
            let oh_s = off.get(1..3)?;
            let om_s = off.get(4..6)?;
            if off.as_bytes().get(3) != Some(&b':')
                || !oh_s.bytes().all(|b| b.is_ascii_digit())
                || !om_s.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            let oh: i64 = oh_s.parse().ok()?;
            let om: i64 = om_s.parse().ok()?;
            if oh > 23 || om > 59 {
                return None;
            }
            let delta = oh * 3600 + om * 60;
            if off.starts_with('+') { secs -= delta; } else { secs += delta; }
        }
    }
    Some(secs)
}

pub fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    // Unique tmp per call: concurrent daemon threads writing the same
    // state path must not share (and rename away) one tmp file.
    let tmp = path.with_extension(format!("tmp.{}.{}", std::process::id(), rand_u64()));
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all().ok();
    }
    fs::rename(&tmp, path)
}
/// Atomic write with mode 0600 (claim file holds the receipt bearer
/// token; bridge saveClaim writes 0600). Tmp file is created 0600 so
/// the secret is never briefly world-readable before rename.
pub fn atomic_write_mode600(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("tmp.{}.{}", std::process::id(), rand_u64()));
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all().ok();
    }
    fs::rename(&tmp, path)?;
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    Ok(())
}
pub fn atomic_write_str(path: &Path, s: &str) -> std::io::Result<()> {
    atomic_write(path, s.as_bytes())
}
/// Atomic write only when content differs. State/snapshot files are
/// rewritten every cycle fleet-wide; unchanged content (balances,
/// shared offer snapshots, decisions) should not cost a create+fsync+
/// rename under proot. Returns true when a write happened. Callers
/// whose file mtime is a heartbeat must keep using atomic_write_str.
pub fn atomic_write_if_changed(path: &Path, bytes: &[u8]) -> std::io::Result<bool> {
    if let Ok(existing) = fs::read(path) {
        if existing == bytes {
            return Ok(false);
        }
    }
    atomic_write(path, bytes)?;
    Ok(true)
}
pub fn atomic_write_str_if_changed(path: &Path, s: &str) -> std::io::Result<bool> {
    atomic_write_if_changed(path, s.as_bytes())
}
/// Atomic rename without fsync, for telemetry/status/snapshot files.
/// Rename atomicity is retained (readers never see a torn file); only
/// OS-crash durability is relaxed. Money/nonce/attempt state must keep
/// using the fsync'd atomic_write path.
pub fn atomic_write_fast(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("tmp.{}.{}", std::process::id(), rand_u64()));
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, path)
}
pub fn atomic_write_fast_if_changed(path: &Path, bytes: &[u8]) -> std::io::Result<bool> {
    if let Ok(existing) = fs::read(path) {
        if existing == bytes {
            return Ok(false);
        }
    }
    atomic_write_fast(path, bytes)?;
    Ok(true)
}
pub fn atomic_write_str_fast_if_changed(path: &Path, s: &str) -> std::io::Result<bool> {
    atomic_write_fast_if_changed(path, s.as_bytes())
}
pub fn read_trim(path: &Path) -> String {
    fs::read_to_string(path)
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}
pub fn file_age_secs(path: &Path, now: i64) -> i64 {
    match fs::metadata(path).and_then(|m| m.modified()) {
        Ok(t) => match t.duration_since(UNIX_EPOCH) {
            Ok(d) => now - d.as_secs() as i64,
            Err(_) => 999_999,
        },
        Err(_) => 999_999,
    }
}

/// Real flock(2) advisory locks — the same mechanism the shell master
/// uses (`flock -w 10 <file> ...`, daemon `flock -n 9`). This matters
/// for migration: an O_EXCL existence lock does NOT interlock with a
/// shell process holding flock(2) on the same path, so registry /
/// cooled / outcomes / known_channels writers could race across the
/// shell<->Rust boundary. flock is released by the kernel when the
/// holding fd closes (process death included), so there is no stale
/// lock to break and the lock file itself is never unlinked (unlinking
/// would let a waiter lock a different inode than the holder).
/// Rust std opens files O_CLOEXEC, so wrapper/claim/reclaim children
/// never inherit (and thus never hold) a daemon lock — the shell
/// master's `9>&-` trap, handled by construction.
#[cfg(unix)]
mod flock_ffi {
    use std::os::unix::io::AsRawFd;
    extern "C" {
        fn flock(fd: i32, operation: i32) -> i32;
    }
    pub const LOCK_EX: i32 = 2;
    pub const LOCK_NB: i32 = 4;
    pub fn try_lock(f: &std::fs::File) -> bool {
        unsafe { flock(f.as_raw_fd(), LOCK_EX | LOCK_NB) == 0 }
    }
}
fn open_lock_file(path: &Path) -> Option<fs::File> {
    if let Some(p) = path.parent() {
        let _ = fs::create_dir_all(p);
    }
    fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .ok()
}

/// Short-held mutual-exclusion lock (`flock -w <wait>` equivalent).
/// `stale_secs` is retained for call-site compatibility and ignored:
/// flock has no stale state.
#[allow(dead_code)] // path kept for diagnostics
pub struct FileLock {
    _file: fs::File,
    pub path: PathBuf,
}
impl FileLock {
    pub fn acquire(path: &Path, wait: Duration, _stale_secs: i64) -> Option<FileLock> {
        let file = open_lock_file(path)?;
        let deadline = std::time::Instant::now() + wait;
        loop {
            if flock_ffi::try_lock(&file) {
                return Some(FileLock {
                    _file: file,
                    path: path.to_path_buf(),
                });
            }
            if std::time::Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// Lifetime single-instance daemon lock (`flock -n` equivalent): a
/// second holder fails immediately instead of overlapping. Hold for
/// the daemon's whole life; dropping releases it.
#[allow(dead_code)] // path kept for diagnostics
pub struct DaemonLock {
    _file: fs::File,
    pub path: PathBuf,
}
impl DaemonLock {
    pub fn try_acquire(path: &Path) -> Option<DaemonLock> {
        let file = open_lock_file(path)?;
        if flock_ffi::try_lock(&file) {
            Some(DaemonLock {
                _file: file,
                path: path.to_path_buf(),
            })
        } else {
            None
        }
    }
}

/// xorshift64* seeded from time+pid+counter. Not cryptographic; used for
/// jitter, proxy choice and probe challenges' non-secret randomness only.
/// (Probe challenge bytes come from /dev/urandom when available.)
pub fn rand_u64() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static CTR: AtomicU64 = AtomicU64::new(0);
    let c = CTR.fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed);
    let mut x = (now_ms() as u64)
        ^ ((std::process::id() as u64) << 32)
        ^ c
        ^ 0x2545_F491_4F6C_DD1D;
    if x == 0 {
        x = 0x1234_5678_9ABC_DEF0;
    }
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    x.wrapping_mul(0x2545_F491_4F6C_DD1D)
}
pub fn rand_below(n: usize) -> usize {
    if n == 0 {
        0
    } else {
        (rand_u64() % n as u64) as usize
    }
}
pub fn urandom_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    if let Ok(mut f) = fs::File::open("/dev/urandom") {
        use std::io::Read;
        if f.read_exact(&mut buf).is_ok() {
            return buf.iter().map(|b| format!("{:02x}", b)).collect();
        }
    }
    (0..bytes)
        .map(|_| format!("{:02x}", (rand_u64() & 0xff) as u8))
        .collect()
}

// ---- SHA-256 (FIPS 180-4), for the dashboard salt$sha256(salt+pw) format ----
const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];
pub fn sha256_hex(data: &[u8]) -> String {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bitlen = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bitlen.to_be_bytes());
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    h.iter().map(|x| format!("{:08x}", x)).collect()
}

pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    fn val(c: u8) -> Option<u32> {
        match c {
            b'A'..=b'Z' => Some((c - b'A') as u32),
            b'a'..=b'z' => Some((c - b'a' + 26) as u32),
            b'0'..=b'9' => Some((c - b'0' + 52) as u32),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let bytes: Vec<u8> = s.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let mut out = Vec::new();
    for chunk in bytes.chunks(4) {
        if chunk.len() < 2 {
            return None;
        }
        let mut acc: u32 = 0;
        let mut n = 0;
        for &c in chunk {
            if c == b'=' {
                break;
            }
            acc = (acc << 6) | val(c)?;
            n += 1;
        }
        match n {
            2 => out.push((acc >> 4) as u8),
            3 => {
                out.push((acc >> 10) as u8);
                out.push((acc >> 2) as u8);
            }
            4 => {
                out.push((acc >> 16) as u8);
                out.push((acc >> 8) as u8);
                out.push(acc as u8);
            }
            _ => return None,
        }
    }
    Some(out)
}

/// Constant-time equality for digest comparison.
pub fn ct_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..a.len() {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

pub fn json_f64(v: &serde_json::Value) -> Option<f64> {
    match v {
        serde_json::Value::Number(n) => n.as_f64(),
        serde_json::Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}
/// FLOP amount that may arrive as planck integer (>10000 => /1e18), as in master.
pub fn flop_amount(v: &serde_json::Value) -> Option<f64> {
    let n = json_f64(v)?;
    if !n.is_finite() || n <= 0.0 {
        return None;
    }
    Some(if n > 10_000.0 { n / 1e18 } else { n })
}
pub fn esc6(x: f64) -> String {
    // Normalize -0.0 (and tiny negatives rounding to it): "-0.000000"
    // in state/dashboard reads as a negative balance bug.
    let s = format!("{:.6}", x);
    if s == "-0.000000" { "0.000000".to_string() } else { s }
}
/// Non-negative finite amount or unknown: negative / NaN / infinite
/// balance-voucher reads are clamped to unknown (None), never shown
/// or spent against; -0.0 normalizes to 0.0.
pub fn nonnegative_amount(x: f64) -> Option<f64> {
    if x.is_finite() && x >= 0.0 {
        Some(if x == 0.0 { 0.0 } else { x })
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sha256_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        // 56-byte message exercises the padding boundary
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }
    #[test]
    fn base64_and_time() {
        assert_eq!(base64_decode("ZmxvcDpwYXNz").unwrap(), b"flop:pass");
        assert_eq!(iso_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso_utc(1_765_000_000), "2025-12-06T05:46:40Z");
        assert_eq!(parse_iso("2025-12-06T05:46:40Z"), Some(1_765_000_000));
        assert_eq!(parse_iso("2025-12-06T11:16:40+05:30"), Some(1_765_000_000));
        assert_eq!(date_utc(1_765_000_000), "2025-12-06");
        for t in [0i64, 86_400, 1_700_000_000, 1_800_000_000, -1] {
            assert_eq!(parse_iso(&iso_utc(t)), Some(t), "roundtrip {}", t);
        }
    }
    #[test]
    fn iso_ms_and_http_date() {
        assert_eq!(iso_ms(1_765_000_000_123), "2025-12-06T05:46:40.123Z");
        assert_eq!(iso_ms(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(parse_iso(&iso_ms(1_765_000_000_123)), Some(1_765_000_000));
        assert_eq!(
            parse_http_date("Wed, 21 Oct 2015 07:28:00 GMT"),
            Some(1_445_412_480)
        );
        assert_eq!(parse_http_date("garbage"), None);
    }
    #[test]
    fn write_if_changed_skips_unchanged() {
        let dir = std::env::temp_dir().join(format!("flop-wic-test-{}", rand_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("state.txt");
        assert!(atomic_write_str_if_changed(&p, "a").unwrap());
        assert!(!atomic_write_str_if_changed(&p, "a").unwrap(), "unchanged skipped");
        assert!(atomic_write_str_fast_if_changed(&p, "b").unwrap());
        assert!(!atomic_write_str_fast_if_changed(&p, "b").unwrap());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "b");
    }
    #[test]
    fn truncate_and_iso_multibyte_safe() {
        // #131 external-string slicing panics
        assert_eq!(truncate_chars("ééééééééééééé", 12), "éééééééééééé");
        assert_eq!(truncate_chars("abc", 12), "abc");
        assert_eq!(truncate_chars("İİİİİİİİ", 8), "İİİİİİİİ");
        assert_eq!(parse_iso("2026-12-27T12:34:56+12:3é"), None);
        assert_eq!(parse_iso("2026-12-27T12:34:56+99:99"), None);
        assert!(parse_iso("2026-12-27T12:34:56+05:30").is_some());
        assert!(parse_iso("2026-12-27T12:34:56Z").is_some());
    }
    #[test]
    fn amount_normalization() {
        assert_eq!(esc6(-0.0), "0.000000");
        assert_eq!(esc6(-0.0000001), "0.000000");
        assert_eq!(esc6(1.5), "1.500000");
        assert_eq!(nonnegative_amount(-0.0), Some(0.0));
        assert_eq!(nonnegative_amount(0.0), Some(0.0));
        assert_eq!(nonnegative_amount(-1.0), None);
        assert_eq!(nonnegative_amount(f64::NAN), None);
        assert_eq!(nonnegative_amount(f64::INFINITY), None);
    }
    #[test]
    fn flock_daemon_and_file_lock_exclusive() {
        let dir = std::env::temp_dir().join(format!("flop-lock-test-{}", rand_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("loop.lock");
        let held = DaemonLock::try_acquire(&p).expect("first daemon lock");
        assert!(DaemonLock::try_acquire(&p).is_none(), "second daemon refused");
        assert!(
            FileLock::acquire(&p, Duration::from_millis(150), 0).is_none(),
            "flock -w times out while daemon holds it (shell interlock)"
        );
        drop(held);
        assert!(DaemonLock::try_acquire(&p).is_some(), "released on drop");
        // lock file persists (never unlinked) like the shell master's
        assert!(p.exists());
        let a = FileLock::acquire(&p, Duration::from_secs(1), 0).unwrap();
        assert!(FileLock::acquire(&p, Duration::from_millis(150), 0).is_none());
        drop(a);
        assert!(FileLock::acquire(&p, Duration::from_secs(1), 0).is_some());
    }
}
