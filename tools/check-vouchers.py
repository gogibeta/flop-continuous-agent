#!/usr/bin/env python3
"""Read-only voucher checker (idea: kvzuobai/flop-agent-starter
scripts/check_vouchers.py; reports flop-labs/network#3888, #3898).

Shows recent voucher mints for an agent address side by side with the
exact regime-B expectation. No key, no transaction, GET only.

Regime B (since 16 Dec 2026, current runtime 1014058): agent voucher mint is
    raw = aggregateGn * 20_000_000_000 + verified_turns * 1   (units 1e-18)
i.e. voucher = Gn * 2e-8 + turns * 1e-18; miner mints 85% of agent.
Escrow size does not change the mint. 1 voucher = 50,000,000 Gn.
FLOP has not confirmed whether 2e-8 is the intended fixed price.

Usage: python3 tools/check-vouchers.py <SS58> [--limit 10]
"""
import json, sys, time, urllib.error, urllib.request

def main() -> int:
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    limit = 10
    if "--limit" in sys.argv:
        limit = int(sys.argv[sys.argv.index("--limit") + 1])
    if not args:
        print(__doc__); return 2
    addr = args[0]
    url = f"https://testnet.flopscan.io/api/accounts/{addr}/vouchers?limit={limit}"
    req = urllib.request.Request(url, headers={"User-Agent": "flop-continuous-agent/check-vouchers"})
    data = None
    for attempt in range(4):  # flopscan 503 Era-T flap is common
        try:
            with urllib.request.urlopen(req, timeout=30) as r:
                data = json.load(r); break
        except urllib.error.HTTPError as e:
            if e.code != 503 or attempt == 3:
                print(f"flopscan HTTP {e.code}; retry later"); return 1
            time.sleep(3 * (attempt + 1))
    recent = data.get("recent") or data.get("items") or []
    print(f"address {addr}  total_units={data.get('units') or data.get('total')}")
    for it in recent:
        units = int(it.get("units", 0))
        print(f"block {it.get('blockNumber')}  minted {units/1e18:.10f} vouchers"
              f"  (implied Gn ~{units/1e18/2e-8:,.0f} at 2e-8)")
    if not recent:
        print("no recent mints returned (flopscan may be flapping; retry)")
    return 0

if __name__ == "__main__":
    raise SystemExit(main())
