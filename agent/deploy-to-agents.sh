#!/usr/bin/env bash
# Safe deploy of a master script to all 10 FLOP agents on wowo.
# Usage: ./deploy-to-agents.sh <master-file> [agent-list]
#   master-file: e.g. continuous-agent/flop-loop.sh (relative to ~/workspace/flop-testnet)
#   agent-list: e.g. "02 03" (default: all 02-10; agent-01 gets the master as-is)
#
# WHY THIS EXISTS (MISTAKES #50): manual deploys used
#   ADDR=$(grep "^SS58=" /opt/flop-agent-$N/keys/.identity | cut -d= -f2)
# but .identity has NO "SS58=" prefix — it is two plain lines (SS58, then
# DID). The grep returned empty, so sed replaced agent-01's identity with
# EMPTY strings in every agent 02-10 copy (ADDR="${ADDR:-}", AGENT/DID
# empty). The faucet survived only because claim-async-faucet.mjs falls
# back to deriving the address from the keystore, and flop-loop survived
# only because run-loop.sh exports AGENT/DID. But the MintFleet grant
# verification (which uses $ADDR in the URL) was a silent no-op on all 9
# agents — a phantom grant would have parked them 24h with no check.
# This helper reads .identity correctly (sed -n 1p / 2p) and VERIFIES the
# result (no empty defaults, no leftover agent-01 identity) before it
# reports success. ALWAYS use this instead of a hand-rolled scp+sed.
set -u
MASTER="${1:?usage: deploy-to-agents.sh <master-file> [agents...]}"
shift
AGENTS="${*:-02 03 04 05 06 07 08 09 10}"
SRC="$HOME/workspace/flop-testnet/$MASTER"
BASE="$(basename "$MASTER")"
[ -f "$SRC" ] || { echo "master not found: $SRC"; exit 1; }
SSH="ssh -o BatchMode=yes -i /home/hatch/.ssh/id_ed25519 -p 25339 root@nl-ams03.altare.global"
SCP="scp -o BatchMode=yes -i /home/hatch/.ssh/id_ed25519 -P 25339"
A01_ADDR="YOUR_WALLET_ADDRESS"
A01_DID="YOUR_DID"

# syntax check the master first
case "$BASE" in
  *.sh) bash -n "$SRC" || exit 1 ;;
  *.mjs) node --check "$SRC" || exit 1 ;;
  *.py) python3 -m py_compile "$SRC" || exit 1 ;;
esac

# agent-01 gets the master as-is
$SCP "$SRC" "root@nl-ams03.altare.global:/opt/flop-agent/$BASE" || exit 1
echo "deployed to agent-01"

for N in $AGENTS; do
  # read identity from the LIVE .identity file (two plain lines, no prefixes)
  ADDR=$($SSH "sed -n 1p /opt/flop-agent-$N/keys/.identity")
  DID=$($SSH "sed -n 2p /opt/flop-agent-$N/keys/.identity")
  if [ -z "$ADDR" ] || [ -z "$DID" ]; then echo "agent-$N: IDENTITY READ FAILED"; exit 1; fi
  # copy master to a temp file, sed identity, upload
  TMP="/tmp/deploy-$BASE-$N"
  sed -e "s|$A01_ADDR|$ADDR|g" -e "s|$A01_DID|$DID|g" -e "s|keys/agent-01.json|keys/agent-$N.json|g" "$SRC" > "$TMP"
  $SCP "$TMP" "root@nl-ams03.altare.global:/opt/flop-agent-$N/$BASE" || exit 1
  rm -f "$TMP"
  # verify: no empty defaults, no leftover agent-01 identity
  BAD=$($SSH "grep -c 'ADDR=\"\${ADDR:-}\"\|AGENT=\"\${AGENT:-}\"\|DID=\"\${DID:-}\"\|AGENT_SS58 = \"\"' /opt/flop-agent-$N/$BASE 2>/dev/null; grep -c '$A01_ADDR\|$A01_DID' /opt/flop-agent-$N/$BASE 2>/dev/null" | tr '\n' ' ')
  echo "agent-$N: deployed (empty-defaults + leftover-agent01 counts: $BAD — want 0 0)"
done
echo "DONE. Restart the affected tmux service(s) on wowo to pick up the change."
