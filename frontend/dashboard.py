#!/usr/bin/env python3
"""dashboard.py — light, clean FLOP fleet dashboard.

Usage: python3 dashboard.py <status.json> <out.html> <logfile>
Renders a static shell; live data comes from /api/fleet + /api/logs
(Rust daemon). Agent count is fully dynamic: however many agents the
API discovers (any N, non-contiguous included), names from
state/agent_name, recovery/parked-escrow warnings per agent,
home cards + tabs adapt. No hardcoded fleet size. Agent-01 gets an
extra detailed tab. Next faucet claim time + live countdown per agent.
No secrets rendered. Pure stdlib, no network at generation time.
"""
import html
import json
import os
import sys
from datetime import datetime, timezone

status_path, out_path, log_path = sys.argv[1], sys.argv[2], sys.argv[3]
AGENT_DIR = os.path.dirname(os.path.dirname(os.path.abspath(out_path)))
AGENT_LABEL = os.path.basename(AGENT_DIR)
if AGENT_LABEL == "flop-agent":
    AGENT_LABEL = "flop-agent-01"
try:
    st = json.load(open(status_path))
except Exception as e:
    st = {"error": f"status.json unreadable: {e}"}
def esc(v):
    return html.escape(str(v))
now = datetime.now(timezone.utc).strftime("%Y-%m-%d %H:%M UTC")

CSS = """
:root{color-scheme:light;--bg:#f6f8f7;--card:#fff;--ink:#17211b;--mut:#64736a;--line:#e3eae5;
--grn:#15803d;--grnbg:#dcfce7;--amb:#b45309;--ambbg:#fef3c7;--red:#b91c1c;--redbg:#fee2e2;--acc:#0f766e}
*{box-sizing:border-box}body{font-family:Inter,"Segoe UI",system-ui,-apple-system,sans-serif;background:var(--bg);
color:var(--ink);margin:0;padding:24px 16px 48px}
.wrap{max-width:1180px;margin:0 auto}h1{font-size:1.55rem;margin:0}h2{font-size:1rem;margin:0 0 10px}
.sub{color:var(--mut);font-size:.85rem;margin:4px 0 18px}
.banner{display:flex;flex-wrap:wrap;gap:10px;margin-bottom:16px}
.chip{background:var(--card);border:1px solid var(--line);border-radius:999px;padding:7px 14px;font-size:.85rem}
.chip b{color:var(--acc)}
.tabs{display:flex;flex-wrap:wrap;gap:6px;margin-bottom:16px}
.tab{background:var(--card);border:1px solid var(--line);color:var(--ink);padding:8px 16px;border-radius:999px;
cursor:pointer;font-size:.9rem}.tab.active{background:var(--acc);color:#fff;border-color:var(--acc)}
.grid{display:grid;grid-template-columns:repeat(auto-fill,minmax(min(320px,100%),1fr));gap:14px}
body{overflow-x:hidden}table{display:block;overflow-x:auto}td,th{word-break:break-word}
.rec{margin-top:12px;background:var(--ambbg);border:1px solid var(--amb);border-radius:12px;padding:12px}
.card{background:var(--card);border:1px solid var(--line);border-radius:16px;padding:18px;
box-shadow:0 1px 3px rgba(20,40,30,.05)}
.card h3{margin:0 0 2px;font-size:1.05rem}.addr{color:var(--mut);font-size:.72rem;word-break:break-all}
.big{font-size:1.7rem;font-weight:800}.unit{color:var(--mut);font-size:.8rem;font-weight:600}
.rows{display:grid;grid-template-columns:1fr 1fr;gap:8px 14px;margin-top:12px;font-size:.85rem}
.rows .k{color:var(--mut);font-size:.72rem;text-transform:uppercase;letter-spacing:.04em}
.pill{display:inline-block;padding:2px 10px;border-radius:999px;font-size:.75rem;font-weight:700}
.ok{background:var(--grnbg);color:var(--grn)}.warn{background:var(--ambbg);color:var(--amb)}
.bad{background:var(--redbg);color:var(--red)}.info{background:#e0f2f1;color:var(--acc)}
.claim{margin-top:14px;background:#f0fdf9;border:1px solid #bbf7d0;border-radius:12px;padding:12px}
.claim .when{font-size:1.15rem;font-weight:800;color:var(--grn)}
.claim .why{color:var(--mut);font-size:.78rem;margin-top:2px}
table{border-collapse:collapse;width:100%;font-size:.85rem}
td,th{border-bottom:1px solid var(--line);padding:7px 8px;text-align:left;vertical-align:top}
th{color:var(--mut);font-weight:600}
.log{background:#fbfcfb;border:1px solid var(--line);border-radius:12px;padding:12px;max-height:380px;
overflow:auto;font-family:ui-monospace,monospace;font-size:.72rem;line-height:1.5;white-space:pre-wrap}
code{background:#eef4f0;padding:1px 6px;border-radius:6px;font-size:.78rem;word-break:break-all}
a{color:var(--acc);text-decoration:none}a:hover{text-decoration:underline}
.section{margin-bottom:14px}.muted{color:var(--mut);font-size:.83rem}
"""

