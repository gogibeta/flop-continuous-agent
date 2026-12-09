#!/usr/bin/env python3
"""Build dashboard/x-posts.json: every FLOP X post the user shared, with the
learning taken from it. Sources: the raw FxEmbed scans
(~/workspace/flop-testnet/latest-scan-2026-12-08/raw/*.md and
latest-scan-2026-12-09/raw/thread-*.json) plus the per-post notes in
FLOP-latest-tricks-2026-12-08.md. Output is public post text only.
Run: python3 build-x-posts.py  (writes dashboard/x-posts.json next to it)
"""
import json, os, re, glob

BASE = os.path.dirname(os.path.abspath(__file__))          # continuous-agent/
SCAN8 = os.path.expanduser("~/workspace/flop-testnet/latest-scan-2026-12-08/raw")
SCAN9 = os.path.expanduser("~/workspace/flop-testnet/latest-scan-2026-12-09/raw")
TRICKS = os.path.expanduser("~/workspace/flop-testnet/FLOP-latest-tricks-2026-12-08.md")
OUT = os.path.join(BASE, "dashboard", "x-posts.json")

# Learnings for the 9 Dec posts (from the scan notes; the Vietnamese teaser
# post had no readable screenshot text, so its learning says so).
LEARN9 = {
    "2130334583115964593": "Linh (Vietnamese teaser): says he found the escape from an error and promised a detailed guide on 9 Dec; screenshot text was not readable from the API payload, so nothing actionable was taken from this post yet.",
    "2130134493285712159": "Mitsuri: first inference / settle / voucher earned after holding 1 FLOP for days. Fees had dropped in the morning. Before trying she checked signed offer, operating status and recent small settlement history. Settle was 0.60 FLOP, miner paid 0.51, crossing the 0.50 refill threshold. She then applied for 10 FLOP and got 503 queue full.",
    "2130172504027304355": "Linh: buyers opening channels with very short max duration (e.g. 120s) cause sessions to time out without an answer — the miner needs 2-3 min after tokens to publish evidence on chain. Fix: use --via offer, --max-duration 600 or more (most offers allow 1200), never force-open with tiny durations, never instantly retry the same miner after failure.",
    "2130281985948160435": "MinerMaru: went 0 to 0.6 to 2.6 vouchers after switching from custom settlement code to the official CLI wallet/signing. Confirms the architecture: official CLI for signing/settlement, custom loop for monitoring/verification. CLI 0.11.1 confirmed current. His remaining problem was faucet congestion.",
    "2130247862881595870": "Kriptolia: fee spike fixed network-side; fees had been 1000x normal, now back to normal with max 100x. Sequence: update, small spend of at least 0.5 FLOP finalized payment after previous grant, then claim.",
    "2130538224485625959": "Linh miner-debugging thread + flop-labs/network#3209: his miner went dark 1h40m because one stuck DA publication made is_ready false and /session/open answered 503 to every buyer. Fix was permissionless computeChannel.timeout() on 16 dead channels — is_ready flipped true with no restart. Implemented live as reclaim-timeout.mjs; offer maxDuration raised 600 to 1200.",
    "2130531659124797912": "workhardli / xiaoyan-01 miner lead: RTX A6000, Qwen3-14B, from 0.8 FLOP, up to 32 turns/job, 24 slots, find on flopmesh.com / hayesfloptribe.com. Direct order endpoint is authenticated (GET returns 401) — never POST blindly. Recorded as a lead only; loop scans the same flopmesh pool.",
}


