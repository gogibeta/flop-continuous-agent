# frontend/

`dashboard.py` is the dashboard frontend source: it renders the
HTML/CSS/JS dashboard (fleet overview + one tab per agent, balances,
vouchers, faucet countdown, session history) from each agent's
`dashboard/status.json`. The Rust daemon runs it for agent-01 each
cycle and serves the result behind Basic Auth (`flop` + your
password, salted SHA-256 hash only) on ports 8080 (local) and
27117 (public), plus `/api/live` and `/api/fleet` JSON.
Setup copies it into every agent directory.
