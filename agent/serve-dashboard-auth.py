#!/usr/bin/env python3
"""serve-dashboard-auth.py — password-protected dashboard server.
Stdlib only. Basic Auth, user "flop", password hash in
/opt/flop-agent/.dashboard_pw_hash (format: salt$sha256(salt+password)).
The plaintext password is never stored here or in any file.
Usage: serve-dashboard-auth.py <port> <bind> <dashboard_dir>
"""
import base64
import hashlib
import hmac
import os
import sys
import time
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from functools import partial

PORT = int(sys.argv[1])
BIND = sys.argv[2]
DIRECTORY = sys.argv[3]
# BASE is this script's own directory (not a hardcoded /opt/flop-agent).
# BUGFIX 12 Dec 2026 (MISTAKES #51): the old hardcoded paths meant
# agents 02-10 read agent-01's password hash, balance, vouchers and
# logs. Only the fleet endpoint used per-agent paths. Now every path
# resolves from the script's own dir, so the file works for any agent.
BASE = os.path.dirname(os.path.abspath(__file__))
HASH_FILE = os.path.join(BASE, ".dashboard_pw_hash")
USER = "flop"


def load_hash():
    try:
        salt, digest = open(HASH_FILE).read().strip().split("$", 1)
        return salt, digest
    except Exception:
        return None, None


SALT, DIGEST = load_hash()
if not SALT:
    print(f"ERROR: no password hash at {HASH_FILE} — set it first", file=sys.stderr)
    sys.exit(1)



import json as _json, re as _re
import urllib.request as _urlreq

AGENT_SS58 = "YOUR_WALLET_ADDRESS"

def _fetch_json(url, timeout=10):
    try:
        req = _urlreq.Request(url, headers={"User-Agent": "flop-dashboard/1.0"})
        with _urlreq.urlopen(req, timeout=timeout) as r:
            return _json.load(r)
    except Exception:
        return None

def _build_live_payload():
    """Live balance/vouchers straight from the APIs (flopscan + MintFleet),
    not from the loop-written state files. The dashboard's numbers used to
    come only from state/balance + state/vouchers, which the loop rewrites
    each cycle — if a flopscan read failed, the page kept a stale value
    (MISTAKES #39). /api/live fetches the APIs server-side on every poll
    (10s timeout each) and falls back to the state files only if BOTH
    APIs fail, so the page is never wronger than the loop's last read."""
    now = int(time.time())
    bal = None; bal_src = None
    vouch = None; vouch_src = None
    refill = None; nxt = None
    fs = _fetch_json(f"https://testnet.flopscan.io/api/accounts/{AGENT_SS58}")
    if isinstance(fs, dict):
        raw = fs.get("balance") or fs.get("free") or fs.get("total")
        if raw is not None:
            try:
                bal = int(raw) / 1e18; bal_src = "flopscan"
            except Exception:
                pass
    mf = _fetch_json(f"https://flop.mintfleet.app/api/lookup?address={AGENT_SS58}")
    if isinstance(mf, dict):
        try:
            if bal is None and mf.get("freeFlop") is not None:
                bal = float(mf["freeFlop"]); bal_src = "mintfleet"
            if mf.get("agentVoucher") is not None:
                vouch = float(mf["agentVoucher"]); vouch_src = "mintfleet"
            refill = mf.get("refillUnlocked")
            nxt = mf.get("nextAction")
        except Exception:
            pass
    if bal is None:
        t = _read_text(os.path.join(BASE, "state/balance"))
        try:
            bal = float(t); bal_src = "state-file"
        except Exception:
            pass
    if vouch is None:
        t = _read_text(os.path.join(BASE, "state/vouchers"))
        try:
            vouch = float(t.split()[-1]); vouch_src = "state-file"
        except Exception:
            pass
    return {
        "ts": now,
        "balance": bal,
        "balance_source": bal_src,
        "vouchers": vouch,
        "voucher_source": vouch_src,
        "refill_unlocked": refill,
        "next_action": nxt,
    }

