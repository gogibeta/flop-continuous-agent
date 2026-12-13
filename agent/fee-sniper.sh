#!/usr/bin/env bash
# fee-sniper.sh — fleet-wide fee-dip early-wake poller (13 Dec 2026).
#
# WHY: friends 04/07/08/10 hold ~0.85 FLOP, refill-locked. Their first
# settled session needs escrow >=0.5 (miner_paid 85% = 0.425 refill
# gate, 0.6 preferred) + open fee + 0.05 reserve, and the fee <=50%
# escrow ratio gate needs fee <=0.25 at 0.5 escrow. At the evening fee
# spike (~0.43-0.55, mult ~37-47x) they honestly refuse; fee history
# shows dips overnight/morning IST lasting hours (fee 0.05-0.09). The
# normal loop cycle (median ~250s under host overload, detection-to-
# open 5-10min) can waste the front of a dip. This poller watches the
# fee every 30s and EARLY-WAKES exactly one low-balance loop at a time
# by touching state/fee_dip_trigger; the loop's daemon sleep polls for
# that file every 5s and starts its normal cycle immediately.
#
# HARD RULES:
# - Early wake ONLY. This script never spends, never runs
#   flop-loop.sh --once (the daemon flock is the single spender), and
#   never touches attempts/registry/cooldowns of the spend path. All
#   existing guards (escrow cap 2.5, reserve 1.2 / effective 0.05
#   below 3 FLOP, 24 attempts/day, fee cap 1.0, fee <=50% escrow,
#   MAX_TOKENS 1536, wrapper 1800s) still decide inside the loop.
# - Fail-closed trigger: MintFleet lookup every 30s AND live-pick
#   cross-check every 60s must both be fresh (<=90s) and agree within
#   20%; feePaused, mult >45, stale or disagreeing sources => no
#   trigger (normal cycles still run; only the early wake is lost).
# - Trigger: effective fee (max of both sources) <=0.22 sustained 2
#   consecutive polls. Sequential order 04,08,07,10; one outstanding
#   trigger fleet-wide and >=600s between triggers, so the dip never
#   herds all four into candidate selection at once. One trigger per
#   dip episode per agent (episode ends when fee >0.27, hysteresis)
#   plus a persisted 30-min per-agent cooldown. Only agents with
#   state/low_balance_enabled, refill locked, balance >=0.49,
#   attempts <24 today, not already in the fleet registry, and
#   registry count <5 are triggered.
# - Reclaim wake: mult <=5 sustained 2 polls also early-wakes
#   02/03/05/09 (escrow-locked ~0.08 wallets) in order, same
#   one-at-a-time / spacing / episode / cooldown discipline, so their
#   loop reclaim retries promptly while the reclaim fee budget
#   min(1.0, 0.85*free) can fit. Reclaim logic/budget unchanged.
# - Writes /opt/flop-fee-state.json atomically every poll:
#   {fee, mult, ts, ok, reason, sources{...}}. flop-loop.sh reads it
#   for the pre-attempt fresh-fee recheck (<=60s) in run_spend_session.
# - Negligible load: two curl reads, no CLI/node, no chain writes.
# - Agent-01 SS58 is read at runtime from keys/.identity (never
#   hardcoded, so the repo copy carries no identity). Runs as ONE
#   fleet-wide instance in tmux flop-fee-sniper, revived by watchdog.
#
# TEST OVERRIDE (dry wake proof, no spend): if the file
# /opt/flop-fee-sniper-test-threshold exists containing a number above
# the current fee, the dip condition is treated as met in TEST mode:
# exactly one trigger (first eligible low-balance agent) is touched
# once per override-file content, marked test=1, and NO episode or
# cooldown state is recorded. The woken loop still refuses on the real
# fee gates. Remove the file immediately after the test.
set -u
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
export FEE_SNIPER_DIR="${FEE_SNIPER_DIR:-$SCRIPT_DIR}"
exec python3 - "$@" <<'PY'
import fcntl, json, os, subprocess, sys, time

