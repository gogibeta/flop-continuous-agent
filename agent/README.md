# agent/

- `rust-fleet/` — the Rust daemon source (`flop-fleetd`). This is the
  system. Build: `cargo build --release --target x86_64-unknown-linux-musl`.
- `bridges/` — Node scripts the daemon still shells out to:
  `run-settled-session.sh` (session-open wrapper: official
  `@flop-labs/cli` by default), `run-session-sdk.mjs` (funded-only
  SDK-direct open, `maxFeeMultiplierRaw` per-agent (default 85x, max 100x; fee gate <=1.25 funded-only), enabled per agent via
  `state/session_open_mode` = `sdk`),
  `claim-async-faucet.mjs` (faucet fallback; native Rust is default),
  `reclaim-timeout.mjs` (reclaim fallback; native is shadow),
  `find-channel-by-tx.mjs` (hourly stranded-channel scan).
  Setup copies these into each agent directory.

The old shell loop system was removed from this repo on 15 Dec 2026;
the Rust daemon replaced it live on 14 Dec 2026. Rollback scripts in
`rust-fleet/deploy/` restore the previous binary (or a legacy shell
install if you still have one on the box).