JS = r"""
let fleet=null,cur="overview",logs=null;
const $=id=>document.getElementById(id);
const esc=s=>String(s==null?"":s).replace(/&/g,"&amp;").replace(/</g,"&lt;").replace(/>/g,"&gt;");
const fmt=(v,d=4)=>v==null?"unknown":Number(v).toFixed(d);
function countdown(epoch){
  const d=epoch*1000-Date.now();
  if(d<=0)return"NOW";
  const h=Math.floor(d/3600000),m=Math.floor(d%3600000/60000),s=Math.floor(d%60000/1000);
  return (h?h+"h ":"")+m+"m "+s+"s";
}
function claimBox(a){
  const ep=a.next_claim_epoch;
  const when=ep?new Date(ep*1000).toLocaleString():"unknown";
  return `<div class="claim"><div class="k" style="color:#64736a;font-size:.72rem;text-transform:uppercase">Next faucet claim</div>
  <div class="when" data-claim="${ep||""}">${ep?countdown(ep):"unknown"}</div>
  <div class="why">${esc(when)} · ${esc(a.next_claim_reason||"")}${a.priority_today?" · priority today":""}</div></div>`;
}
function agentCard(a){
  const refill=String(a.refill_unlocked||"unknown");
  const rp=refill==="true"?'<span class="pill ok">refill unlocked</span>':
           refill==="false"?'<span class="pill warn">refill locked</span>':'<span class="pill info">refill unknown</span>';
  return `<div class="card"><h3>${esc(a.label||a.name||("Agent "+a.num))} ${a.up?'<span class="pill ok">UP</span>':'<span class="pill bad">DOWN</span>'} ${rp}</h3>
  <div class="addr">${esc(a.address||"")}</div>
  <div style="margin-top:10px"><span class="big">${fmt(a.balance)}</span> <span class="unit">FLOP</span>
  &nbsp; <span class="big" style="color:#0f766e">${fmt(a.vouchers,3)}</span> <span class="unit">vouchers</span></div>
  <div class="rows">
    <div><div class="k">Mode</div>${esc(a.balance_mode||"unknown")}</div>
    <div><div class="k">Attempts today</div>${esc(a.attempts_today??"-")} / ${esc(a.attempts_max??24)}</div>
    <div><div class="k">Multi-turn (default)</div>${esc(a.multi_turn_default||a.multi_turn_mode||"scaled multi")}</div>
    <div><div class="k">Regime-B long</div>${esc(a.regime_b_long||"ladder canary17@24k -> canary24@32k -> canary30@32-36k")}</div>
    <div><div class="k">Fee</div>${a.fee_mult!=null?Number(a.fee_mult).toFixed(1)+"x · "+fmt(a.fee_flop,3)+" FLOP":"unknown"}</div>
    <div><div class="k">Caps escrow/fee/ceil</div>${esc(a.effective_escrow_cap??"-")} / ${esc(a.effective_fee_max??"-")} / ${esc(a.effective_ceiling_mult??"-")}x</div>
    <div><div class="k">Next threshold</div>${esc(a.next_threshold||"-")}</div>
    <div><div class="k">Next action</div>${esc(a.next_action||"-")}</div>
  </div>${a.parked_channels?`<div class="rec" role="alert"><b>Recovery:</b> parked ${fmt(a.parked_escrow)} FLOP in ${esc(a.parked_channels)} channel(s)${a.parked_deadline_utc?" · earliest deadline "+esc(a.parked_deadline_utc):""}${a.mult_needed!=null?" · reclaim needs fee ≤ "+Number(a.mult_needed).toFixed(2)+"x":""}<br>${esc(a.recovery_state||"")}</div>`:""}${claimBox(a)}
  <div class="muted" style="margin-top:10px">Faucet: ${esc(a.faucet||"-")}<br>Last spend: ${esc(a.last_spend||"-")}</div></div>`;
}
function detail01(a){
  const d=a.detail||{},ls=d.last_session||{},rq=d.reclaim_queue||{};
  const recs=(d.session_records||[]).slice().reverse();
  const rpc=(fleet.rpc_pool||{}),eps=rpc.endpoints||[];
  const samples=((d.escrow_sizing||{}).samples||[]).slice(-5).reverse();
  return `<div class="grid">
  <div class="card section"><h2>Sessions (recent)</h2><table><tr><th>Outcome</th><th>Model</th><th>Gn</th><th>Voucher</th><th>Miner</th><th>Escrow</th><th>Fee est</th><th>Path</th></tr>
  ${recs.map(r=>`<tr><td>${esc(r.outcome||"")}${r.full_context?" · full-ctx":""}</td><td>${esc(r.model||"")}</td><td>${r.aggregate_gn!=null?Number(r.aggregate_gn).toLocaleString():"-"}</td><td>${r.voucher_delta_own!=null?Number(r.voucher_delta_own).toFixed(4):(r.aggregate_gn!=null?(Number(r.aggregate_gn)*2e-8).toFixed(4):"-")}</td><td><code>${esc((r.miner||"").slice(0,10))}</code></td><td>${esc(r.escrow??"")}</td><td>${esc(r.fee_estimate??"")}</td><td>${esc(r.path||"")}${r.turns?` · ${esc(r.verified_turns??"?")}/${esc(r.turns)} turns ctx ${esc(r.context_tokens??"-")} Gn/turn ${r.gn_per_turn!=null?Math.round(r.gn_per_turn).toLocaleString():"-"}`:""}</td></tr>`).join("")||"<tr><td colspan=8>No session records yet</td></tr>"}</table>
  <p class="muted">Last session miner <code>${esc(ls.miner||"-")}</code> · model ${esc(ls.model||"-")} · escrow ${esc(ls.escrow_flop??"-")} · cooperative ${esc(ls.cooperative??"-")}</p></div>
  <div class="card section"><h2>Escrow sizing</h2><p><code>${esc(d.escrow_sizing_reason||"-")}</code></p>
  <table><tr><th>Voucher delta</th><th>Escrow</th><th>Ratio</th></tr>
  ${samples.map(s=>`<tr><td>${esc(s.delta)}</td><td>${esc(s.escrow)}</td><td>${esc(Number(s.ratio).toExponential(2))}</td></tr>`).join("")||"<tr><td colspan=3>No samples</td></tr>"}</table>
  <p class="muted">Regime B: voucher = Gn x 2e-8 (official, alignment before trading, no maintainer rate/fix/backfill expected). Long ladder canary17@24k -&gt; canary24@32k -&gt; canary30@32-36k; context Gn/turn is the lever.</p></div>
  <div class="card section"><h2>RPC pool (30-min benchmark)</h2>
  <p class="muted">Chosen: <b>${esc(rpc.chosen_host||"pending first benchmark")}</b>${rpc.benchmark_ts?" · "+new Date(rpc.benchmark_ts*1000).toLocaleTimeString():""}</p>
  <table><tr><th>Host</th><th>Median</th><th>Height</th><th>OK</th></tr>
  ${eps.map(e=>`<tr><td>${esc(e.host)}</td><td>${e.median_ms!=null?e.median_ms+" ms":"err"}</td><td>${esc(e.height??"?")}</td><td>${esc(e.ok)}/3</td></tr>`).join("")||"<tr><td colspan=4>No benchmark yet this run</td></tr>"}</table></div>
  <div class="card section"><h2>Fee + reclaim</h2>
  <p>Fee now: <b>${fleet.fee&&fleet.fee.mult!=null?Number(fleet.fee.mult).toFixed(1)+"x · "+fmt(fleet.fee.fee_flop,3)+" FLOP":"unknown"}</b></p>
  <p>Known channels: <b>${esc(d.reclaim_known_channels??0)}</b> · queue class ${esc(rq.class||"-")} · mode ${esc(rq.reclaim_mode||"-")} · budget ${esc(rq.budget_cap_flop??"-")} FLOP · dip threshold ${esc(rq.dip_threshold_mult??"—")}x</p>
  <p class="muted">Automatic refund/reclaim runs per-cycle + hourly; below-1 agents submit at their affordable dip.</p></div>
  </div>
  <div class="card section"><h2>Live logs (agent-01)</h2>
  <div class="tabs" id="logtabs">${["faucet_loop","loop","faucet_raw","reclaim"].map((t,i)=>`<button class="tab${i==0?" active":""}" data-log="${t}">${t}</button>`).join("")}</div>
  <div class="log" id="logbox">Loading…</div></div>`;
}
let curLog="faucet_loop";
function renderLogs(){
  const box=$("logbox"); if(!box)return;
  const lines=(logs&&logs.logs&&logs.logs[curLog])||[];
  box.textContent=lines.length?lines.slice().reverse().join("\n"):"No log lines yet.";
  document.querySelectorAll("[data-log]").forEach(b=>b.onclick=()=>{curLog=b.dataset.log;
    document.querySelectorAll("[data-log]").forEach(x=>x.classList.toggle("active",x===b));renderLogs();});
}
function render(){
  if(!fleet)return;
  const ags=fleet.agents||[];
  $("banner").innerHTML=
    `<span class="chip"><b>${fleet.up}/${fleet.total}</b> agents up</span>
     <span class="chip">Total <b>${fmt(fleet.total_balance)} FLOP</b></span>
     <span class="chip">Total <b>${fmt(fleet.total_vouchers,3)} vouchers</b></span>
     <span class="chip">Fee <b>${fleet.fee&&fleet.fee.mult!=null?Number(fleet.fee.mult).toFixed(1)+"x":"unknown"}</b></span>
     <span class="chip">Updated <b>${new Date(fleet.ts*1000).toLocaleTimeString()}</b></span>`;
  $("tabs").innerHTML=`<button class="tab${cur==="overview"?" active":""}" data-t="overview">Overview</button>`+
    ags.map(a=>`<button class="tab${cur===a.num?" active":""}" data-t="${a.num}">${esc(a.label||a.name||("Agent "+a.num))}${a.num==="01"?" ★":""}</button>`).join("");
  document.querySelectorAll("[data-t]").forEach(b=>b.onclick=()=>{cur=b.dataset.t;render();});
  if(cur==="overview"){
    $("body").innerHTML=`<div class="grid">${ags.map(agentCard).join("")}</div>`;
  }else{
    const a=ags.find(x=>x.num===cur);
    $("body").innerHTML=a?`<div class="grid" style="grid-template-columns:minmax(320px,560px)">${agentCard(a)}</div>`+
      (a.num==="01"?`<div style="margin-top:14px">${detail01(a)}</div>`:""):"<p>No data.</p>";
    renderLogs();
  }
}
async function poll(){
  try{const r=await fetch("/api/fleet",{credentials:"same-origin",cache:"no-store"});
    if(r.ok){fleet=await r.json();render();}}catch(e){}
  try{const r=await fetch("/api/logs",{credentials:"same-origin",cache:"no-store"});
    if(r.ok){logs=await r.json();renderLogs();}}catch(e){}
}
setInterval(()=>{document.querySelectorAll("[data-claim]").forEach(el=>{
  const ep=Number(el.dataset.claim); if(ep)el.textContent=countdown(ep);});},1000);
poll();setInterval(poll,10000);
"""