BASE = os.environ.get("FLOP_FLEET_BASE", "/opt")          # agent dirs live here
AGENT01_DIR = os.environ.get("FEE_SNIPER_DIR", "/opt/flop-agent")
FEE_STATE = os.environ.get("FEE_STATE_FILE", "/opt/flop-fee-state.json")
REGISTRY = os.environ.get("FLEET_REGISTRY", "/opt/flop-fleet-miner-inuse.json")
EPISODE_FILE = os.environ.get("FEE_SNIPER_EPISODE_FILE", "/opt/flop-fee-sniper-episode.json")
TEST_FILE = os.environ.get("FEE_SNIPER_TEST_FILE", "/opt/flop-fee-sniper-test-threshold")
LOCK_FILE = os.environ.get("FEE_SNIPER_LOCK", "/opt/flop-fee-sniper.lock")
POLL_SECS = float(os.environ.get("FEE_SNIPER_POLL_SECS", "30"))
LIVE_PICK_EVERY = float(os.environ.get("FEE_SNIPER_LIVE_PICK_SECS", "60"))
DIP_FEE = 0.22            # trigger threshold (ratio gate needs <=0.25)
EPISODE_END_FEE = 0.27    # hysteresis: dip episode ends above this
RECLAIM_MULT = 5.0        # reclaim budget fits only at very low mult
MAX_MULT = 45.0           # fail-closed above this
STALE_SECS = 90
AGREE_TOL = 0.20
TRIGGER_SPACING = 600     # >=10min between any two triggers fleet-wide
COOLDOWN = 1800           # 30min per-agent persisted cooldown
LOW_ORDER = ["04", "08", "07", "10"]
RECLAIM_ORDER = ["02", "03", "05", "09"]
ONCE = "--once" in sys.argv[1:]

def log(msg):
    print(f"{time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime())} fee-sniper: {msg}", flush=True)

def atomic_json(path, obj):
    tmp = f"{path}.tmp.{os.getpid()}"
    with open(tmp, "w") as f:
        json.dump(obj, f)
    os.replace(tmp, path)

def curl_json(url):
    try:
        out = subprocess.run(
            ["curl", "-fsS", "--max-time", "10", "-H", "User-Agent: Mozilla/5.0", url],
            capture_output=True, text=True, timeout=15)
        if out.returncode != 0 or not out.stdout.strip():
            return None
        return json.loads(out.stdout)
    except Exception:
        return None

def agent_dir(n):
    return os.path.join(BASE, "flop-agent" if n == "01" else f"flop-agent-{n}")

def read_state(n, name):
    try:
        return open(os.path.join(agent_dir(n), "state", name)).read().strip()
    except Exception:
        return ""

def registry_agents(now):
    """Distinct agents with unexpired registry claims; None if unreadable."""
    try:
        d = json.load(open(REGISTRY))
        if not isinstance(d, dict):
            return None
        return {e.get("agent") for e in d.values()
                if isinstance(e, dict) and float(e.get("expires") or 0) > now and e.get("agent")}
    except FileNotFoundError:
        return set()
    except Exception:
        return None

def attempts_today(n):
    today = time.strftime("%Y-%m-%d", time.gmtime())
    if read_state(n, "last_spend_date") != today:
        return 0
    try:
        return int(read_state(n, "spend_count_today") or 0)
    except Exception:
        return 99  # unreadable count: fail closed, do not trigger

def low_eligible(n, now, reg):
    if not os.path.exists(os.path.join(agent_dir(n), "state", "low_balance_enabled")):
        return "low_balance not enabled"
    if read_state(n, "mintfleet_refill_unlocked") != "false":
        return "refill not locked"
    try:
        bal = float(read_state(n, "balance"))
    except Exception:
        return "balance unread"
    if bal < 0.49:
        return f"balance {bal} < 0.49"
    if attempts_today(n) >= 24:
        return "attempts >= 24"
    ss58 = ""
    try:
        ss58 = open(os.path.join(agent_dir(n), "keys", ".identity")).readline().strip()
    except Exception:
        pass
    if ss58 and reg is not None and ss58 in reg:
        return "already in fleet registry (session running)"
    return ""

