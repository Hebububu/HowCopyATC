"""Summarize callsign hits in `file --jsonl` / `rescore` output (no reference transcript needed).

A real callsign is heard several times in a session, so the share of hits whose code appears
2+ times is a rough consistency score; one-off foreign codes are likely wrong corrections.
Usage: python tools/callsign_stats.py results.jsonl [more.jsonl ...]
"""
import collections
import json
import sys

HOME = {"KAL", "AAR", "JJA", "JNA", "TWB", "ABL", "ASV", "ESR", "APZ"}
for path in sys.argv[1:]:
    rows = [json.loads(l) for l in open(path, encoding="utf-8")]
    hits = [h for r in rows for h in r["callsigns"]]
    c = collections.Counter(h["code"] for h in hits)
    airlines = collections.Counter(h["code"][:3] for h in hits)
    repeat = sum(v for v in c.values() if v >= 2)
    with_call = sum(1 for r in rows if r["callsigns"])
    print(f"== {path}")
    print(f"   with callsign {with_call}/{len(rows)}  hits {len(hits)}  seen 2+ times {repeat} ({100 * repeat / max(1, len(hits)):.0f}%)")
    print(f"   airlines {dict(airlines.most_common(10))}")
    odd = [f'"{h["heard"]}"->{h["code"]}' for h in hits if h["code"][:3] not in HOME and c[h["code"]] == 1]
    print(f"   one-off foreign ({len(odd)}): {'; '.join(odd)[:700]}")