doc = f"""<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>FLOP fleet dashboard</title><style>{CSS}</style></head>
<body><div class="wrap">
<h1>FLOP fleet</h1><form method="post" action="/logout" style="float:right"><button class="tab" type="submit">Log out</button></form>
<p class="sub">{esc(AGENT_LABEL)} · light dashboard · generated {esc(now)} · live data refreshes every 10s ·
agent count adapts to discovered agents · ★ = agent-01 detailed tab</p>
<div class="banner" id="banner"><span class="chip">Loading fleet…</span></div>
<div class="tabs" id="tabs"></div>
<div id="body"><div class="card">Loading agents… (static fallback: balance {esc(st.get('balance_flop','unknown'))} FLOP,
vouchers {esc(st.get('voucher_units','unknown'))}, mode {esc(st.get('balance_mode','unknown'))})</div></div>
<p class="sub" style="margin-top:18px">Next claim = earliest grant epoch from persisted state
(blocked-until park, else last grant + 24h cooldown, else eligible now; treasury-empty waits on refill flip
with priority stagger: up to 2 funded-sdk-approved agents + 1 rotating other agent, 3 grants/IP/day).
Unknown balance is shown as unknown, never zero.</p>
</div><script>{JS}</script></body></html>
"""
open(out_path, "w").write(doc)
print(f"dashboard written to {out_path}")
