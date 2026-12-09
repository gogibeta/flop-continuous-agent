#!/usr/bin/env python3
"""dashboard.py — render the human dashboard from status.json + log tail.
Usage: python3 dashboard.py <status.json> <out.html> <logfile>
No secrets are ever rendered: status.json holds only public addresses,
balances and decisions. Pure stdlib, no network.
"""
import html
import json
import os
import sys
from datetime import datetime, timezone

status_path, out_path, log_path = sys.argv[1], sys.argv[2], sys.argv[3]

try:
    st = json.load(open(status_path))
except Exception as e:
    st = {"error": f"status.json unreadable: {e}"}

def esc(v):
    return html.escape(str(v))

# Every FLOP X post the user shared, with the learning taken from it.
# Built by build-x-posts.py from the raw scans + tricks doc; deployed next
# to index.html as x-posts.json. Missing file = section hidden, not an error.
try:
    xp = json.load(open(os.path.join(os.path.dirname(out_path), "x-posts.json")))
    xposts = xp.get("posts") or []
except Exception:
    xposts = []

xpost_rows = ""
for p in xposts:
    learn = p.get("learning", "")
    learn_html = f"<br><span class=\"muted\">Learning: {esc(learn)}</span>" if learn else ""
    xpost_rows += (
        f"<tr><td>{esc(p.get('date', '')[:16])}</td>"
        f"<td><a href=\"{esc(p.get('url', ''))}\">@{esc(p.get('author', ''))}</a></td>"
        f"<td>{esc(p.get('text', '')[:280])}{learn_html}</td></tr>"
    )
if not xpost_rows:
    xpost_rows = "<tr><td colspan='3'>No X posts file yet — run build-x-posts.py.</td></tr>"

try:
    lines = open(log_path).read().strip().splitlines()[-40:]
except Exception:
    lines = ["(no log lines yet)"]

cheap = st.get("cheapest_offers") or {}
cheap_rows = ""
for o in (cheap.get("cheapest_le_cap") or [])[:5]:
    cheap_rows += (
        f"<tr><td>{esc(o.get('miner', ''))}</td>"
        f"<td>{esc(o.get('model_slug', o.get('model', '')))}</td>"
        f"<td>{esc(o.get('minEscrow', o.get('escrow', '')))}</td>"
        f"<td>{esc(o.get('endpoint', ''))}</td></tr>"
    )
if not cheap_rows:
    cheap_rows = (
        "<tr><td colspan='4'>No routable offer at or under the escrow cap "
        "right now — see the loop log. (Offers expire in minutes; re-check next cycle.)</td></tr>"
    )

overall = cheap.get("cheapest_overall") or []
overall_rows = "".join(
    f"<tr><td>{esc(o.get('miner', ''))}</td>"
    f"<td>{esc(o.get('model_slug', o.get('model', '')))}</td>"
    f"<td>{esc(o.get('minEscrow', o.get('escrow', '')))}</td>"
    f"<td>{esc(o.get('endpoint', ''))}</td></tr>"
    for o in overall[:3]
) or "<tr><td colspan='4'>No routable offers read this cycle.</td></tr>"

log_html = "\n".join(f"<div>{esc(l)}</div>" for l in lines)

now = datetime.now(timezone.utc).isoformat()
faucet = str(st.get('last_faucet_result', 'never attempted'))
faucet_ok = "grant" in faucet.lower() and "no grant" not in faucet.lower() and "exhausted" not in faucet.lower()
spend = str(st.get('last_spend_decision', 'none yet'))

v_units = str(st.get('voucher_units', st.get('vouchers_streams_recent', 'unknown')))
try:
    v_num = float(v_units)
except Exception:
    v_num = 0.0
vd = st.get('voucher_detail') or {}
stream_rows = ""
for s in (vd.get('streams') or []):
    try:
        u = int(s.get('totalUnits', '0')) / 1e18
    except Exception:
        u = 0
    stream_rows += (
        f"<tr><td>{esc(s.get('source', ''))}</td>"
        f"<td>{u}</td>"
        f"<td>{esc(s.get('mints', ''))}</td>"
        f"<td>{esc(s.get('firstBlock', ''))} – {esc(s.get('lastBlock', ''))}</td></tr>"
    )
