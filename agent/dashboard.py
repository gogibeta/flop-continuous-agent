#!/usr/bin/env python3
"""dashboard.py — render the human dashboard from status.json + live log viewer.
Usage: python3 dashboard.py <status.json> <out.html> <logfile>
No secrets are ever rendered: status.json and /api/logs hold only public
addresses, balances, decisions, and sanitized log lines. Pure stdlib.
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

# Also read faucet-loop log as static fallback if JS hasn't loaded yet
day_utc = datetime.now(timezone.utc).strftime("%Y-%m-%d")
faucet_log_path = os.path.join(os.path.dirname(log_path), f"faucet-loop-{day_utc}.log")
try:
    faucet_lines = open(faucet_log_path).read().strip().splitlines()[-40:]
except Exception:
    faucet_lines = ["(no faucet-loop lines yet)"]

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
faucet_fallback_html = "\n".join(f"<div>{esc(l)}</div>" for l in faucet_lines)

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
<title>FLOP agent — flop-agent-01 status &amp; live logs</title>
<style>
:root{{color-scheme:dark}}
*{{box-sizing:border-box}}
body{{font-family:system-ui,-apple-system,sans-serif;max-width:1040px;margin:0 auto;padding:1.5rem 1rem 3rem;background:#0b0f14;color:#e6edf3}}
h1{{font-size:1.5rem;margin:.2rem 0}} h2{{font-size:1.05rem;margin:0 0 .6rem}}
a{{color:#58a6ff}} code{{background:#161b22;padding:.1rem .35rem;border-radius:5px;font-size:.82rem;word-break:break-all}}
.muted{{color:#8b949e;font-size:.85rem}} .grid{{display:grid;grid-template-columns:repeat(auto-fit,minmax(240px,1fr));gap:1rem}}
.card{{background:#11161d;border:1px solid #21262d;border-radius:12px;padding:1rem 1.1rem;margin:1rem 0}}
.big{{font-size:2rem;font-weight:800;color:#3fb950}} .pill{{display:inline-block;padding:.15rem .6rem;border-radius:999px;font-size:.78rem;font-weight:700}}
.pill.ok{{background:#1a3a2a;color:#3fb950}} .pill.warn{{background:#3a2f1a;color:#d29922}} .pill.bad{{background:#3a1a1a;color:#f85149}} .pill.info{{background:#16283d;color:#58a6ff}}
table{{border-collapse:collapse;width:100%}} td,th{{border:1px solid #21262d;padding:.45rem;text-align:left;font-size:.82rem;word-break:break-all}}
th{{color:#8b949e}} .log{{background:#0d1117;border:1px solid #21262d;border-radius:8px;padding:.7rem;font-family:ui-monospace,monospace;font-size:.75rem;max-height:440px;overflow:auto;white-space:pre-wrap;line-height:1.55}}
.hero{{background:linear-gradient(135deg,#12233d,#0f2a1e);border:1px solid #1f6feb55}}
.stats-bar{{display:flex;flex-wrap:wrap;gap:.5rem;margin:.6rem 0 .8rem}}
.stat-box{{background:#0d1117;border:1px solid #21262d;border-radius:8px;padding:.45rem .7rem;font-size:.8rem}}
.stat-box b{{font-size:.95rem;display:block}}
.tabs{{display:flex;flex-wrap:wrap;gap:.4rem;align-items:center;margin-bottom:.6rem}}
.tab-btn{{background:#161b22;color:#c9d1d9;border:1px solid #30363d;border-radius:8px;padding:.38rem .75rem;font-size:.82rem;cursor:pointer;font-weight:600}}
.tab-btn.active{{background:#1f6feb;color:#fff;border-color:#388bfd}}
.log-controls{{display:flex;flex-wrap:wrap;gap:.5rem;align-items:center;margin-bottom:.6rem}}
.log-controls input{{background:#0d1117;color:#e6edf3;border:1px solid #30363d;border-radius:6px;padding:.35rem .6rem;font-size:.82rem;flex:1;min-width:180px}}
.log-row{{padding:.2rem .35rem;border-bottom:1px solid #161b22}}
.log-row.c-ok{{color:#3fb950;background:#102318}}
.log-row.c-503{{color:#e3b341}}
.log-row.c-429{{color:#f0883e}}
.log-row.c-err{{color:#f85149;background:#241214}}
.log-row.c-info{{color:#c9d1d9}}
.ts{{color:#8b949e;margin-right:.45rem}}
</style></head><body>
<h1>🌊 FLOP testnet agent</h1>
<p class="muted">flop-agent-01 · live logs auto-refresh every 5s · page snapshot {esc(now)} · dry-run: {esc(st.get('dry_run', '?'))}</p>

<div class="card hero"><h2>Balance &amp; vouchers</h2>
<p>Balance: <span class="big" id="live-bal">{esc(st.get('balance_flop', 'unknown'))} FLOP</span>
<span class="muted">(unknown = unread, never shown as zero)</span></p>
<p>Vouchers earned: <span class="big">{esc(v_units)} units</span>
<span class="pill {'ok' if v_num > 0 else 'warn'}">{'EARNED' if v_num > 0 else 'NONE YET'}</span></p>
<table><tr><th>Source</th><th>Units</th><th>Mints</th><th>Blocks</th></tr>{stream_rows}</table>
<p class="muted">Voucher streams on flopscan for the agent address (1 unit per 1 FLOP escrow on cooperative settlement).</p>
<p>Agent: <code>{esc(st.get('agent', ''))}</code><br>
DID: <code>{esc(st.get('did', ''))}</code><br>
Explorer: <a href="{esc(st.get('explorer', ''))}">{esc(st.get('explorer', ''))}</a></p></div>

<div class="card">
<h2>📡 Live Logs &amp; Faucet Telemetry (Human-Readable)</h2>
<div class="stats-bar" id="telemetry-bar">
  <div class="stat-box"><span class="muted">Today Shots</span><b id="st-total">—</b></div>
  <div class="stat-box"><span class="muted">200 Grants</span><b id="st-200" style="color:#3fb950">—</b></div>
  <div class="stat-box"><span class="muted">503 Busy</span><b id="st-503" style="color:#e3b341">—</b></div>
  <div class="stat-box"><span class="muted">429 IP Lock</span><b id="st-429ip" style="color:#f0883e">—</b></div>
  <div class="stat-box"><span class="muted">429 Addr Rate</span><b id="st-429ad" style="color:#f0883e">—</b></div>
  <div class="stat-box"><span class="muted">Timeouts</span><b id="st-to" style="color:#f85149">—</b></div>
  <div class="stat-box"><span class="muted">Healthy Proxies</span><b id="st-prox" style="color:#58a6ff">—</b></div>
  <div class="stat-box"><span class="muted">Direct IP Lock</span><b id="st-dir">—</b></div>
</div>
<div class="tabs">
  <button class="tab-btn active" data-tab="faucet_loop" onclick="selectTab('faucet_loop')">Faucet Loop</button>
  <button class="tab-btn" data-tab="main_loop" onclick="selectTab('main_loop')">Main Agent Loop</button>
  <button class="tab-btn" data-tab="faucet_raw" onclick="selectTab('faucet_raw')">Raw Faucet JSON</button>
  <button class="tab-btn" data-tab="reclaim" onclick="selectTab('reclaim')">Reclaim Logs</button>
  <button class="tab-btn" data-tab="proxies" onclick="selectTab('proxies')">Proxy Cooldowns</button>
</div>
<div class="log-controls">
  <input id="log-filter" type="text" placeholder="Filter logs (e.g. 429, 503, GRANT, proxy IP, error)..." oninput="renderActiveTab()">
  <button class="tab-btn" onclick="fetchLogs()">Refresh Now</button>
  <label class="muted"><input type="checkbox" id="auto-refresh" checked> Auto-refresh (5s)</label>
  <span class="muted" id="log-updated">Connecting to /api/logs...</span>
</div>
<div class="log" id="live-log-box">{faucet_fallback_html}</div>
</div>

<div class="card"><h2>Last session — where the FLOP went</h2>
{session_html}</div>

<div class="grid">
<div class="card"><h2>Faucet</h2>
<p><span class="pill {'ok' if faucet_ok else 'warn'}">{'GRANT' if faucet_ok else 'TRYING'}</span></p>
<p>Last attempt: <b id="live-faucet">{esc(faucet)}</b></p>
<p>Next faucet shot: <b>{esc(st.get('next_faucet_window_utc', 'unknown'))}</b></p>
<p class="muted">Dedicated shooter honours faucet retry_after_seconds (~25–35s) to avoid per-address 429 throttles, and rotates healthy proxies automatically whenever the direct IP is 429-locked.</p></div>

<div class="card"><h2>Spend / vouchers</h2>
<p>Last spend decision: <b id="live-spend">{esc(spend)}</b></p>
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
<p>Public dashboard: <a href="https://flop.go.altare.global/">https://flop.go.altare.global/</a> (password protected)</p></div>

<div class="card"><h2>X posts shared — all {len(xposts)} with learnings</h2>
<p class="muted">Every FLOP post shared (25 Nov – 9 Dec 2026), with the trick or learning taken from each. Full notes live in the repo: docs/FLOP-latest-tricks-2026-12-08.md and docs/MISTAKES.md.</p>
<table><tr><th>Date</th><th>Author</th><th>Post + learning</th></tr>{xpost_rows}</table></div>

<div class="card"><h2>Static loop log fallback (last 40 lines)</h2>
<div class="log">{log_html}</div></div>

<script>
let LOG_DATA = null;
let ACTIVE_TAB = 'faucet_loop';

function escHtml(s) {{
  return String(s).replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;');
}}

function fmtSecs(s) {{
  s = Number(s) || 0;
  if (s <= 0) return 'UNLOCKED';
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const sec = s % 60;
  return h > 0 ? `${{h}}h ${{m}}m` : `${{m}}m ${{sec}}s`;
}}

function classifyLine(line) {{
  const l = line.toLowerCase();
  if (l.includes('grant landed') || l.includes('ok=true') || l.includes('ok= true') || l.includes('status=200')) return 'c-ok';
  if (l.includes('403') || l.includes('error') || l.includes('timeout') || l.includes('failed')) return 'c-err';
  if (l.includes('429') || l.includes('ip_cooldown') || l.includes('rate-limit')) return 'c-429';
  if (l.includes('503') || l.includes('faucet_busy')) return 'c-503';
  return 'c-info';
}}

function formatLine(raw) {{
  try {{
    const obj = JSON.parse(raw);
    if (obj && obj.ts && obj.msg) {{
      return `<span class="ts">[${{escHtml(obj.ts)}}]</span>${{escHtml(obj.msg)}}`;
    }}
  }} catch (e) {{}}
  return escHtml(raw);
}}

function selectTab(tab) {{
  ACTIVE_TAB = tab;
  document.querySelectorAll('.tabs .tab-btn').forEach(b => {{
    b.classList.toggle('active', b.dataset.tab === tab);
  }});
  renderActiveTab();
}}

function renderActiveTab() {{
  const box = document.getElementById('live-log-box');
  if (!LOG_DATA) return;
  const q = (document.getElementById('log-filter').value || '').toLowerCase().trim();
  if (ACTIVE_TAB === 'proxies') {{
    const list = (LOG_DATA.proxies && LOG_DATA.proxies.cooled_list) || [];
    const filtered = q ? list.filter(x => JSON.stringify(x).toLowerCase().includes(q)) : list;
    if (!filtered.length) {{
      box.innerHTML = '<div class="log-row c-ok">All proxies are currently healthy (0 in cooldown).</div>';
      return;
    }}
    box.innerHTML = filtered.map(x =>
      `<div class="log-row c-429"><b>${{escHtml(x.host)}}</b> · reason: ${{escHtml(x.reason)}} · unlocks in ${{fmtSecs(x.remaining_secs)}}</div>`
    ).join('');
    return;
  }}
  const arr = (LOG_DATA.logs && LOG_DATA.logs[ACTIVE_TAB]) || [];
  const rev = [...arr].reverse();
  const filtered = q ? rev.filter(l => l.toLowerCase().includes(q)) : rev;
  if (!filtered.length) {{
    box.innerHTML = '<div class="log-row c-info">(No matching log lines yet)</div>';
    return;
  }}
  box.innerHTML = filtered.map(l =>
    `<div class="log-row ${{classifyLine(l)}}">${{formatLine(l)}}</div>`
  ).join('');
}}

async function fetchLogs() {{
  try {{
    const r = await fetch('/api/logs?lines=150', {{cache: 'no-store'}});
    if (!r.ok) throw new Error('HTTP ' + r.status);
    LOG_DATA = await r.json();
    const s = LOG_DATA.stats || {{}};
    document.getElementById('st-total').textContent = s.total_shots ?? 0;
    document.getElementById('st-200').textContent = s.grants_200 ?? 0;
    document.getElementById('st-503').textContent = s.busy_503 ?? 0;
    document.getElementById('st-429ip').textContent = s.ip_lock_429 ?? 0;
    document.getElementById('st-429ad').textContent = s.addr_rate_429 ?? 0;
    document.getElementById('st-to').textContent = s.timeouts ?? 0;
    const p = LOG_DATA.proxies || {{}};
    document.getElementById('st-prox').textContent = `${{p.healthy ?? '?'}} / ${{p.total ?? '?'}}`;
    const st = LOG_DATA.state || {{}};
    document.getElementById('st-dir').textContent = fmtSecs(st.direct_lock_remaining_secs);
    if (st.balance) document.getElementById('live-bal').textContent = st.balance + ' FLOP';
    if (st.last_faucet_result) document.getElementById('live-faucet').textContent = st.last_faucet_result;
    if (st.last_spend_decision) document.getElementById('live-spend').textContent = st.last_spend_decision;
    document.getElementById('log-updated').textContent = 'Updated ' + new Date().toLocaleTimeString();
    renderActiveTab();
  }} catch (e) {{
    document.getElementById('log-updated').textContent = 'Live API error: ' + e.message;
  }}
}}

fetchLogs();
setInterval(() => {{
  if (document.getElementById('auto-refresh').checked) fetchLogs();
}}, 5000);
</script>
</body></html>
"""
open(out_path, "w").write(doc)
print(f"dashboard written to {out_path}")