def _build_fleet_payload():
    """Multi-agent fleet summary (12 Dec 2026, 10 agents). Reads each
    agent's loop-written dashboard/status.json (local files, no API
    calls) so the fleet page costs nothing extra. An agent whose
    status.json is missing or older than 40 min is reported as down."""
    import glob as _g, os as _o
    now = int(time.time())
    agents = []
    total_bal = 0.0; total_vouch = 0.0; up = 0
    for n in range(1, 11):
        num = f"{n:02d}"
        base = "/opt/flop-agent" if n == 1 else f"/opt/flop-agent-{num}"
        sp = f"{base}/dashboard/status.json"
        a = {"num": num, "up": False}
        try:
            st = _json.load(open(sp))
            a["address"] = st.get("agent", "")
            try: a["balance"] = float(st.get("balance_flop") or 0)
            except Exception: a["balance"] = 0.0
            try: a["vouchers"] = float(st.get("voucher_units") or 0)
            except Exception: a["vouchers"] = 0.0
            a["faucet"] = str(st.get("last_faucet_result", ""))[:120]
            a["next_claim"] = str(st.get("next_faucet_window_utc", ""))
            a["last_spend"] = str(st.get("last_spend_decision", ""))[:140]
            a["next_action"] = str(st.get("mintfleet_next_action", ""))
            a["generated_utc"] = str(st.get("generated_utc", ""))
            try:
                age = now - int(_o.path.getmtime(sp))
                a["age_secs"] = age
                # 40 min, not 10: a loop running a 1200s session (+600s
                # wrapper overhead) does not rewrite status.json while the
                # session runs, so 10 min falsely flags a busy agent down.
                a["up"] = age <= 2400
            except Exception:
                a["age_secs"] = -1
                a["up"] = False
            # MISTAKES #51 (B4-1): `up` and the totals used to be
            # incremented BEFORE the age check, so a stale agent showed
            # red in its own card but still counted toward fleet.up and
            # both totals. Now only up-to-date agents count.
            if a["up"]:
                up += 1
                total_bal += a["balance"]; total_vouch += a["vouchers"]
        except Exception as e:
            a["error"] = str(e)[:80]
        agents.append(a)
    return {"ts": now, "agents": agents, "up": up, "total": len(agents),
            "total_balance": round(total_bal, 6), "total_vouchers": round(total_vouch, 2)}

def _tail_lines(path, n=150):
    try:
        with open(path, "r", errors="replace") as f:
            return [ln.rstrip("\r\n") for ln in f.readlines()[-n:]]
    except Exception:
        return []

def _read_text(path):
    try:
        return open(path, "r", errors="replace").read().strip()
    except Exception:
        return ""

