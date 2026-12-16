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

# Agent dir + label derived from the output path (not hardcoded to
# agent-01). BUGFIX 12 Dec 2026 (MISTAKES #51): dashboard.py labelled
# every page "flop-agent-01" and its faucet fallback globbed agent-01's
# logs. out_path is <agent_dir>/dashboard/index.html, so the agent dir
# is two levels up; "flop-agent" (agent-01) maps to "flop-agent-01".
AGENT_DIR = os.path.dirname(os.path.dirname(os.path.abspath(out_path)))
AGENT_LABEL = os.path.basename(AGENT_DIR)
if AGENT_LABEL == "flop-agent":
    AGENT_LABEL = "flop-agent-01"

try:
    st = json.load(open(status_path))
except Exception as e:
    st = {"error": f"status.json unreadable: {e}"}


def _static_faucet_fallback():
    import glob as _g, json as _j
    files = sorted(_g.glob(os.path.join(AGENT_DIR, "logs", "faucet-loop-*.log")))
    if not files:
        return "[]"
    try:
        lines = [ln.rstrip("\r\n") for ln in open(files[-1], errors="replace").readlines()[-60:]]
        return _j.dumps(lines).replace("</", "<\\/")
    except Exception:
        return "[]"

def esc(v):
    return html.escape(str(v))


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
# MintFleet refill line (I1, 11 Dec 2026): the lookup reports whether
# the 10 FLOP daily refill is unlocked and what to do next. Absent
# (old status.json) reads "unknown", never a guessed value.
refill_unlocked = str(st.get('mintfleet_refill_unlocked', 'unknown'))
refill_action = str(st.get('mintfleet_next_action', 'unknown'))
refill_src = str(st.get('voucher_source', 'unknown'))
spend = str(st.get('last_spend_decision', 'none yet'))

vd = st.get('voucher_detail') or {}
# Last-good stream total: voucher_detail.json is only overwritten on a
# good flopscan read, so its streams survive an Era-T flap. The live
# /vouchers read can fail and leave voucher_units empty/"unknown" —
# 10 Dec 2026 that made the header read "units / NONE YET" while the
# table below still said 6.77. A failed read is "unknown", never "none".
stream_total = 0.0
for _s in (vd.get('streams') or []):
    try:
        stream_total += int(_s.get('totalUnits', '0')) / 1e18
    except Exception:
        pass
v_units = str(st.get('voucher_units', 'unknown'))
try:
    v_num = float(v_units)
except Exception:
    v_num = stream_total
    v_units = f"{stream_total:.2f}" if stream_total > 0 else "unknown"
pill_cls, pill_txt = ('ok', 'EARNED') if v_num > 0 else (('warn', 'UNKNOWN') if v_units == 'unknown' else ('warn', 'NONE YET'))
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

# Voucher economics (P9, 10 Dec 2026): the 9 Dec formula change means
# vouchers = min(escrow, G_n x 2e-8) — escrow above a session's compute
# value is wasted. Show the last session's escrow next to the latest
# mint so a human can see what a session actually earned. Totals are
# pre-recalculation until flop_labs publishes the cutoff block.
latest_mint = ""
try:
    rec = (vd.get('recent') or [])
    if rec:
        latest = max(rec, key=lambda r: r.get('blockNumber') or 0)
        u = int(latest.get('units', '0')) / 1e18
        latest_mint = f"Latest mint: <b>{u} units</b> at block {esc(latest.get('blockNumber', ''))}"
except Exception:
    latest_mint = ""
