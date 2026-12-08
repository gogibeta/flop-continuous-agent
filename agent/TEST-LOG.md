# TEST LOG — continuous agent dry-run (8 Dec 2026, ~18:33–18:35 UTC / 9 Dec 00:03–00:05 IST)

System: `~/workspace/flop-testnet/continuous-agent/`, loop `flop-loop.sh`,
dashboard `dashboard.py` + `serve-dashboard.sh`. Agent flop-agent-01,
CLI 0.11.1 (local install), runtime 1014049. **No spend, no claim, no
room post, no key copied anywhere. All reads only.**

## Test 1 — one dry-run cycle (final run, after the flopmesh-parse fix)

Command: `./flop-loop.sh --once --dry-run` (exit 0, ~15 s). Full log saved
in `logs/dry-run-test-2026-12-08.log` (13 INFO lines). Key lines:

```
2026-12-08T18:34:39Z [INFO] cycle start (mode=once dry_run=1 interval=30m faucet_window=3h)
2026-12-08T18:33:27Z [INFO] identity: agent=5GFHARePp7CYxK4yiC8b4nK5U56TekeCBBZJV88gUAPXD3PJ did=did:key:z6MkruSoTXAiQkzv3CcYWWLzy22RfNs6s5VViDPxtX3SbKV5
2026-12-08T18:33:27Z [INFO] identity: keystore present at /home/hatch/workspace/flop-testnet/keys/agent-01.json
2026-12-08T18:33:33Z [INFO] identity: CLI version=0.11.1 (want 0.11.1 for runtime 1014049)
2026-12-08T18:33:37Z [INFO] identity: keys inspect matches agent address
2026-12-08T18:33:39Z [INFO] identity: spending wallet verified on-chain (createWallet in tx history; caps 50/day, 5/tx; tx 0xa4b42209...47852)
2026-12-08T18:34:53Z [INFO] offers: flopmesh: 32 offers, 32 routable | cheapest routable escrows (FLOP): [3.5, 3.5, 3.5, 3.5, 3.5] | mailbox: 20 offers, routable=0 | live-pick: miner 5GdiJAZLRpB4Ps3N8XsXCALwLgyrsSb5beV9xuZQsKevZmA3, endpoint https://m2.138-201-203-184.sslip.io, max_flop 1, min_escrow_flop 0.9
2026-12-08T18:34:53Z [INFO] spend: REFUSED (dry-run) — plan only. Cheapest <= 2.5 FLOP offers: {"cheapest_le_cap": [], ...}
2026-12-08T18:34:53Z [INFO] cycle done
```

Plus (from the full log, not the grep): balance line
`balance: free=4.635685 FLOP (source: flopscan, CLI fallback)`,
vouchers `flopscan streams/recent counts=0 0`, faucet
`DRY-RUN — would try (a) claim-agent-faucet.mjs 2-step flow once, then
(b) CLI faucet-request burst; no room post, no claim sent`,
reclaim `DRY-RUN — would run read-only channel check; no finalize, no
timeout tx`, and status `wrote status.json, status-2026-12-08.md, dashboard index.html`.

## What the dry-run proved

- **Balance re-verified live: 4.635685 FLOP** — matches the 5–8 Dec
  verified figure 4.63568490503 FLOP. Unchanged.
- **Vouchers still none:** flopscan `/vouchers` returns `streams: []`,
  `recent: []` at finalized block ~1,111,824 (also checked by the
  liveness worker, 8 Dec 18:28 UTC).
- **Identity import works:** `flop keys inspect` matches the agent
  address; spending wallet verified on-chain from the tx history
  (createWallet present); nothing was created or recreated.
- **Offer scan works:** flopmesh 32 offers / 32 routable, cheapest 3.5
  FLOP — **no flopmesh offer at or under the 2.5 cap at test time**.
  Mailbox 20 offers / 0 routable (venue null). Live-pick returns a
  ready 1-FLOP force session (miner 5GdiJAZLRpB4Ps3N8XsXCALwLgyrsSb5beV9xuZQsKevZmA3,
  endpoint https://m2.138-201-203-184.sslip.io, min escrow 0.9,
  open fee 0.05 FLOP at test time) — that is the only ≤2.5 path live
  right now, and it needs the same CONFIRM_SPEND=yes as any spend.
- **Spend refused correctly:** dry-run → plan-only, exit 0.
- **Faucet attempt logged, not sent:** dry-run skips both claim methods.

## Test 2 — dashboard serving (local)

Command: `DASHBOARD_PORT=8080 ./serve-dashboard.sh` in background, then
`curl http://127.0.0.1:8080/`.

- `dashboard HTTP 200, 11271 bytes`.
- Page renders all panels with real dry-run data: balance 4.635685 FLOP,
  vouchers 0 0, last faucet attempt "dry-run: skipped (would attempt)",
  next faucet window 2026-12-08T21:33:42Z, spend decision
  "refused: dry-run", cheapest-overall table (3.5 FLOP offers),
  spending-wallet tx + verified=yes, Altare wowo note.
