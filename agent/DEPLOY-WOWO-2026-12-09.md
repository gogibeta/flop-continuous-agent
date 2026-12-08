# FLOP continuous agent — deployed to Altare wowo, 9 Dec 2026 01:27-01:30 IST

## Box
- wowo, id c0bf1385-8adf-4e8c-ae83-41648beae922, shortId 3442e13a, node nl-ams03 Amsterdam, Ubuntu 24.04, 1.25 vCPU / 4.4 GiB / 15 GiB, Always Free, balance 61.41 bolts (verified in console 9 Dec 00:36 IST).
- Tailnet IP 100.124.32.17, hostname muse-wowo, Tailscale 1.106.4 userspace, --ssh=true, sshd listening :22. Tailscale SSH approval by user 9 Dec 01:13 IST (second approval, link l1cc133003a52aa). SSH from Muse VM via tsconnect.py proxy, root@100.124.32.17, verified hostname 3442e13a-99b7-4189-ae91-aa4b33d2f1ac.
- Bootstrap: browser cloud 1 refused the final steps after a restart, cloud 2 finished them. Packages installed in console, config/state persisted across restart, approved login picked up from saved state, no new login needed.

## Deploy (all by Muse, no user steps after Tailscale approvals)
- /opt/flop-agent: continuous-agent folder (tar over SSH, rsync not on Muse VM), claim-agent-faucet.mjs, run-settled-session.sh.
- Node 22.23.5 via nodesource (Ubuntu apt Node was 18.19.1, too old), npm 10.9.9, CLI @flop-labs/cli@0.11.1 local at /opt/flop-agent/cli (123 packages, 37s, in tmux after a broken-pipe retry).
- Keys imported at user's "import all that / do all yourself" instruction: /opt/flop-agent/keys/agent-01.json + .password, chmod 600, dir 700. Encrypted keystore only, password file only on box + Muse VM.
- Wrapper /opt/flop-agent/run-loop.sh exports FLOP_DIR=/opt/flop-agent, KEYSTORE/PASSWORD_FILE=/opt/flop-agent/keys/..., CLI=/opt/flop-agent/cli/..., CLAIM_SCRIPT and SETTLED_WRAPPER under /opt/flop-agent. Loop does NOT source config.env, so env must come from this wrapper.
- Bug found and fixed on box only (local script untouched): claim-agent-faucet.mjs hardcoded /home/hatch/.npm/_npx/.../node_modules and /home/hatch/workspace/flop-testnet/keys/... — method (a) failed ERR_MODULE_NOT_FOUND on first live window. Fixed: @polkadot/keyring + util-crypto installed to /opt/flop-agent/claim-deps (26 packages), script paths sed to /opt/flop-agent/claim-deps/node_modules and /opt/flop-agent/keys/..., orig saved as claim-agent-faucet.mjs.orig-muse-paths. Next faucet window will test the fixed method (a).

## Live state, 9 Dec 01:30 IST
- Dry-run on wowo exit 0, 01:27 IST: identity verified, CLI 0.11.1, keys inspect matches agent, spending wallet verified on-chain, balance 4.635685 FLOP, vouchers 0/0.
- Live daemon in tmux flop-loop, dashboard in tmux flop-dash, http://127.0.0.1:8080/ on box = 200, 7,746 bytes. Reach from user machine via ssh -L 8080:127.0.0.1:8080 root@100.124.32.17 then http://127.0.0.1:8080/. No public Altare domain (token has no servers:network scope, no bolts spent).
- First live cycle: faucet window opened after resetting last_faucet_window (dry-run had set it, delaying the next window 3h). Method (a) failed on the path bug above. Method (b) CLI burst running: try 1/20 503 faucet_busy, try 2/20 503 faucet_busy, ~60-71s apart, up to 20 tries. No grant yet.
- Spend: plan-only, CONFIRM_SPEND != yes, refused. Cheapest ≤2.5 escrow at test time: 2.2 FLOP, qwen/qwen2.5-coder-7b-instruct, miner 5D23D1wqkHCT97SFRp7vhhgC9exF1HFkhmJi5q8quwSBdRxc, endpoint https://m53.flopmesh.com. Live-pick 1-FLOP force session still available (miner 5GdiJAZLRpB4Ps3N8XsXCALwLgyrsSb5beV9xuZQsKevZmA3, min escrow 0.9, fee ~0.05).
- Loop cycle 30 min, faucet window every 3h. Revive after a sandbox restart: tmux tailscaled + set --ssh=true + sshd, per Altare guide §10.3; then restart flop-loop/flop-dash tmux sessions.
