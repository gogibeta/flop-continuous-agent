# FLOP continuous agent — deployed to Altare wowo, 9 Dec 2026 01:27-01:30 IST

## Box
- wowo, id c0bf1385-8adf-4e8c-ae83-41648beae922, shortId 3442e13a, node nl-ams03 Amsterdam, Ubuntu 24.04, 1.25 vCPU / 4.4 GiB / 15 GiB, Always Free, balance 61.41 bolts (verified in console 9 Dec 00:36 IST).
- Tailnet IP 100.124.32.17, hostname muse-wowo, Tailscale 1.106.4 userspace, --ssh=true, sshd listening :22. Tailscale SSH approval by user 9 Dec 01:13 IST (second approval, link l1cc133003a52aa). SSH from Muse VM via tsconnect.py proxy, root@100.124.32.17, verified hostname 3442e13a-99b7-4189-ae91-aa4b33d2f1ac.
- Bootstrap: browser cloud 1 refused the final steps after a restart, cloud 2 finished them. Packages installed in console, config/state persisted across restart, approved login picked up from saved state, no new login needed.

## Deploy (all by Muse, no user steps after Tailscale approvals)
- /opt/flop-agent: continuous-agent folder (tar over SSH, rsync not on Muse VM), claim-agent-faucet.mjs, run-settled-session.sh.
- Node 22.23.5 via nodesource (Ubuntu apt Node was 18.19.1, too old), npm 10.9.9, CLI @flop-labs/cli@0.12.0 local at /opt/flop-agent/cli (upgraded from 0.11.1 on 10 Dec 2026, tested in a separate dir before cutover; old 0.11.1 kept at /opt/flop-agent/cli-0.11.1-bak).
- Keys imported at user's "import all that / do all yourself" instruction: /opt/flop-agent/keys/agent-01.json + .password, chmod 600, dir 700. Encrypted keystore only, password file only on box + Muse VM.
- Wrapper /opt/flop-agent/run-loop.sh exports FLOP_DIR=/opt/flop-agent, KEYSTORE/PASSWORD_FILE=/opt/flop-agent/keys/..., CLI=/opt/flop-agent/cli/..., CLAIM_SCRIPT and SETTLED_WRAPPER under /opt/flop-agent. Loop does NOT source config.env, so env must come from this wrapper.
- Bug found and fixed on box only (local script untouched): claim-agent-faucet.mjs hardcoded /home/hatch/.npm/_npx/.../node_modules and /home/hatch/workspace/flop-testnet/keys/... — method (a) failed ERR_MODULE_NOT_FOUND on first live window. Fixed: @polkadot/keyring + util-crypto installed to /opt/flop-agent/claim-deps (26 packages), script paths sed to /opt/flop-agent/claim-deps/node_modules and /opt/flop-agent/keys/..., orig saved as claim-agent-faucet.mjs.orig-muse-paths. Next faucet window will test the fixed method (a).

## Live state, 9 Dec 01:30 IST
- Dry-run on wowo exit 0, 01:27 IST: identity verified, CLI 0.11.1, keys inspect matches agent, spending wallet verified on-chain, balance 4.635685 FLOP, vouchers 0/0.
- Live daemon in tmux flop-loop, dashboard in tmux flop-dash, http://127.0.0.1:8080/ on box = 200, 7,746 bytes. Reach from user machine via ssh -L 8080:127.0.0.1:8080 root@100.124.32.17 then http://127.0.0.1:8080/. No public Altare domain (token has no servers:network scope, no bolts spent).
- First live cycle: faucet window opened after resetting last_faucet_window (dry-run had set it, delaying the next window 3h). Method (a) failed on the path bug above. Method (b) CLI burst running: try 1/20 503 faucet_busy, try 2/20 503 faucet_busy, ~60-71s apart, up to 20 tries. No grant yet.
- Spend: plan-only, CONFIRM_SPEND != yes, refused. Cheapest ≤2.5 escrow at test time: 2.2 FLOP, qwen/qwen2.5-coder-7b-instruct, miner 5D23D1wqkHCT97SFRp7vhhgC9exF1HFkhmJi5q8quwSBdRxc, endpoint https://m53.flopmesh.com. Live-pick 1-FLOP force session still available (miner 5GdiJAZLRpB4Ps3N8XsXCALwLgyrsSb5beV9xuZQsKevZmA3, min escrow 0.9, fee ~0.05).
- Loop cycle 30 min, faucet window every 3h. Revive after a sandbox restart: tmux tailscaled + set --ssh=true + sshd, per Altare guide §10.3; then restart flop-loop/flop-dash tmux sessions.

