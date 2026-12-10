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

## 10 Dec 2026 — max-earn package deployed (22:36–23:04 IST)

User tapped "Do it all — max earning" (22:12 IST) after the 9 Dec voucher
formula change (vouchers = min(escrow, G_n × 2e-8), retroactive, cutoff
block unpublished; our 6.77 total provisional). Deployed + verified live:
- Live-pick force 8b → 4b (8b stopped being served by live-pick).
- flop-catalog picker added for 14B (ready24h ≥ 0.9, fresh price, escrow
  0.6–1.5, live mailbox offer taken before opening; falls back to
  live-pick 4b, then flopmesh).
- MAX_SPENDS_PER_DAY 2 → 12, keeping the balance+reserve pre-check and
  the 1.2 reserve. SPEND_MAX_ESCROW_FLOP 2.5 → 1.5, prefer escrow ≥ 0.6.
- CLI 0.11.1 → 0.12.0 (tested in /opt/flop-agent/cli-0.12.0-test first;
  cli-0.11.1-bak kept as rollback). SDK 0.17.0 not needed.
- Occupancy filter: skip a live-pick miner with in_progress ≥ 12 (seen
  firing live on a miner at 14). Wrapper-failure cooling 45 → 120 min,
  per-miner settle outcomes in state/miner_outcomes.json.
- Reclaim --scan mode in find-channel-by-tx.mjs; dashboard voucher
  economics line. MISTAKES.md #28.
- Verified live: catalog pick seen (14B, escrow 1.48, ready24h 0.917);
  force CONFIRMED 0.9 FLOP 4b (refused on a flopscan 503 — guard working,
  nothing spent); balance 6.528831 / vouchers 6.77 / 5 mints on flopscan;
  dashboard 401; master==wowo sha256; GitHub commits 3bf0a8fb + e89e7e5b.
- GitHub Contents API PUT returned empty-body 500s 6x that evening
  (request id 1F17:3CE4B6:1A1AFE9:4B3F1BA:6B1ADD9C; status page green) —
  pushed via the Git Data API instead. Fallback scripts:
  ~/workspace/flop-testnet/github-push-via-gitdata.py and
  github-push-one-via-gitdata.py. put-file worked again later.
- Yield note (honest): at the community-measured 2e-8 FLOP/G_n, a
  2048-token 14B session earns ~0.0013 vouchers — ~0.016/day at 12
  sessions. The formula, not throughput, now caps yield.

## 10 Dec 2026 — two stalls found during verification, dashboard bug (22:55–23:10 IST)

