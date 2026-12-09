#!/usr/bin/env python3
"""serve-dashboard-auth.py — password-protected dashboard server with live /api/logs.
Stdlib only. Basic Auth, user "flop", password hash in
/opt/flop-agent/.dashboard_pw_hash (format: salt$sha256(salt+password)).
The plaintext password is never stored here or in any file.
Usage: serve-dashboard-auth.py <port> <bind> <dashboard_dir>
"""
import base64
import hashlib
import hmac
import json
import os
import re
import sys
import time
from datetime import datetime, timezone
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlparse

PORT = int(sys.argv[1])
BIND = sys.argv[2]
DIRECTORY = sys.argv[3]
BASE_DIR = "/opt/flop-agent"
LOG_DIR = os.path.join(BASE_DIR, "logs")
STATE_DIR = os.path.join(BASE_DIR, "state")
PROXY_FILE = os.path.join(BASE_DIR, "proxies.txt")
HASH_FILE = os.path.join(BASE_DIR, ".dashboard_pw_hash")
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


def read_tail(path, max_lines=120):
    try:
        with open(path, "r", encoding="utf-8", errors="replace") as f:
            lines = f.read().splitlines()
        return lines[-max_lines:]
    except Exception:
        return []


def read_state(name, default=""):
    try:
        return open(os.path.join(STATE_DIR, name), "r", encoding="utf-8", errors="replace").read().strip()
    except Exception:
        return default


def count_proxies():
    try:
        with open(PROXY_FILE, "r", encoding="utf-8", errors="ignore") as f:
            return sum(1 for ln in f if ln.strip())
    except Exception:
        return 0


def build_logs_payload(limit=120):
    day = datetime.now(timezone.utc).strftime("%Y-%m-%d")
    now_s = int(time.time())

    faucet_path = os.path.join(LOG_DIR, f"faucet-loop-{day}.log")
    loop_path = os.path.join(LOG_DIR, f"loop-{day}.log")
    raw_path = os.path.join(LOG_DIR, f"faucet-raw-{day}.log")
    reclaim_path = os.path.join(LOG_DIR, f"reclaim-{day}.log")

    faucet_all = read_tail(faucet_path, 5000)
    faucet_tail = faucet_all[-limit:]
    loop_tail = read_tail(loop_path, limit)
    raw_tail = read_tail(raw_path, limit)
    reclaim_tail = read_tail(reclaim_path, limit)

    # Compute today's faucet shot stats
    stats = {
        "total_shots": 0,
        "grants_200": 0,
        "busy_503": 0,
        "ip_lock_429": 0,
        "addr_rate_429": 0,
        "spend_403": 0,
        "timeouts": 0,
    }
    for ln in faucet_all:
        if "faucet-loop: shot [" in ln:
            stats["total_shots"] += 1
            if "ok=true" in ln.lower() or "ok= true" in ln.lower():
                stats["grants_200"] += 1
            elif "status=503" in ln or "status= 503" in ln:
                stats["busy_503"] += 1
            elif "status=429" in ln or "status= 429" in ln:
                if "ip_cooldown" in ln:
                    stats["ip_lock_429"] += 1
                else:
                    stats["addr_rate_429"] += 1
            elif "status=403" in ln or "status= 403" in ln:
                stats["spend_403"] += 1
            elif "status=None" in ln or "status= None" in ln or "status= " in ln or "status= reason=" in ln:
                stats["timeouts"] += 1

    # Proxy cooldowns (never expose credentials — only ip:port)
    total_proxies = count_proxies()
    cooled_list = []
    try:
        cd = json.load(open(os.path.join(STATE_DIR, "proxy_cooldowns.json"), "r", encoding="utf-8"))
        if isinstance(cd, dict):
            for host, val in cd.items():
                until = int(val.get("until", 0)) if isinstance(val, dict) else (int(val) if isinstance(val, (int, float)) else 0)
                reason = val.get("reason", "cooldown") if isinstance(val, dict) else "cooldown"
                if until > now_s:
                    # Sanitize host just in case
                    safe_host = host.split("@", 1)[-1]
                    cooled_list.append({
                        "host": safe_host,
                        "reason": reason,
                        "remaining_secs": until - now_s,
                    })
    except Exception:
        pass
    cooled_list.sort(key=lambda x: x["remaining_secs"], reverse=True)

    direct_blocked = read_state("faucet_direct_blocked_until", "0")
    try:
        direct_rem = max(0, int(direct_blocked) - now_s)
    except Exception:
        direct_rem = 0

    return {
        "ts_utc": datetime.now(timezone.utc).isoformat(),
        "day": day,
        "stats": stats,
        "state": {
            "balance": read_state("balance", "unknown"),
            "vouchers": read_state("vouchers", "unknown"),
            "last_faucet_result": read_state("last_faucet_result", ""),
            "last_spend_decision": read_state("last_spend_decision", ""),
            "last_grant": read_state("last_grant", ""),
            "direct_lock_remaining_secs": direct_rem,
            "proxy_index": read_state("proxy_index", "0"),
            "last_faucet_nonce": read_state("last_faucet_nonce", ""),
            "faucet_loop_active": read_state("faucet_loop_active", ""),
        },
        "proxies": {
            "total": total_proxies,
            "cooled": len(cooled_list),
            "healthy": max(0, total_proxies - len(cooled_list)),
            "cooled_list": cooled_list[:100],
        },
        "logs": {
            "faucet_loop": faucet_tail,
            "main_loop": loop_tail,
            "faucet_raw": raw_tail,
            "reclaim": reclaim_tail,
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
        parsed = urlparse(self.path)
        if parsed.path == "/api/logs":
            qs = parse_qs(parsed.query)
            try:
                limit = max(20, min(400, int(qs.get("lines", ["120"])[0])))
            except Exception:
                limit = 120
            body = json.dumps(build_logs_payload(limit=limit)).encode("utf-8")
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
