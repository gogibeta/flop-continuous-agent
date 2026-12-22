# agent/

- `rust-fleet/` — the Rust daemon source (`flop-fleetd`). This is the
  system. Build: `cargo build --release --target x86_64-unknown-linux-musl`.
- `bridges/` — Node scripts the daemon still shells out to:
  `run-settled-session.sh` (session-open wrapper: official
  `@flop-labs/cli` by default), `run-session-sdk.mjs` (funded-only
  SDK-direct open, `maxFeeMultiplierRaw` per-agent (default 85x, max 110x #118; fee gate <=1.38 funded-only), enabled per agent via
  `state/session_open_mode` = `sdk`), `run-session-sdk-multi.mjs`
  (multi-turn auto-escalation ladder DEFAULT every agent,
  18 Dec 2026 #95: flag `auto`/missing/`on`/invalid = persisted
  rung in `state/escalation.json`, rungs 4/5/8/12/16
  full-context then 24/30 turns / 2400-3600s / 7.5M..40M Gn
  target, clean settle +1, settle-fail -2, turn-fail -1,
  parallel funded<=6 friends<=3 fleet<=16 (probe/low single);
  explicit `canaryN|onN` 2..128 and `off` are manual
  overrides; friends/low under CLI guards
  escrow<=2.5/fee<=1.0/48x bridge),
  `claim-async-faucet.mjs` (faucet fallback; native Rust is default),
  `reclaim-timeout.mjs` (reclaim fallback; native is shadow),
  `find-channel-by-tx.mjs` (hourly stranded-channel scan).
  Setup copies these into each agent directory.

The old shell loop system was removed from this repo on 15 Dec 2026;
the Rust daemon replaced it live on 14 Dec 2026. Rollback scripts in
`rust-fleet/deploy/` restore the previous binary (or a legacy shell
install if you still have one on the box).
