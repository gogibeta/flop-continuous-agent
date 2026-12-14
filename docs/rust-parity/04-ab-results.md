# CPU A/B results — 14 Dec 2026 (staging only, no live switch)

## Shell baseline (live, wowo cgroup cap 1.3 vCPU)
- Reconstruction: cumulative usage 176,259 CPU-s / uptime 11d7h53m = 0.180 vCPU mean; throttled 195,678s (1.11x usage). No stored 24h series; true 24h mean unrecoverable.
- Live sampler 07:30:02-08:00:33Z (31 samples): 1.226 vCPU avg = 94.3% cap; post-backup 1.212; last 15m 1.166; median minute 1.29 (at cap); throttled +2,503s.
- Categories mean: bash 55.8 procs/208MB RSS, node 5.3/932MB, python 3.8/41MB, tailscaled 33MB; cgroup mem mean 1.72GB max 2.44GB; tmux 25 constant.
- Raw: ../backups/cpu-baseline-2026-12-14/ (README-baseline.md, samples.csv). Sampler self-terminates ~08:30Z; re-retrieve /tmp/flop-cpu-baseline-2026-12-14.csv for full hour.

## Rust staging (wowo /opt/flop-rust-staging, dry-run, live fleet untouched)
- self-test PASS, exact guards (24/day, cap2.5, reserve1.2/0.05, fee1.0, ratio0.5, ceiling>=49x, floor0.6/0.5, tokens1536, concurrent5).
- simulate cycles=3 agents=10: wall 4.640s (saturated cgroup), cpu_ms=1330 (44ms/agent-cycle), rss 1.3->2.6MB, http_calls=13 shared, all spend refused.
- Local simulate cycles=30: wall 6.750s, cpu 9.780s, rss 2.9MB, http_calls=13.
- cpu-bench wowo: 2M guard evals 5.82ms (344M/s), rss 0.86MB. Binary musl static 1.2MB.
- Tests: 39 unit + 2 integration pass. Dashboard staging: 401 no/wrong auth, 200 + 11 tabs + APIs.

## Verdict
Rust removes bash/python process churn and 10x duplicated polling; daemon RSS ~3MB vs shell categories ~1.18GB RSS. It does NOT remove Node CLI session cost or Altare host throttling, and staging simulation is not a live apples-to-apples window. Improvement is strongly indicated for the daemon/polling layer, unproven for total live cgroup CPU until shadow + one-agent canary with denominators (cycles, HTTP by endpoint, CLI invocations, sessions). Per user scope: agent-01/06 earning path stays shell; no switch without explicit approval after proof.