- `status.json` served alongside the HTML (same directory).
- No fake numbers: every figure on the page comes from `status.json`,
  which the loop wrote from live reads.

## Bug found and fixed during testing

- First dry-run parsed flopmesh as "0 offers, 0 routable": the API
  returns `{"data": [...], "updatedAt": ...}` with each offer nested
  under `offer` and `minEscrow` in wei (string). The parser now
  flattens `data[]`, converts wei→FLOP, and the second run reads
  32/32 correctly. Same fix applied to the mailbox parse.

## Not tested (needs a live decision / the box)

- Real faucet burst (needs a live window; dry-run skips it by design).
- Real spend (needs CONFIRM_SPEND=yes + explicit cap + a ≤cap offer).
- Reclaim transaction (needs a stuck channel + confirmation).
- Deploy on wowo (needs SSH/Tailscale to the box; deploy script is
  written and syntax-checked, not yet run on the box).
- Public Altare domain (not possible with the current token — see README).

## 9 Dec 2026 ~04:00 IST — FIRST VOUCHER EARNED (live session, manual)

User: "implement the learning and spend and earn voucher... at any cost
before 00:00 IST". Learnings from the 5 new X posts applied first:
- --max-duration now passed for EVERY via mode (was force-only). Offer
  path gets MAX_DURATION=600; force keeps 1200. AttestationStale fix
  (Linh): a <600s channel times out before the miner publishes
  evidence (~2-3 min), settle rejected, no voucher.
- Offer ranking now prefers maxDuration >= 600 (offer carries the
  field; sample 3600). Short-duration offers only as fallback.
- BUG FOUND: probe_miner sent a 16-byte challenge (32 hex chars) but
  miners require 32 bytes of lowercase hex (64 chars) — HTTP 400
  "challenge must be 32 bytes of lowercase hex without 0x". Every
  probe failed, so the loop refused EVERY spend. That is a second
  reason nothing happened before, besides the 2.5 cap. Fixed to
  head -c 32; all four probed miners then returned ready:true.
- Fee spike fixed network-side (Kriptolia): 1000x -> max 100x. Morning
  fees lowest (Mitsuri). No code change; fee gate already 1.0, live
  open fee quoted 0.05.

Market at spend time: NO offer <= 2.5 FLOP (cheapest 3.5). Live-pick
force: qwen/qwen3-8b, miner 5GdiJAZLRpB4Ps3N8XsXCALwLgyrsSb5beV9xuZQsKevZmA3,
endpoint https://m2.138-201-203-184.sslip.io, escrow 3.5, open fee 0.05,
RPC wss://38-9-98-155.sslip.io, ready:true on re-probe. Manual
one-off session via run-settled-session.sh (CONFIRM_SPEND=yes,
VIA=force, MAX_DURATION=1200), tmux flop-spend.

RESULT — SETTLED, VOUCHER EARNED:
- Session dir: /opt/flop-agent/sessions/20261208T223007Z-5GdiJAZL
- CLI exit 0, reply received (photosynthesis, 96 tokens, finish length)
- Channel 0x48bf065095d6d1196a7f7ff8de60a02123afc986e323d48f180b4be5530468bf
- settle_tx 0xce29d6a7c104ffdc6bdd4fc2724efefda16b74ca467842efe3b7788a9b32739e
  (computeChannel.settle, sender = miner, block 1125520, cooperative: true)
- Balance 4.635685 -> 1.126703 (spent 3.509 total: 3.5 escrow + ~0.009 fee)
- VOUCHERS: flopscan /vouchers now shows 1 stream, 1 mint,
  totalUnits 3.5e18 = **3.5 voucher units**, first/last block 1125520.
  First voucher ever earned on this agent. (4 Dec 4.5-escrow offer
  session earned 0 — it predates runtime 1014049 / CLI 0.11.1.)
- Faucet gate (>=0.5 settled spend) should now pass; loop keeps
  shooting every 30s (503 busy at last check, retry ~23-34s). No grant
  landed yet as of 04:14 IST.
- spend_count_today set to 1 on wowo (manual session counts toward the
  2/day cap); loop will not spend twice more today.

## Dashboard fix (same night, user complaint: "no voucher earned or not,
## where spend, nothing showing")

The voucher WAS earned (3.5 units) but the dashboard hid it:
- voucher parser only summed int/float fields, but flopscan returns
  totalUnits as a STRING ("3500000000000000000") -> units read 0.0.
  Fixed: int() coercion.
- Parser also summed streams[] + recent[] (same mint twice) -> 7.0.
  Fixed: streams only, recent as fallback when streams empty.
- Dashboard had no session section at all. Added: voucher_detail.json
  (streams/mints/blocks) saved by voucher_check; write_status adds
  voucher_units + last_session (miner, model, escrow, channel,
  settle_tx, cooperative, reply snippet, balance before->after);
  dashboard.py renders "Vouchers earned: 3.5 units" + EARNED pill +
  stream table + "Last session — where the FLOP went" card.
- Verified live on wowo 04:14 IST: index.html shows 3.5 units, EARNED,
  1.126703, 4.635685, settle tx 0xce29d6a7.