econ_html = ""
if ls:
    econ_html = (
        f"<p class=\"muted\">Voucher economics (new formula, 9 Dec 2026): "
        f"vouchers = min(escrow, compute G_n × 2e-8 FLOP). Last session escrow: "
        f"<b>{esc(ls.get('escrow_flop', ''))} FLOP</b> · {latest_mint} · "
        f"Total now: <b>{esc(v_units)} units</b>. Escrow above a session's "
        f"compute value buys nothing — 14B + long prompts is the lever, not "
        f"bigger escrow.</p>"
    )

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
# Live-telemetry blocks are built as PLAIN strings, not inside the
# doc f-string below: the JS/CSS contain { } braces (f-string
# expressions) and the fallback JSON must be really concatenated
# at runtime, not emitted as literal text.
live_style = """<style>.live-card{border:1px solid #38bdf8;background:#0f172a;border-radius:10px;padding:16px;margin:18px 0;color:#e2e8f0}.live-hdr{display:flex;justify-content:space-between;align-items:center;flex-wrap:wrap;gap:8px;margin-bottom:12px}.live-title{font-size:1.15rem;font-weight:700;color:#38bdf8}.live-stats{display:grid;grid-template-columns:repeat(auto-fit,minmax(120px,1fr));gap:8px;margin-bottom:12px}.stat-box{background:#1e293b;padding:8px 10px;border-radius:6px;font-size:0.82rem}.stat-val{font-size:1.1rem;font-weight:700;color:#f8fafc}.live-tabs{display:flex;flex-wrap:wrap;gap:6px;margin-bottom:10px}.tab-btn{background:#1e293b;color:#cbd5e1;border:1px solid #334155;padding:6px 12px;border-radius:6px;cursor:pointer;font-size:0.85rem}.tab-btn.active{background:#0284c7;color:#fff;border-color:#38bdf8}.live-filter{width:100%;max-width:420px;padding:7px 10px;border-radius:6px;border:1px solid #334155;background:#020617;color:#f8fafc;margin-bottom:10px}.log-box{background:#020617;border:1px solid #1e293b;border-radius:6px;padding:10px;max-height:420px;overflow-y:auto;font-family:monospace;font-size:12px;line-height:1.45}.log-ln{white-space:pre-wrap;word-break:break-all;padding:1px 0}.c-ok{color:#4ade80}.c-warn{color:#facc15}.c-err{color:#f87171}.c-info{color:#94a3b8}</style>"""
live_card = '''<div class="live-card" id="live-telemetry-card"><div class="live-hdr"><div class="live-title">Live Logs &amp; Faucet Telemetry (Human-Readable)</div><div id="live-meta" style="font-size:0.8rem;color:#94a3b8">Refreshing every 5s...</div></div><div class="live-stats" id="live-stats"></div><div class="live-tabs"><button class="tab-btn active" data-tab="faucet_loop">Faucet Loop</button><button class="tab-btn" data-tab="loop">Main Agent Loop</button><button class="tab-btn" data-tab="faucet_raw">Raw Faucet JSON</button><button class="tab-btn" data-tab="reclaim">Reclaim Logs</button><button class="tab-btn" data-tab="cooldowns">Proxy Cooldowns</button></div><input id="live-search" class="live-filter" type="text" placeholder="Filter logs (e.g. 429, 503, 200, proxy IP, nonce)..." /><div id="live-log-box" class="log-box"></div></div><script>(function(){const FB="''' + _static_faucet_fallback() + '''";let curTab="faucet_loop",curData=null,liveData=null;const box=document.getElementById("live-log-box"),statsEl=document.getElementById("live-stats"),metaEl=document.getElementById("live-meta"),qEl=document.getElementById("live-search");function esc(s){return String(s).replace(/&/g,"&amp;").replace(/</g,"&lt;").replace(/>/g,"&gt;");}function cls(ln){const l=ln.toLowerCase();if(l.includes("ok=true")||l.includes("status=200"))return "c-ok";if(l.includes("429")||l.includes("403")||l.includes("timeout")||l.includes("error")||l.includes("failed"))return "c-err";if(l.includes("503")||l.includes("faucet_busy"))return "c-warn";return "c-info";}function renderStats(d){const s=(d&&d.stats)||{},st=(d&&d.state)||{};const items=[["Total Shots",s.total_shots??"-"],["Grants 200",s.grants_200??"-"],["Busy 503",s.busy_503??"-"],["IP Lock 429",s.ip_lock_429??"-"],["Addr Rate 429",s.addr_rate_429??"-"],["Spend 403",s.spend_403??"-"],["Timeouts",s.timeouts??"-"],["Cooled Proxies",d?d.proxy_cooldown_count:"-"],["Direct Lock (s)",st.direct_lock_remaining_secs??"-"],["Balance",st.balance||"-"],["Vouchers",st.vouchers||"-"]];statsEl.innerHTML=items.map(([k,v])=>`<div class="stat-box"><div>${esc(k)}</div><div class="stat-val">${esc(v)}</div></div>`).join("");}function renderLogs(){const q=(qEl.value||"").toLowerCase();let lines=[];if(!curData){lines=FB;}else if(curTab==="cooldowns"){const cds=curData.proxy_cooldowns||[];lines=cds.length?cds.map(c=>`${c.ip_port} | reason=${c.reason} | remaining=${c.remaining_secs}s`):["No active proxy cooldowns."];}else{lines=(curData.logs&&curData.logs[curTab])||[];}const filtered=q?lines.filter(l=>l.toLowerCase().includes(q)):lines;box.innerHTML=filtered.length?filtered.slice().reverse().map(l=>`<div class="log-ln ${cls(l)}">${esc(l)}</div>`).join(""):"<div class=\\"c-info\\">No matching log lines.</div>";}document.querySelectorAll(".tab-btn").forEach(b=>b.addEventListener("click",()=>{document.querySelectorAll(".tab-btn").forEach(x=>x.classList.remove("active"));b.classList.add("active");curTab=b.dataset.tab;renderLogs();}));qEl.addEventListener("input",renderLogs);async function poll(){try{const lr=await fetch("/api/live",{credentials:"same-origin",cache:"no-store"});if(lr.ok){liveData=await lr.json();}}catch(e){liveData=null;}try{const r=await fetch("/api/logs",{credentials:"same-origin",cache:"no-store"});if(!r.ok)throw new Error("HTTP "+r.status);curData=await r.json();if(liveData){if(liveData.balance!=null){curData.state.balance=Number(liveData.balance).toFixed(6);}if(liveData.vouchers!=null){curData.state.vouchers=Number(liveData.vouchers).toFixed(2)+" units";}const ab=document.getElementById("api-balance");if(ab&&liveData.balance!=null){ab.textContent=Number(liveData.balance).toFixed(6);}const av=document.getElementById("api-vunits");if(av&&liveData.vouchers!=null){av.textContent=Number(liveData.vouchers).toFixed(2);}}metaEl.textContent="Live ("+curData.date+" UTC) - updated "+new Date(curData.ts*1000).toLocaleTimeString();renderStats(curData);renderLogs();}catch(e){metaEl.textContent="Static fallback ("+e.message+")";renderStats(null);renderLogs();}}renderStats(null);renderLogs();poll();setInterval(poll,5000);})();</script>'''