def learnings_from_tricks():
    """Map status id -> learning text from the tricks doc per-post notes."""
    out = {}
    try:
        text = open(TRICKS).read()
    except Exception:
        return out
    # Section 1 sections: ### 1. @author — 5 Dec 09:29 UTC — https://x.com/.../status/<id>
    parts = re.split(r"\n### \d+\. @", text)
    for p in parts[1:]:
        m = re.search(r"/status/(\d+)", p)
        if not m:
            continue
        sid = m.group(1)
        # Body after the heading line: strip markdown, take first ~300 chars.
        body = p.split("\n", 1)[1] if "\n" in p else ""
        body = re.sub(r"[#>*`]", "", body)
        body = " ".join(body.split())
        out[sid] = body[:300]
    # Section 2 bullets: - **L1. @author, 7 Dec** — <id>. <note...>
    sec2 = text.split("## 2. Linked / quoted posts fetched (8)", 1)
    if len(sec2) == 2:
        sec2 = sec2[1].split("## 3.", 1)[0]
        for m in re.finditer(r"- \*\*L\d+\. @[^*]+\*\* — (\d+)\.\s*(.*?)(?=\n- \*\*L\d+\.|\Z)", sec2, re.S):
            sid, note = m.group(1), m.group(2)
            note = re.sub(r"[#>*`]", "", note)
            out[sid] = " ".join(note.split())[:300]
    return out


def clean(s):
    return " ".join((s or "").split())


def sort_key(date_s):
    """Parse 'Sun Dec 06 13:12:27 +0000 2026' or '8 Dec 2026' to a sortable key."""
    from datetime import datetime
    for fmt in ("%a %b %d %H:%M:%S %z %Y", "%d %b %Y"):
        try:
            return datetime.strptime(date_s, fmt).isoformat()
        except Exception:
            continue
    return date_s


def main():
    learn = learnings_from_tricks()
    posts = {}

    # 5-8 Dec raw .md files: the JSON stats block holds the full status.
    for f in sorted(glob.glob(os.path.join(SCAN8, "*.md"))):
        raw = open(f, errors="replace").read()
        m = re.search(r"\n(\{\"status\":.*)$", raw, re.S)
        if not m:
            continue
        try:
            st = json.loads(m.group(1))["status"]
        except Exception:
            continue
        sid = str(st.get("id", ""))
        if not sid or sid in posts:
            continue
        posts[sid] = {
            "id": sid,
            "author": (st.get("author") or {}).get("screen_name", ""),
            "date": st.get("created_at", ""),
            "url": st.get("url", ""),
            "text": clean(st.get("text", ""))[:500],
            "learning": learn.get(sid, ""),
        }

    # 9 Dec thread .json files (FxEmbed format).
    for f in sorted(glob.glob(os.path.join(SCAN9, "thread-*.json"))):
        try:
            d = json.load(open(f))
            st = d.get("status") or {}
        except Exception:
            continue
        sid = str(st.get("id", ""))
        if not sid or sid in posts:
            continue
        posts[sid] = {
            "id": sid,
            "author": (st.get("author") or {}).get("screen_name", ""),
            "date": st.get("created_at", ""),
            "url": st.get("url", ""),
            "text": clean(st.get("text", ""))[:500],
            "learning": LEARN9.get(sid, ""),
        }

    # flop-labs/network#3209 (shared alongside Linh's post, not an X post).
    posts["issue-3209"] = {
        "id": "issue-3209",
        "author": "ntllinh2511 (GitHub)",
        "date": "8 Dec 2026",
        "url": "https://github.com/flop-labs/network/issues/3209",
        "text": "Miner worker 0.1.544: after a DA timeout in close.transcript / close.seal, recovery re-publishes the blob but the close is never resumed; served sessions end as timeouts. DA providers answer 429 with retry-after up to 60s; median da.submit ~100s vs 120s worker timeout. Network-wide qwen3-8b: 27,731 settled vs 14,543 timeouts (34%).",
        "learning": LEARN9["2130538224485625959"],
    }

    ordered = sorted(posts.values(), key=lambda p: (sort_key(p["date"]), p["id"]))
    os.makedirs(os.path.dirname(OUT), exist_ok=True)
    data = {"generated": "2026-12-09", "count": len(ordered), "posts": ordered}
    json.dump(data, open(OUT, "w"), indent=2, ensure_ascii=False)
    print(f"wrote {OUT}: {len(ordered)} posts")
    for p in ordered:
        print(f"- {p['date'][:10]} @{p['author']} {p['id']}")


if __name__ == "__main__":
    main()
