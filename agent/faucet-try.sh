#!/usr/bin/env bash
# Manual faucet burst — the screenshot trick, done safely from wowo:
# one CLI shot, sleep the faucet's own retry_after, repeat. Stops on a
# grant (ok:true) or a 429/IP cooldown. Max 6 shots.
# Master copy lives in ~/workspace/flop-testnet/continuous-agent/;
# the wowo copy at /opt/flop-agent/faucet-try.sh must stay identical.
# Fixes 9 Dec 07:05 IST: the grant grep (line 13) and the 429 grep
# (line 14) were unquoted, so grep errored every try and the 429/IP
# stop never fired; the summary python on line 12 was a syntax error,
# so the log got raw JSON instead of one line per try. The log name
# was also hardcoded to 2026-12-09 — now uses the current UTC date.
cd /opt/flop-agent
PW=$(cat keys/.password)
ADDR=5GFHARePp7CYxK4yiC8b4nK5U56TekeCBBZJV88gUAPXD3PJ
LOG="/opt/flop-agent/logs/faucet-try-$(date -u +%Y-%m-%d).log"
: > "$LOG"
for i in 1 2 3 4 5 6; do
  OUT=$(FLOP_PW="$PW" ./cli/node_modules/.bin/flop --network testnet --keystore keys/agent-01.json --password-env FLOP_PW faucet request --json "$ADDR" 2>&1)
  echo "try $i $(date -u +%H:%M:%S) :: $(echo "$OUT" | python3 -c "import json,sys; d=json.load(sys.stdin); print('ok=', d.get('ok'), 'status=', d.get('status'), 'reason=', d.get('reason'), 'retry_after=', d.get('retry_after_seconds'))" 2>/dev/null || echo "$OUT" | head -c 200)" | tee -a "$LOG"
  echo "$OUT" | grep -q '"ok": true' && { echo "GRANT LANDED" | tee -a "$LOG"; break; }
  echo "$OUT" | grep -qiE '429|ip_cooldown' && { echo "STOPPING ON 429/IP COOLDOWN" | tee -a "$LOG"; break; }
  RA=$(echo "$OUT" | python3 -c "import json,sys; print(json.load(sys.stdin).get('retry_after_seconds') or 30)" 2>/dev/null || echo 30)
  [ "$i" = "6" ] && break
  sleep "$RA"
done
echo "burst done $(date -u +%H:%M:%S)" | tee -a "$LOG"
