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
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from functools import partial

PORT = int(sys.argv[1])
BIND = sys.argv[2]
DIRECTORY = sys.argv[3]
HASH_FILE = "/opt/flop-agent/.dashboard_pw_hash"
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