def trigger_path(n):
    return os.path.join(agent_dir(n), "state", "fee_dip_trigger")

def any_trigger_outstanding():
    for n in LOW_ORDER + RECLAIM_ORDER:
        if os.path.exists(trigger_path(n)):
            return n
    return ""

def cooldown_ok(n, kind, now):
    last = read_state(n, f"fee_{kind}_last_trigger")
    try:
        return now - float(last) >= COOLDOWN
    except Exception:
        return True

def touch_trigger(n, kind, fee, mult, test=False):
    path = trigger_path(n)
    tmp = f"{path}.tmp.{os.getpid()}"
    with open(tmp, "w") as f:
        f.write(f"kind={kind} fee={fee:.6f} mult={mult:.4f} "
                f"ts={int(time.time())} test={1 if test else 0}\n")
    os.replace(tmp, path)

def record_cooldown(n, kind, now):
    p = os.path.join(agent_dir(n), "state", f"fee_{kind}_last_trigger")
    tmp = f"{p}.tmp.{os.getpid()}"
    with open(tmp, "w") as f:
        f.write(str(int(now)))
    os.replace(tmp, p)

def load_episode():
    try:
        d = json.load(open(EPISODE_FILE))
        if isinstance(d, dict):
            return d
    except Exception:
        pass
    return {"dip": {"active": False, "triggered": []},
            "reclaim": {"active": False, "triggered": []},
            "last_trigger_ts": 0, "last_test_token": ""}