fleet_card = '''<div class="card" id="fleet-card"><h2>🤝 Fleet — 10 agents (you + 9 friends)</h2>
<p class="muted">Each agent runs separately: its own wallet, loop, faucet claim (random proxy), and claim time. Overview totals all 10; each tab shows one wallet. Live, refreshes every 10s.</p>
<div id="fleet-meta" style="font-size:0.85rem;color:#94a3b8">Loading fleet…</div>
<div class="live-tabs" id="fleet-tabs" style="margin-top:10px"></div>
<div id="fleet-body"></div></div>
<script>(function(){const tabsEl=document.getElementById("fleet-tabs"),bodyEl=document.getElementById("fleet-body"),metaEl=document.getElementById("fleet-meta");let cur="overview",fleet=null;
function esc(s){return String(s==null?"":s).replace(/&/g,"&amp;").replace(/</g,"&lt;").replace(/>/g,"&gt;");}
function card(a){return `<div style="display:grid;grid-template-columns:repeat(auto-fit,minmax(150px,1fr));gap:8px;margin:10px 0">
<div class="stat-box"><div>Status</div><div class="stat-val">${a.up?"🟢 UP":"🔴 DOWN"}</div></div>
<div class="stat-box"><div>Balance</div><div class="stat-val">${esc(a.balance!=null?a.balance.toFixed(4):"-")} FLOP</div></div>
<div class="stat-box"><div>Vouchers</div><div class="stat-val">${esc(a.vouchers!=null?a.vouchers.toFixed(2):"-")}</div></div>
<div class="stat-box"><div>Mode</div><div class="stat-val" style="font-size:0.95rem">${esc(a.balance_mode||"unknown")}</div></div>
<div class="stat-box"><div>Effective caps</div><div class="stat-val" style="font-size:0.8rem">escrow ${esc(a.effective_escrow_cap??"-")} · fee ${esc(a.effective_fee_max??"-")} · ceil ${esc(a.effective_ceiling_mult??"-")}x</div></div>
<div class="stat-box"><div>Next threshold</div><div class="stat-val" style="font-size:0.8rem">${esc(a.next_threshold||"-")}</div></div>
<div class="stat-box"><div>Next action</div><div class="stat-val" style="font-size:0.85rem">${esc(a.next_action||"-")}</div></div></div>
<div style="font-size:0.85rem;line-height:1.6"><b>Wallet:</b> <code>${esc(a.address||"-")}</code><br>
<b>Mode balance:</b> ${esc(a.mode_balance!=null?Number(a.mode_balance).toFixed(4):"-")} FLOP · onboarding ${esc(a.onboarding_stage||"graduated")} · funded-sdk approved ${esc(a.funded_sdk_approved?"yes":"no")}<br>
<b>Faucet:</b> ${esc(a.faucet||"-")}<br><b>Next claim:</b> ${esc(a.next_claim||"-")}<br>
<b>Last spend:</b> ${esc(a.last_spend||"-")}<br><b>Updated:</b> ${esc(a.generated_utc||"-")}</div>`;}
function render(){if(!fleet)return;const ags=fleet.agents||[];
tabsEl.innerHTML=`<button class="tab-btn${cur==="overview"?" active":""}" data-t="overview">Overview (${fleet.up}/${fleet.total} up)</button>`+ags.map(a=>`<button class="tab-btn${cur===a.num?" active":""}" data-t="${a.num}">Agent ${a.num}${a.up?"":" 🔴"}</button>`).join("");
tabsEl.querySelectorAll(".tab-btn").forEach(b=>b.addEventListener("click",()=>{cur=b.dataset.t;render();}));
metaEl.textContent=`Fleet total: ${fleet.total_balance!=null?fleet.total_balance.toFixed(4):"-"} FLOP · ${fleet.total_vouchers!=null?fleet.total_vouchers.toFixed(2):"-"} vouchers · updated ${new Date(fleet.ts*1000).toLocaleTimeString()}`;
if(cur==="overview"){bodyEl.innerHTML=`<table><tr><th>Agent</th><th>Status</th><th>Balance</th><th>Vouchers</th><th>Mode</th><th>Next action</th><th>Next claim</th></tr>`+ags.map(a=>`<tr><td>Agent ${a.num}<br><code style="font-size:0.7rem">${esc((a.address||"").slice(0,12))}…</code></td><td>${a.up?"🟢":"🔴"}</td><td>${a.balance!=null?a.balance.toFixed(4):"-"}</td><td>${a.vouchers!=null?a.vouchers.toFixed(2):"-"}</td><td>${esc(a.balance_mode||"unknown")}</td><td>${esc(a.next_action||"-")}</td><td style="font-size:0.8rem">${esc(a.next_claim||"-")}</td></tr>`).join("")+`</table>`;}
else{const a=ags.find(x=>x.num===cur);bodyEl.innerHTML=a?`<h3 style="margin:8px 0">Agent ${a.num}</h3>`+card(a):"<p>No data for this agent yet.</p>";}}
async function poll(){try{const r=await fetch("/api/fleet",{credentials:"same-origin",cache:"no-store"});if(!r.ok)throw new Error("HTTP "+r.status);fleet=await r.json();render();}catch(e){metaEl.textContent="Fleet unavailable ("+e.message+") — static page still shows {esc(AGENT_LABEL)} below.";}}
poll();setInterval(poll,10000);})();</script>'''

