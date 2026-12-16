# prompts/ — change log by date + session prompt templates

Dated notes on what changed in the fleet and why, written so a future
operator (or agent) can reconstruct the reasoning without re-deriving it
from code. Engineering bug history lives in `docs/MISTAKES.md`; this
folder is the shorter "what changed on this date vs the previous state"
record, plus the exact session prompts the daemon sends miners.

| File | What |
|---|---|
| `2026-12-16.md` | Adaptive escrow, funded SDK 100x/fee 1.25, classifier fix, reclaim budget + below-1 dip queue, path gating, regime breaker, faucet treasury gate, spec pin 1014057, miner demotion, new proxies |
| `2026-12-17.md` | CLI 0.12.2/SDK 0.17.2 for runtime 1014057, ip_daily_budget park, never-ack 6h, RPC retry/fail-fast, starter grant 5 |
| `session-prompts.md` | The 3 rotating session prompts (`PROMPT_POOL`), sizing/rotation rules, hard limits |

Rules for entries here: no secrets, no wallet addresses, no proxy
credentials, no host IPs — placeholders only, same as the rest of the
repo. Guard changes are recorded with their exact scope (which agents,
which path); a change that applies only to the funded SDK path must say
so, because CLI/low-balance limits deliberately stay tighter.
