#!/usr/bin/env bash
# serve-dashboard.sh — serve the generated dashboard on $DASHBOARD_PORT.
# No secrets are served: dashboard/ holds only status.json + index.html
# (public addresses, balances, decisions). Run after flop-loop.sh --once
# has generated the files, or alongside the daemon.
set -u
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PORT="${DASHBOARD_PORT:-8080}"
cd "$DIR/dashboard" || { echo "dashboard dir missing — run flop-loop.sh --once first" >&2; exit 1; }
echo "Serving FLOP dashboard at http://127.0.0.1:$PORT/ (Ctrl-C to stop)"
echo "On the Altare box, reach it via SSH port-forward from your machine:"
echo "  ssh -L ${PORT}:127.0.0.1:${PORT} root@<wowo-tailnet-ip>"
echo "then open http://127.0.0.1:${PORT}/ locally."
exec python3 -m http.server "$PORT" --bind 127.0.0.1