- STALL: the loop wedged 6+ min on an unwrapped CLI balance read —
  wss://testnet.flop.network stalls from wowo (same stall wedged
  --scan 21+ min and stopped reclaim log updates since 16:04Z, so
  timeout reclaim is effectively paused until the WS connects again;
  the loop survives via timeout 180). Fixed with timeout 120 on the
  CLI balance call and the CLI faucet-request shots (MISTAKES #29);
  loop restarted, cycling again. run-loop.sh == run-loop-wowo.sh on
  wowo now (both carry the current wrapper: cap 12, escrow 1.5).
- DASHBOARD BUG: header read "Vouchers earned: units / NONE YET" while
  the table below said 6.77 — a failed flopscan fetch left v='unknown'
  (one word), awk '{print $3}' yielded '', and the loop overwrote the
  recorded 6.77 with an empty string. Fixed: dashboard.py falls back
  to summing the last-good voucher_detail streams and shows an UNKNOWN
  pill instead of NONE YET; live state repaired to 6.77, header
  verified 6.77 EARNED. Root-cause loop fix (only overwrite the voucher
  total when the parse is numeric, keep last good) is MISTAKES #30.
- 14B SESSIONS: first live 14B attempt 17:31:48Z (miner 5GCF2LAo,
  offer path) FAILED before opening a channel — "RPC unreachable:
  could not connect to wss://testnet.flop.network", no FLOP spent,
  no voucher, nothing stranded (flopscan before/after balances
  identical, txCount 42). Second catalog 14B attempt 17:45:41Z
  (miner 5HTo9g4F, 0.65 FLOP) failed too, wrapper exit 1, miner
  cooled 120 min. A live-pick force 4b session (miner 5FEQkKrD, 0.9
  FLOP) started 18:03:27Z and is running. The 14B path is deployed
  but has not settled live yet.
- Spend today 2/12 at last check. Next grant window ~22:54 UTC 10 Dec.

## 10 Dec 2026 — full sync to GitHub for friends (23:33 IST)

User: commit everything in Altare to GitHub so friends can replicate it
by replacing placeholders with their own keys, and update all guides.
- Diffed every file: master == wowo == repo for all code/docs EXCEPT
  flop-loop.sh, which is newer in master + GitHub (#30 fix) than on
  wowo (#29) — deploy deferred because a session was running; do NOT
  restart flop-loop while a session runs.
- Stale copies found and fixed: repo run-loop-wowo.sh was the old
  cap-2/escrow-2.5 version (master had cap 12/escrow 1.5); repo
  dashboard.py and find-channel-by-tx.mjs were pre-#30/pre---scan;
  wowo README.md/TEST-LOG.md/run-loop-wowo.sh were stale.
- Placeholders: every friend-supplied value is now an explicit
  PLACE_YOUR_<THING>_HERE in README.md, docs/SETUP-ALTARE-A-Z.md,
  docs/FLOP_testnet_agent_guide_for_friends.md, agent/README.md and
  agent/config.env.example (same wording everywhere): keystore JSON,
  keystore password, dashboard password, proxy list (optional),
  GitHub PAT (only if forking), Altare server id / SSH allocation /
  tailnet IP. Spending wallet is NOT a placeholder — the CLI creates
  it on-chain.
- .gitignore now also covers proxies.txt, .env, cli/, claim-deps/,
  node_modules/, cli-0.11.1-bak/; the broad dashboard/ entry narrowed
  to dashboard/index.html + dashboard/status.json so
  dashboard/x-posts.json stays committable.
- Guides updated to the current system (CLI 0.12.0, cap 12, escrow
  1.5 with ≥0.6 floor, 1.2 reserve + pre-check, catalog 14B first,
  occupancy ≥12, 120-min settle cooling, reclaim --scan, dashboard
  economics, voucher formula + provisional 6.77, async faucet lane +
  proxy rotation claim-only, timeout 120/180, WS-stall note).

## RPC fix — 10 Dec 2026 18:25 UTC (MISTAKES #31)
- Root cause: `wss://testnet.flop.network` 429s ("Too many connections")
  from wowo's shared Altare egress IP 23.109.214.191 (verified: raw `ws`
  handshake 429 in 0.55s x3; HTTPS JSON-RPC POST also 429; plain GET
  returns 404 fast). The SDK retries a 429 forever, so calls hung.
- Fix: `FLOP_RPC_URL` (default `wss://flop-testnet-rpc.publicnode.com`,
  WS open 0.11s, 27 peers) — CLI `--rpc` on balance/faucet/session,
  wrapper `RPC` default, reclaim + find-channel read the env var,
  `run-loop-wowo.sh` exports it (live entry `run-loop.sh` is a copy).
- Verified same evening: CLI balance 4.710802 in ~7s; reclaim dry-run
  head 1242060; reclaim log updating again (first time since 16:04Z);
  `--scan` recovered 4 channel ids (incl. the 17:49 force-open
  0x9a7cc2… and the 18:03 force-open 0x24f06a20…); 17:49 channel
  reclaimed (+0.886 net, balance → 5.596558 on flopscan), 0x07791c32…
  reclaimed by the loop shortly after (+0.866 → 6.462480). 18:03
  channel still Open, timeout block 1242581 — loop reclaim takes it.
- `--scan` now also matches `forceOpen` txs (reads the id from
  ForceOpenRequested) — it previously only matched `openChannel`.
- Loop restarted 18:30:40Z with the new code (#30 voucher fix live:
  "keeping last good total 6.77" in the log). Sessions after the fix
  fail on stale signed offers ("no live signed offer matches..."),
  no channel, nothing spent — a stale-offer race, not the RPC.

## Persistent async claim (P1–P4), 10 Dec 19:45–19:48 UTC
- Old pattern signed a FRESH claim with a fresh nonce every ~30s and
  polled 135s, then shot again — likely holding multiple queue
  positions. The old script also never read the `receipt` field from
  a 202 body, so an admitted claim would never have been polled.
- New: one claim pending at a time. `state/faucet_claim.json` holds
  nonce + receipt + status + nextAt (mode 600). The loop polls the
  receipt (GET .../status, Bearer) across cycles, reuses the nonce on
  a queue-busy refusal, mints fresh only on a definitive refusal, and
  waits until nextEligibleAt/nextFreeAt when a refusal carries one.
  Poll shape verified live: a status read with a bogus receipt
  returned 404 `receipt_unknown` (the endpoint + Bearer auth is
  real). Live submit test: 503 faucet_busy, reusable=true, same
  nonce accepted twice. Deployed 19:45 UTC, flop-faucet restarted
  (flop-loop untouched — a session was running); log shows the same
  nonce across 7+ consecutive shots, proxies still rotating.
- The async lane has still never landed a grant (9 Dec grant was the
  CLI path). Next window ~22:54 UTC 10 Dec is its first real test.
  A 202 admission (receipt shape) is still unverified live — the
  atoms shape (receipt + /status + Bearer) is implemented from the
  SDK 0.17 pattern.
- Balance at deploy: loop's own read 3.567357 FLOP, vouchers 6.77
  (flopscan API flapping Era-T at verification time; loop reads
  agree). No guard changes, no polling-rate change, proxies
  claim-only as before.
