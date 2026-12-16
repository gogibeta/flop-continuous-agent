# Session prompts — exact templates the daemon sends

Source of truth: `PROMPT_POOL` in `agent/rust-fleet/src/guards.rs`.
This file mirrors it for readability; if they ever disagree, the code
wins and this file is stale.

## How a prompt is chosen

- 18 diverse prompts, per-agent offset:
  `PROMPT_POOL[(attempts_today + agent_num*7) % 18]` — fleet/parallel
  sessions never send identical prompts in the same window.
- Prompt token estimate for escrow sizing: `chars / 4`.
- Passed to bridges via the `PROMPT` environment variable only — never
  argv, never logged in command files.
- Hard session limits around every prompt: `max_tokens = 1536`
  (config validation refuses anything else), session duration clamped
  to 600–1200s, wrapper timeout 1800s.

## Why this size

Verified live (see `agent/bridges/run-settled-session.sh` header):
`--max-tokens 4096` makes offer sessions fail matching, and
~3500-word prompts hang miner close and strand escrow; 96 tokens
truncates replies. Regime B (voucher=compute Gn x ~2e-8): Gn/token 32B 66 > 14B 30 >
8B 17 > 4B 9, model rank follows Gn. Working point is a ~1,300-word
structured analysis request with 1536 output tokens — long enough to earn on real compute, short
enough to settle. Prompts must be real jobs, not fake loops.

## The pool

1. > Write a comprehensive ~900-word technical analysis of state-channel settlement and off-chain payment-channel architectures in decentralized inference networks. Cover cryptographic commitment schemes, HTLC and voucher-based metering, dispute-resolution windows, on-chain finality vs. off-chain throughput trade-offs, griefing and liveness attack vectors, and concrete mitigation strategies.

2. > Write a comprehensive ~900-word technical analysis of verifiable compute and deterministic inference metering in peer-to-peer GPU and LLM networks. Cover token-level accounting, cryptographic attestation vs. optimistic verification, latency and overhead trade-offs, Sybil and collusive-miner defenses, dynamic fee markets, and incentive alignment.

3. > Write a comprehensive ~900-word technical analysis of decentralized peer-to-peer mesh routing, NAT traversal, and adaptive congestion control for high-throughput AI inference workloads. Cover DHT and gossip discovery, multi-hop relay economics, backpressure and circuit-breaker mechanisms, tail-latency optimization, and fault-tolerant failover.