def main():
    # Single instance: a second sniper exits instead of double-triggering.
    lock_fd = os.open(LOCK_FILE, os.O_CREAT | os.O_RDWR, 0o644)
    try:
        fcntl.flock(lock_fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except OSError:
        log("another fee-sniper holds the lock — exiting")
        return 1
    ss58 = ""
    try:
        ss58 = open(os.path.join(AGENT01_DIR, "keys", ".identity")).readline().strip()
    except Exception:
        pass
    if not ss58:
        ss58 = os.environ.get("AGENT", "")
    if not ss58:
        log("ERROR no agent-01 SS58 from keys/.identity or $AGENT — cannot poll MintFleet")
        return 1
    log(f"started poll={POLL_SECS:.0f}s dip_fee<={DIP_FEE} order={','.join(LOW_ORDER)} "
        f"reclaim_mult<={RECLAIM_MULT} order={','.join(RECLAIM_ORDER)}")
    ep = load_episode()
    dip_count = 0        # consecutive polls fee<=DIP_FEE with ok sources
    reclaim_count = 0    # consecutive polls mult<=RECLAIM_MULT with ok sources
    live_fee, live_ts = None, 0.0
    while True:
        now = time.time()
        # --- source 1: MintFleet lookup (feeMultiplier / feePaused) ---
        mf = curl_json(f"https://flop.mintfleet.app/api/lookup?address={ss58}")
        mult = mf_fee = None
        fee_paused = None
        if isinstance(mf, dict):
            try:
                mult = float(mf.get("feeMultiplier"))
                if mult > 1e12:
                    mult /= 1e18
                if not (0 < mult <= 1000):
                    mult = None
                else:
                    mf_fee = 0.0118 * mult
                fee_paused = mf.get("feePaused")
            except Exception:
                mult = mf_fee = None
        # --- source 2: live-pick cross-check every 60s ---
        # Model list rotates: qwen3-4b was dropped live on 13 Dec 2026
        # (pick returns 404 how-to, models=[32b-fp8,14b,8b]), which
        # silently staled this source. Try models in order until one
        # returns a fee; only the fee field is used, never the miner.
        if now - live_ts >= LIVE_PICK_EVERY or live_fee is None:
            for model in ("qwen/qwen3-14b", "qwen/qwen3-8b", "qwen/qwen3-4b"):
                pick = curl_json(f"https://live.138-201-203-184.sslip.io/pick?model={model}&flop=1")
                if isinstance(pick, dict):
                    try:
                        f = float(pick.get("network_open_fee_flop_now"))
                        if 0 < f <= 5:
                            live_fee, live_ts = f, now
                            break
                    except Exception:
                        pass
        live_age = now - live_ts if live_ts else 999999
        # --- fail-closed evaluation ---
        reasons = []
        if mf_fee is None:
            reasons.append("mintfleet-unavailable")
        if fee_paused is True:
            reasons.append("feePaused")
        if mult is not None and mult > MAX_MULT:
            reasons.append(f"mult>{MAX_MULT:.0f}")
        if live_fee is None or live_age > STALE_SECS:
            reasons.append("live-pick-stale")
        elif mf_fee is not None and abs(mf_fee - live_fee) / max(mf_fee, live_fee) > AGREE_TOL:
            reasons.append("sources-disagree>20%")
        ok = not reasons
        fee = None
        if mf_fee is not None and live_fee is not None and live_age <= STALE_SECS:
            fee = max(mf_fee, live_fee)  # conservative effective fee
        elif mf_fee is not None:
            fee = mf_fee
        state = {
            "fee": round(fee, 6) if fee is not None else None,
            "mult": round(mult, 4) if mult is not None else None,
            "ts": int(now), "ok": ok,
            "reason": ",".join(reasons) if reasons else "ok",
            "sources": {
                "mintfleet": {"fee": round(mf_fee, 6) if mf_fee is not None else None,
                              "mult": round(mult, 4) if mult is not None else None,
                              "feePaused": fee_paused, "ts": int(now) if mf_fee is not None else None},
                "livepick": {"fee": live_fee, "ts": int(live_ts) if live_ts else None,
                             "age_secs": int(live_age) if live_ts else None},
            },
        }
        try:
            atomic_json(FEE_STATE, state)
        except Exception as e:
            log(f"WARN cannot write {FEE_STATE}: {e}")
        # --- episode / sustained counters ---
        if ok and fee is not None and fee <= DIP_FEE:
            dip_count += 1
        else:
            dip_count = 0
        if ok and mult is not None and mult <= RECLAIM_MULT:
            reclaim_count += 1
        else:
            reclaim_count = 0
        if fee is not None and fee > EPISODE_END_FEE and ep["dip"]["active"]:
            ep["dip"] = {"active": False, "triggered": []}
            log(f"dip episode ended fee={fee:.4f} > {EPISODE_END_FEE}")
        if mult is not None and mult > RECLAIM_MULT + 2 and ep["reclaim"]["active"]:
            ep["reclaim"] = {"active": False, "triggered": []}
            log(f"reclaim episode ended mult={mult:.2f}")
        # --- test override (dry wake proof; records nothing) ---
        test_threshold = None
        test_token = ""
        try:
            raw = open(TEST_FILE).read().strip()
            test_threshold = float(raw.split()[0])
            test_token = f"{raw}|{int(os.path.getmtime(TEST_FILE))}"
        except Exception:
            test_threshold = None
        log(f"fee={fee if fee is None else round(fee,4)} mult={mult if mult is None else round(mult,2)} "
            f"ok={ok} reason={state['reason']} dip_count={dip_count} reclaim_count={reclaim_count}"
            + (f" TEST_THRESHOLD={test_threshold}" if test_threshold is not None else ""))
        triggered = False
        if (test_threshold is not None and fee is not None and fee <= test_threshold
                and ep.get("last_test_token") != test_token and not ONCE):
            reg = registry_agents(now)
            for n in LOW_ORDER:
                why = low_eligible(n, now, reg)
                if why:
                    log(f"test trigger skip agent-{n}: {why}")
                    continue
                touch_trigger(n, "low-balance", fee, mult or 0, test=True)
                ep["last_test_token"] = test_token
                log(f"TEST TRIGGER agent-{n} early-wake only (fee={fee:.4f} real gates still apply; "
                    f"no episode/cooldown recorded)")
                triggered = True
                break
            if not triggered:
                log("TEST override present but no eligible low-balance agent")
                ep["last_test_token"] = test_token
        elif not ONCE and ok and fee is not None:
            # --- real triggers: low-balance first, then reclaim ---
            outstanding = any_trigger_outstanding()
            spacing_ok = now - float(ep.get("last_trigger_ts") or 0) >= TRIGGER_SPACING
            reg = registry_agents(now)
            if outstanding:
                log(f"trigger outstanding for agent-{outstanding} — waiting for consumption")
            elif not spacing_ok:
                log(f"trigger spacing: last trigger {int(now - float(ep.get('last_trigger_ts') or 0))}s ago "
                    f"(<{TRIGGER_SPACING}s) — sequential discipline")
            elif reg is None or len(reg) >= 5:
                log(f"registry count {'unreadable' if reg is None else len(reg)} — no trigger (cap 5)")
            elif dip_count >= 2:
                if not ep["dip"]["active"]:
                    ep["dip"] = {"active": True, "triggered": []}
                    log(f"dip episode started fee={fee:.4f} mult={mult:.2f}")
                for n in LOW_ORDER:
                    if n in ep["dip"]["triggered"]:
                        continue
                    if not cooldown_ok(n, "dip", now):
                        log(f"skip agent-{n}: 30min trigger cooldown")
                        continue
                    why = low_eligible(n, now, reg)
                    if why:
                        log(f"skip agent-{n}: {why}")
                        continue
                    touch_trigger(n, "low-balance", fee, mult)
                    record_cooldown(n, "dip", now)
                    ep["dip"]["triggered"].append(n)
                    ep["last_trigger_ts"] = int(now)
                    log(f"TRIGGER agent-{n} low-balance early-wake fee={fee:.4f} mult={mult:.2f} "
                        f"episode_triggered={ep['dip']['triggered']}")
                    triggered = True
                    break
                if not triggered and reclaim_count < 2:
                    log("dip sustained but no eligible low-balance agent left this episode")
            if (not triggered and not outstanding and spacing_ok
                    and reg is not None and len(reg) < 5 and reclaim_count >= 2):
                if not ep["reclaim"]["active"]:
                    ep["reclaim"] = {"active": True, "triggered": []}
                    log(f"reclaim episode started mult={mult:.2f} fee={fee:.4f}")
                for n in RECLAIM_ORDER:
                    if n in ep["reclaim"]["triggered"]:
                        continue
                    if not cooldown_ok(n, "reclaim", now):
                        log(f"reclaim skip agent-{n}: 30min trigger cooldown")
                        continue
                    if os.path.exists(trigger_path(n)):
                        continue
                    touch_trigger(n, "reclaim", fee, mult)
                    record_cooldown(n, "reclaim", now)
                    ep["reclaim"]["triggered"].append(n)
                    ep["last_trigger_ts"] = int(now)
                    log(f"TRIGGER agent-{n} reclaim early-wake mult={mult:.2f} fee={fee:.4f} "
                        f"episode_triggered={ep['reclaim']['triggered']}")
                    triggered = True
                    break
        try:
            atomic_json(EPISODE_FILE, ep)
        except Exception as e:
            log(f"WARN cannot write {EPISODE_FILE}: {e}")
        if ONCE:
            log("once mode: state written, no trigger logic run")
            return 0
        time.sleep(POLL_SECS)

if __name__ == "__main__":
    sys.exit(main())
PY
