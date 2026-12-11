#!/usr/bin/env bash
# Build 9 extra FLOP agents (02..10) on wowo. 10 total incl. agent-01.
# Each gets: fresh ed25519 keystore, own state/logs/sessions, own loop +
# faucet loop, shared CLI + shared proxy list (symlinked to save disk).
# Usage: bash /opt/build-agents-02-10.sh
set -u
CLI=/opt/flop-agent/cli/node_modules/.bin/flop
SRC=/opt/flop-agent

# did:key from an SS58 address (ed25519): z + base58(0xed01 || pubkey32)
did_from_ss58() {
python3 - "$1" << 'PY'
import sys
B58="123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"
def b58decode(s):
    n=0
    for c in s: n=n*58+B58.index(c)
    b=n.to_bytes((n.bit_length()+7)//8, "big")
    pad=len(s)-len(s.lstrip("1"))
    return b"\x00"*pad+b
def b58encode(b):
    n=int.from_bytes(b,"big"); s=""
    while n>0: n,r=divmod(n,58); s=B58[r]+s
    pad=len(b)-len(b.lstrip(b"\x00"))
    return "1"*pad+s
raw=b58decode(sys.argv[1])
# SS58: 1-byte prefix (42) + 32-byte pubkey + 2-byte checksum
pub=raw[1:33]
print("did:key:z"+b58encode(bytes([0xed,0x01])+pub))
PY
}

for N in 02 03 04 05 06 07 08 09 10; do
  D=/opt/flop-agent-$N
  if [ -d "$D" ]; then echo "== agent-$N exists, skipping =="; continue; fi
  echo "== building agent-$N =="
  mkdir -p "$D/keys" "$D/state" "$D/logs" "$D/sessions" "$D/dashboard"
  chmod 700 "$D/keys"
  # random password, mode 600, never printed
  PW=$(head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \n')
  printf '%s' "$PW" > "$D/keys/.password"; chmod 600 "$D/keys/.password"
  # generate ed25519 keystore
  FLOP_PW="$PW" "$CLI" keys generate --type ed25519 --name "flop-agent-$N" \
    --out "$D/keys/agent-$N.json" --password-env FLOP_PW --json > "$D/keys/.gen.json" 2>"$D/keys/.gen.err"
  chmod 600 "$D/keys/agent-$N.json"
  ADDR=$("$CLI" keys inspect "$D/keys/agent-$N.json" 2>/dev/null | awk '/address/{print $2}')
  DID=$(did_from_ss58 "$ADDR")
  echo "agent-$N addr=$ADDR did=$DID"
  printf '%s\n%s\n' "$ADDR" "$DID" > "$D/keys/.identity"
  chmod 600 "$D/keys/.identity"
  # copy scripts (live versions), re-point identity
  for f in flop-loop.sh faucet-loop.sh run-settled-session.sh claim-async-faucet.mjs claim-agent-faucet.mjs reclaim-timeout.mjs find-channel-by-tx.mjs mintfleet-lookup.sh serve-dashboard-auth.py dashboard.py watchdog.sh; do
    [ -f "$SRC/$f" ] && cp "$SRC/$f" "$D/$f"
  done
  # per-agent identity: replace agent-01 address/DID/keystore name
  sed -i "s/5GFHARePp7CYxK4yiC8b4nK5U56TekeCBBZJV88gUAPXD3PJ/$ADDR/g; s/did:key:z6MkruSoTXAiQkzv3CcYWWLzy22RfNs6s5VViDPxtX3SbKV5/$DID/g; s/agent-01\.json/agent-$N.json/g" "$D"/*.sh "$D"/*.mjs "$D"/*.py 2>/dev/null
  # shared CLI + proxy list (symlinks, saves ~250MB per agent)
  ln -s /opt/flop-agent/cli "$D/cli"
  ln -s /opt/flop-agent/proxies.txt "$D/proxies.txt"
  # per-agent run-loop (env vars, own ports)
  PORT=$((8080 + 10#$N))
  cat > "$D/run-loop.sh" << EOF
#!/usr/bin/env bash
export FLOP_DIR=$D
export KEYSTORE=$D/keys/agent-$N.json
export PASSWORD_FILE=$D/keys/.password
export CLI=$D/cli/node_modules/.bin/flop
export CLAIM_SCRIPT=$D/claim-agent-faucet.mjs
export SETTLED_WRAPPER=$D/run-settled-session.sh
export DASHBOARD_PORT=$PORT
export LOOP_INTERVAL_SECS=30
export FAUCET_TRY_INTERVAL_SECS=60
export CONFIRM_SPEND=yes
export SPEND_MAX_ESCROW_FLOP=1.5
export MAX_SPENDS_PER_DAY=12
export SPEND_METHOD=offer
export FEE_MAX_FLOP=1.0
export MIN_FREE_RESERVE_FLOP=1.2
export FLOP_RPC_URL=wss://flop-testnet-rpc.publicnode.com
export AGENT=$ADDR
export DID=$DID
cd $D || exit 1
exec ./flop-loop.sh "\$@"
EOF
  chmod +x "$D/run-loop.sh"
  echo "agent-$N built (dashboard localhost port $PORT)"
done
echo "DONE. Identities:"
for N in 02 03 04 05 06 07 08 09 10; do
  [ -f "/opt/flop-agent-$N/keys/.identity" ] && echo "agent-$N: $(head -1 /opt/flop-agent-$N/keys/.identity)"
done