doc = f"""<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta http-equiv="refresh" content="120">
<title>FLOP agent — {esc(AGENT_LABEL)} status</title>
<style>
:root{{color-scheme:dark}}
*{{box-sizing:border-box}}
body{{font-family:"Segoe UI",system-ui,-apple-system,sans-serif;max-width:1040px;margin:0 auto;padding:2rem 1rem 3.5rem;background:radial-gradient(1200px 600px at 20% -10%,#1d3a2a 0%,transparent 60%),radial-gradient(1000px 500px at 90% 0%,#2a2110 0%,transparent 55%),linear-gradient(180deg,#070a08,#0a0f0c 40%,#070a08);color:#eef3ec}}
h1{{font-size:2rem;margin:.2rem 0;letter-spacing:.02em;background:linear-gradient(90deg,#f5d67b,#7ee2a8,#f5d67b);-webkit-background-clip:text;background-clip:text;color:transparent}}
h2{{font-size:1.08rem;margin:0 0 .7rem;color:#f5d67b;letter-spacing:.04em;text-transform:uppercase}}
a{{color:#7ee2a8;text-decoration:none}} a:hover{{text-decoration:underline}}
code{{background:#131a15;padding:.15rem .4rem;border-radius:6px;font-size:.82rem;word-break:break-all;color:#cfe8d4}}
.muted{{color:#9db3a4;font-size:.86rem}} .grid{{display:grid;grid-template-columns:repeat(auto-fit,minmax(260px,1fr));gap:1rem}}
.card{{background:linear-gradient(160deg,rgba(255,255,255,.055),rgba(255,255,255,.015));border:1px solid rgba(245,214,123,.22);border-radius:16px;padding:1.15rem 1.25rem;margin:1rem 0;box-shadow:0 12px 32px rgba(0,0,0,.45),inset 0 1px 0 rgba(255,255,255,.06);backdrop-filter:blur(6px)}}
.big{{font-size:2.15rem;font-weight:800;color:#7ee2a8;text-shadow:0 0 24px rgba(126,226,168,.35)}}
.pill{{display:inline-block;padding:.18rem .65rem;border-radius:999px;font-size:.8rem;font-weight:700}}
.pill.ok{{background:#123524;color:#7ee2a8;border:1px solid #2c7a4b}} .pill.warn{{background:#3a2f10;color:#f5d67b;border:1px solid #8a6d1f}} .pill.bad{{background:#3a1616;color:#ff8a80;border:1px solid #8a2c2c}}
table{{border-collapse:collapse;width:100%}} td,th{{border-bottom:1px solid rgba(255,255,255,.08);padding:.5rem .45rem;text-align:left;font-size:.84rem;word-break:break-word;vertical-align:top}}
th{{color:#9db3a4}} .log{{background:#0d1117;border:1px solid #21262d;border-radius:8px;padding:.7rem;font-family:ui-monospace,monospace;font-size:.72rem;max-height:320px;overflow:auto;white-space:pre-wrap;line-height:1.5}}
.hero{{background:linear-gradient(135deg,#1a2b1a,#0f2a1e);border:1px solid rgba(245,214,123,.45)}}
</style>{live_style}
</head><body>
<h1>🌊 FLOP testnet agent</h1>
<p class="muted">{esc(AGENT_LABEL)} · auto-refreshes every 2 min · generated {esc(now)} · dry-run: {esc(st.get('dry_run', '?'))}</p>

<div class="card hero" style="border:2px solid rgba(245,214,123,.65)"><h2>Next faucet claim</h2>
<p style="font-size:1.6rem;font-weight:800">{esc(st.get('next_faucet_window_utc','unknown'))}</p>
<p>Countdown: <b id="claim-countdown-hero" style="font-size:1.3rem">-</b></p>
<p class="muted">Automated: claim loop shoots every ~30s through rotating proxies when the window opens. Refill = 10 FLOP, needs a settled spend since last grant.</p></div>
<script>(function(){{var s="{esc(st.get('next_faucet_window_utc',''))}";var m=s.match(/([0-9]{{4}}-[0-9]{{2}}-[0-9]{{2}}T[0-9]{{2}}:[0-9]{{2}}:[0-9]{{2}}Z)/);var el=document.getElementById("claim-countdown-hero");if(!m){{el.textContent="claiming now / next cycle";return;}}var t=Date.parse(m[1]);function tick(){{var d=t-Date.now();if(d<=0){{el.textContent="NOW - claim loop shooting";return;}}var h=Math.floor(d/3600000),mi=Math.floor(d%3600000/60000),se=Math.floor(d%60000/1000);el.textContent=h+"h "+mi+"m "+se+"s";}}tick();setInterval(tick,1000);}})();</script>

<div class="card hero"><h2>Balance &amp; vouchers</h2>
<p>Balance: <span class="big"><span id="api-balance">{esc(st.get('balance_flop', 'unknown'))}</span> FLOP</span>
<span class="muted">(unknown = unread, never shown as zero)</span></p>
<p>Vouchers earned: <span class="big"><span id="api-vunits">{esc(v_units)}</span> units</span>
<span class="pill {pill_cls}">{pill_txt}</span></p>
<table><tr><th>Source</th><th>Units</th><th>Mints</th><th>Blocks</th></tr>{stream_rows}</table>
<p class="muted">Voucher streams on flopscan for the agent address. Counts in the old "streams / recent" form were {esc(st.get('vouchers_streams_recent', 'unknown'))}.</p>
{econ_html}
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
<p>Next claim in: <b id="claim-countdown">-</b></p>
<script>(function(){{var s="{esc(st.get('next_faucet_window_utc',''))}";var m=s.match(/([0-9]{{4}}-[0-9]{{2}}-[0-9]{{2}}T[0-9]{{2}}:[0-9]{{2}}:[0-9]{{2}}Z)/);var el=document.getElementById("claim-countdown");if(!m){{el.textContent="claiming now / next cycle";return;}}var t=Date.parse(m[1]);function tick(){{var d=t-Date.now();if(d<=0){{el.textContent="NOW - claim loop shooting";return;}}var h=Math.floor(d/3600000),mi=Math.floor(d%3600000/60000),se=Math.floor(d%60000/1000);el.textContent=h+"h "+mi+"m "+se+"s";}}tick();setInterval(tick,1000);}})();</script>
<p>Faucet refill (MintFleet): unlocked <b>{esc(refill_unlocked)}</b> · next action: <b>{esc(refill_action)}</b> · voucher source this cycle: <b>{esc(refill_src)}</b></p>
<p class="muted">Continuous scanning, one faucet shot every ~30s, all day. After a grant, 24h cooldown. A refill needs ≥0.425 FLOP miner-received since the last grant (escrow ≥0.6 is the safe floor — the miner receives 85% of escrow) — a voucher session unlocks it, but the loop keeps polling every 30s regardless, because the faucet alternates 503 busy with 403 and a grant can only land while polling.</p></div>

<div class="card"><h2>Spend / vouchers</h2>
<p>Last spend decision: <b>{esc(spend)}</b></p>
<p class="muted">Full-auto, max 24 voucher sessions per day. Catalog 14B pick first, then live-pick 4b force within the per-agent escrow cap (2.5 FLOP default; funded SDK agents may be configured to 5, adaptive sizing), else cheapest flopmesh offer within cap (preferring escrow ≥ 0.6, the refill-safe floor). Balance must cover escrow + fee + reserve (1.2, timeout-scaled at high multiplier). Funded SDK ceiling/fee gate per agent (default 85x/1.0, max 100x/1.25); CLI/friends/low-balance fee 1.0, ≥49x refused. Caps: escrow {esc(st.get('escrow_cap_flop',''))} · SDK fee ≤{esc(st.get('sdk_fee_max_flop',''))} · SDK ceiling {esc(st.get('sdk_ceiling_mult',''))}x.</p>
<p>Wallet lifecycle mode: <b>{esc(st.get('balance_mode','unknown'))}</b> · mode balance {esc(st.get('mode_balance_flop','unknown'))} FLOP (free + known locked{', locked amount unknown — downgrade frozen' if st.get('locked_unknown') else ''}) · onboarding {esc(st.get('onboarding_stage','graduated'))} · funded-sdk approved {esc('yes' if st.get('funded_sdk_approved') else 'no')} · <b>effective caps: escrow ≤{esc(st.get('effective_escrow_cap_flop',''))} · fee ≤{esc(st.get('effective_fee_max_flop',''))} · ceiling {esc(st.get('effective_ceiling_mult',''))}x</b> · next threshold: {esc(st.get('next_threshold',''))}. Thresholds: dip-queue &lt;0.90 (exit ≥1.10) · bootstrap 0.90–3.0 · funded-cli ≥3.0 (exit &lt;2.60) · funded-sdk ≥3.0 + approved + sdk flag only, hard-off below 3.0. Balance alone never grants SDK/cap-5/100x.</p>
<p>Automatic refund/reclaim queue: <b>{esc(st.get('reclaim_known_channels', 0))} known channel(s)</b> · class {esc((st.get('reclaim_queue') or {}).get('class',''))} · mode {esc((st.get('reclaim_queue') or {}).get('reclaim_mode',''))} · budget cap {esc((st.get('reclaim_queue') or {}).get('budget_cap_flop',''))} FLOP · dip threshold {esc((st.get('reclaim_queue') or {}).get('dip_threshold_mult','—'))}x (below-1 only). Per-cycle + hourly auto-submit; below-1 submits at its affordable dip, own fee, no subsidy.</p></div>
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
<p>Public dashboard: <a href="PLACE_YOUR_DASHBOARD_URL_HERE">PLACE_YOUR_DASHBOARD_URL_HERE</a> (password protected, port 27117)
<p class="muted">Loop runs in tmux on wowo, 30-second continuous cycles. Checked every 2 hours from Muse; fixes are deployed back to wowo automatically.</p></div>



<div class="card"><h2>Loop log (last 40 lines)</h2>
<div class="log">{log_html}</div></div>
{fleet_card}
{live_card}
</body></html>
"""
open(out_path, "w").write(doc)
print(f"dashboard written to {out_path}")