def _build_logs_payload():
    now = int(time.time())
    day = time.strftime("%Y-%m-%d", time.gmtime(now))
    base = BASE
    fl_path = f"{base}/logs/faucet-loop-{day}.log"
    stats = {"total_shots": 0, "grants_200": 0, "busy_503": 0, "ip_lock_429": 0, "addr_rate_429": 0, "spend_403": 0, "timeouts": 0}
    try:
        with open(fl_path, "r", errors="replace") as f:
            for ln in f:
                low = ln.lower()
                if "faucet-loop: shot " in ln:
                    stats["total_shots"] += 1
                    if "status=200" in ln and "ok=true" in ln:
                        stats["grants_200"] += 1
                    elif "status=503" in ln:
                        stats["busy_503"] += 1
                    elif "status=429" in ln:
                        m = _re.search(r"retry_after=(\d+)", ln)
                        ra = int(m.group(1)) if m else 0
                        if "ip_cooldown" in low or "ip funded" in low or "ip_funded" in low or ra >= 300:
                            stats["ip_lock_429"] += 1
                        else:
                            stats["addr_rate_429"] += 1
                    elif "status=403" in ln:
                        stats["spend_403"] += 1
                    elif "status=0" in ln or "timeout" in low:
                        stats["timeouts"] += 1
                elif "timeout/no-json" in low or "timed out/failed" in low:
                    stats["timeouts"] += 1
    except Exception:
        pass
    dbu = _read_text(f"{base}/state/faucet_direct_blocked_until")
    try:
        direct_rem = max(0, int(dbu) - now) if dbu else 0
    except Exception:
        direct_rem = 0
    cooldowns = []
    try:
        cd_raw = _json.load(open(f"{base}/state/proxy_cooldowns.json"))
        for k, v in cd_raw.items():
            ip_port = str(k).split("@")[-1]
            until = int(v.get("until", 0)) if isinstance(v, dict) else int(v)
            reason = str(v.get("reason", "cooldown")) if isinstance(v, dict) else "cooldown"
            rem = max(0, until - now)
            if rem > 0:
                cooldowns.append({"ip_port": ip_port, "reason": reason, "remaining_secs": rem})
        cooldowns.sort(key=lambda x: x["remaining_secs"], reverse=True)
    except Exception:
        pass
    return {
        "ts": now,
        "date": day,
        "stats": stats,
        "state": {
            "balance": _read_text(f"{base}/state/balance"),
            "vouchers": _read_text(f"{base}/state/vouchers"),
            "last_faucet_result": _read_text(f"{base}/state/last_faucet_result"),
            "last_spend_decision": _read_text(f"{base}/state/last_spend_decision"),
            "direct_lock_remaining_secs": direct_rem,
        },
        "proxy_cooldowns": cooldowns,
        "proxy_cooldown_count": len(cooldowns),
        "logs": {
            "faucet_loop": _tail_lines(fl_path, 150),
            "loop": _tail_lines(f"{base}/logs/loop-{day}.log", 150),
            "faucet_raw": _tail_lines(f"{base}/logs/faucet-raw-{day}.log", 150),
            "reclaim": _tail_lines(f"{base}/logs/reclaim-{day}.log", 150),
        },
    }

class AuthHandler(SimpleHTTPRequestHandler):
    def _authed(self):
        auth = self.headers.get("Authorization", "")
        if not auth.startswith("Basic "):
            return False
        try:
            user, pw = base64.b64decode(auth[6:]).decode().split(":", 1)
        except Exception:
            return False
        if user != USER:
            return False
        calc = hashlib.sha256((SALT + pw).encode()).hexdigest()
        return hmac.compare_digest(calc, DIGEST)

    def _challenge(self):
        self.send_response(401)
        self.send_header("WWW-Authenticate", 'Basic realm="FLOP dashboard"')
        self.send_header("Content-Type", "text/plain")
        self.end_headers()
        self.wfile.write(b"Password required to open the FLOP dashboard.\n")

    def do_GET(self):
        if not self._authed():
            return self._challenge()
        if self.path.split("?", 1)[0] == "/api/live":
            body = _json.dumps(_build_live_payload()).encode("utf-8")
            self.send_response(200)
            self.send_header("Content-Type", "application/json; charset=utf-8")
            self.send_header("Cache-Control", "no-store")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        if self.path.split("?", 1)[0] == "/api/fleet":
            body = _json.dumps(_build_fleet_payload()).encode("utf-8")
            self.send_response(200)
            self.send_header("Content-Type", "application/json; charset=utf-8")
            self.send_header("Cache-Control", "no-store")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        if self.path.split("?", 1)[0] == "/api/logs":
            body = _json.dumps(_build_logs_payload()).encode("utf-8")
            self.send_response(200)
            self.send_header("Content-Type", "application/json; charset=utf-8")
            self.send_header("Cache-Control", "no-store")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        return super().do_GET()

    def do_HEAD(self):
        if not self._authed():
            return self._challenge()
        return super().do_HEAD()

    def log_message(self, fmt, *args):
        sys.stderr.write("%s - %s\n" % (self.address_string(), fmt % args))


if __name__ == "__main__":
    os.chdir(DIRECTORY)
    ThreadingHTTPServer((BIND, PORT), AuthHandler).serve_forever()