## 10 Dec 2026 — unsynced box edits found, cap restored, dashboard fixed (13:03 IST check)
- At 12:11 IST flop-loop.sh + run-settled-session.sh were edited ON THE BOX (author not established) and all services restarted detached at 12:12 IST: daily cap 2 → 12, 3-prompt PROMPT_POOL, FEE_ESTIMATE 0.77 → 0.15, MAX_TOKENS 96 → 2048. The 12-cap let spends resume after the 2/day cap was hit (extra attempts 07:36 UTC timeout exit=124, 07:50 UTC exit=1; no 3rd voucher earned).
- Fix: master flop-loop.sh merged the box tuning with the cap restored to 2/day (MAX_SPENDS_PER_DAY default 2) and a force-path empty-PROMPT latent bug fixed; master run-settled-session.sh synced to MAX_TOKENS 2048. Both files now byte-identical master==box (box flop-loop.sh preserved as flop-loop.sh.bak-20261210-12cap). Loop + both dashboards restarted in tmux; guard verified refusing at 2/day.
- Public dashboard was 502 again (pub server on port 2711, same typo as 9 Dec) — restarted on 27117 in tmux flop-dash-pub, now 401.
- run-loop-wowo.sh was not executable on the box (mode 640) — chmod +x. Wrappers run-loop.sh / run-loop-wowo.sh are identical; launch via run-loop.sh.
- SSH note: VM restarts wipe /root/.ssh entirely — copy BOTH known_hosts and id_ed25519(.pub) from /home/hatch/.ssh to /root/.ssh for public SSH to work.
- Still pending: Tailscale approval https://login.tailscale.com/a/l19da58df3af5a1 (user must open it); stranded 0.79 FLOP channel from the 23:30Z 9 Dec failed session (miner 5FKdNarE, tx 0xec712a12…) still not in known_channels.json — chanscan2 died with the 12:12 restart, needs the channel id recovered before reclaim can run.
- State at fix time: balance 5.871864 FLOP, vouchers 5.87 units (flopscan-verified).

## 10 Dec 2026 — 2nd unsynced box edit, dashboard 502, voucher earned (21:03 IST check)
- At ~20:58–21:04 IST the box was edited again (author not established): flop-loop.sh cap 2 → 12 again, balance+reserve pre-check removed from the offer path, offer-pick rewritten multi-try with a broken skip check (`bal_now` unset → "skip offer … > balance=0"); faucet-loop.sh switched to a new box-only claim-async-faucet.mjs (sign + POST async:true, poll receipt). Box flop-loop.sh preserved as flop-loop.sh.bak-20261210-21cap.
- Fix: master flop-loop.sh (cap 2, pre-check) redeployed, loop restarted via run-loop.sh — refuses spends at 2/2. Async faucet method judged sound/working and adopted into the master (faucet-loop.sh + claim-async-faucet.mjs). Public dashboard was 502 (flop-dash restarted with the old 2711 typo command, no flop-dash-pub); flop-dash recreated on 8080 only, flop-dash-pub created on 27117 — public URL now 401.
- Voucher earned during the check: a cap-12 force session (miner 5FhWcie…, escrow 0.9) hit the 600s wrapper timeout (exit 124) but settled on-chain — vouchers 5.87 → 6.77 (+0.9, 5 mints, block 1236549), balance 7.437831 → 6.528831, flopscan-verified. State count stayed 2, so 3 sessions succeeded today though the guard counts 2.
- No grant today; Tailscale approval https://login.tailscale.com/a/l19da58df3af5a1 still pending; public SSH works. Muse VM reboot ~21:00 IST wiped the wowo known_hosts entry (re-added, fingerprint verified).