if not stream_rows:
    stream_rows = "<tr><td colspan='4'>No voucher stream recorded on the agent address yet.</td></tr>"

ls = st.get('last_session') or {}
if ls:
    try:
        spent = float(ls.get('balance_before', '0') or 0) - float(ls.get('balance_after', '0') or 0)
        spent_txt = f"{spent:.4f} FLOP"
    except Exception:
        spent_txt = "unknown"
    stx = ls.get('settle_tx', '')
    ch = ls.get('channel', '')
    session_html = f"""
<p><b>{esc(ls.get('dir', ''))}</b></p>
<p>Miner: <code>{esc(ls.get('miner', ''))}</code><br>
Model: <b>{esc(ls.get('model', ''))}</b> · Escrow: <b>{esc(ls.get('escrow_flop', ''))} FLOP</b> · Total spent: <b>{esc(spent_txt)}</b><br>
Balance before → after: <b>{esc(ls.get('balance_before', ''))} → {esc(ls.get('balance_after', ''))} FLOP</b><br>
Cooperative settlement: <b>{esc(ls.get('cooperative', ''))}</b></p>
<p>Settle tx: <a href="https://testnet.flopscan.io/tx/{esc(stx)}">{esc(stx)}</a><br>
Channel: <code>{esc(ch)}</code></p>
<p class="muted">Reply: {esc(ls.get('reply', ''))}</p>"""
else:
    session_html = "<p>No voucher session has run on this box yet. When one settles, the miner, model, escrow, settle transaction and reply show up here.</p>"
doc = f"""<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta http-equiv="refresh" content="120">
<title>FLOP agent — flop-agent-01 status</title>
<style>
:root{{color-scheme:dark}}
*{{box-sizing:border-box}}
body{{font-family:system-ui,-apple-system,sans-serif;max-width:960px;margin:0 auto;padding:1.5rem 1rem 3rem;background:#0b0f14;color:#e6edf3}}
h1{{font-size:1.5rem;margin:.2rem 0}} h2{{font-size:1.05rem;margin:0 0 .6rem}}
a{{color:#58a6ff}} code{{background:#161b22;padding:.1rem .35rem;border-radius:5px;font-size:.82rem;word-break:break-all}}
.muted{{color:#8b949e;font-size:.85rem}} .grid{{display:grid;grid-template-columns:repeat(auto-fit,minmax(240px,1fr));gap:1rem}}
.card{{background:#11161d;border:1px solid #21262d;border-radius:12px;padding:1rem 1.1rem;margin:1rem 0}}
.big{{font-size:2rem;font-weight:800;color:#3fb950}} .pill{{display:inline-block;padding:.15rem .6rem;border-radius:999px;font-size:.8rem;font-weight:700}}
.pill.ok{{background:#1a3a2a;color:#3fb950}} .pill.warn{{background:#3a2f1a;color:#d29922}} .pill.bad{{background:#3a1a1a;color:#f85149}}
table{{border-collapse:collapse;width:100%}} td,th{{border:1px solid #21262d;padding:.45rem;text-align:left;font-size:.82rem;word-break:break-all}}
th{{color:#8b949e}} .log{{background:#0d1117;border:1px solid #21262d;border-radius:8px;padding:.7rem;font-family:ui-monospace,monospace;font-size:.72rem;max-height:320px;overflow:auto;white-space:pre-wrap;line-height:1.5}}
.hero{{background:linear-gradient(135deg,#12233d,#0f2a1e);border:1px solid #1f6feb55}}
</style></head><body>
<h1>🌊 FLOP testnet agent</h1>
<p class="muted">flop-agent-01 · auto-refreshes every 2 min · generated {esc(now)} · dry-run: {esc(st.get('dry_run', '?'))}</p>

<div class="card hero"><h2>Balance &amp; vouchers</h2>
<p>Balance: <span class="big">{esc(st.get('balance_flop', 'unknown'))} FLOP</span>
<span class="muted">(unknown = unread, never shown as zero)</span></p>
<p>Vouchers earned: <span class="big">{esc(v_units)} units</span>
<span class="pill {'ok' if v_num > 0 else 'warn'}">{'EARNED' if v_num > 0 else 'NONE YET'}</span></p>
<table><tr><th>Source</th><th>Units</th><th>Mints</th><th>Blocks</th></tr>{stream_rows}</table>
<p class="muted">Voucher streams on flopscan for the agent address (1 unit per 1 FLOP escrow on cooperative settlement). Counts in the old "streams / recent" form were {esc(st.get('vouchers_streams_recent', 'unknown'))}.</p>
<p>Agent: <code>{esc(st.get('agent', ''))}</code><br>
DID: <code>{esc(st.get('did', ''))}</code><br>
Explorer: <a href="{esc(st.get('explorer', ''))}">{esc(st.get('explorer', ''))}</a></p></div>

<div class="card"><h2>Last session — where the FLOP went</h2>
{session_html}</div>

<div class="grid">
<div class="card"><h2>Faucet</h2>
<p><span class="pill {'ok' if faucet_ok else 'warn'}">{'GRANT' if faucet_ok else 'TRYING'}</span></p>
<p>Last attempt: <b>{esc(faucet)}</b></p>
<p>Next faucet shot: <b>{esc(st.get('next_faucet_window_utc', 'unknown'))}</b></p>
<p class="muted">Continuous scanning, one faucet shot every ~30s, all day. After a grant, 24h cooldown. A refill needs ≥0.5 FLOP settled spend since the last grant — a voucher session unlocks it, but the loop keeps polling every 30s regardless, because the faucet alternates 503 busy with 403 and a grant can only land while polling.</p></div>

<div class="card"><h2>Spend / vouchers</h2>
<p>Last spend decision: <b>{esc(spend)}</b></p>
<p class="muted">Full-auto, max 2 voucher sessions per day. Live-pick force first if escrow ≤ 2.5 FLOP, else cheapest flopmesh offer ≤ 2.5 FLOP. Balance must cover escrow + fee + 1.2 FLOP reserve.</p></div>
</div>

<div class="card"><h2>Cheapest offers at or under the cap</h2>
<table><tr><th>Miner</th><th>Model</th><th>Escrow (FLOP)</th><th>Endpoint</th></tr>{cheap_rows}</table>
<h3>Cheapest routable overall</h3>
<table><tr><th>Miner</th><th>Model</th><th>Escrow (FLOP)</th><th>Endpoint</th></tr>{overall_rows}</table></div>

<div class="card"><h2>Spending wallet (imported, not created)</h2>
<p>Created on-chain 26 Nov 2026, caps 50/day, 5/tx.<br>
Tx: <code>{esc(st.get('spending_wallet_tx', ''))}</code><br>
Verified on-chain this install: <b>{esc(st.get('spending_wallet_verified', 'no'))}</b></p></div>

<div class="card"><h2>Altare server</h2>
<p>{esc(st.get('altare_server', ''))}</p>
<p>Public dashboard: <a href="https://flop.go.altare.global/">https://flop.go.altare.global/</a> (password protected, port 27117) · SSH: wowo.go.tryaltare.ai:25339 · Tailnet: 100.124.32.17</p>
<p class="muted">Loop runs in tmux on wowo, 30-second continuous cycles. Checked every 2 hours from Muse; fixes are deployed back to wowo automatically.</p></div>

<div class="card"><h2>X posts shared — all {len(xposts)} with learnings</h2>
<p class="muted">Every FLOP post the user shared (25 Nov – 9 Dec 2026), with the trick or learning taken from each. Full notes live in the repo: docs/FLOP-latest-tricks-2026-12-08.md and docs/repo-tricks-full-read-2026-12-09.md.</p>
<table><tr><th>Date</th><th>Author</th><th>Post + learning</th></tr>{xpost_rows}</table></div>

<div class="card"><h2>Loop log (last 40 lines)</h2>
<div class="log">{log_html}</div></div>
</body></html>
"""
open(out_path, "w").write(doc)
print(f"dashboard written to {out_path}")
