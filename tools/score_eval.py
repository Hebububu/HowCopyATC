"""Score model results against hand-checked references.

Usage:
    python tools/score_eval.py <references.json> <report.md> name=results.jsonl [name=results.jsonl ...]

references.json comes from recordings/gimpo-eval/label.html ("내보내기"); results come from
`howcopyatc file <clips> --jsonl`. Both sides are re-run through `howcopyatc rescore` so the
read-back items and callsigns are extracted by the same rules.

Scores (clips marked "unclear" are left out; "???" in a reference matches anything):
  WER        word error rate after lowercasing, spoken digits -> digits, punctuation removed
  item R/P   read-back items (squawk, FL, runway, ...): reference items found / model items correct
  call R/P   callsigns (ICAO code incl. flight number), same idea
"""
import json
import re
import statistics as st
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
EXE = ROOT / "target" / "release" / "howcopyatc.exe"
# Options, in any order before the positional arguments:
#   --airport RKSS,RKPC  passed to rescore (runway fixing, hint names)
#   --session            results cover a whole session (e.g. all 757 Gimpo clips in order): rescore
#                        all of them so runway and callsign memory build up as in live use, then
#                        score only the checked clips
RESCORE_ARGS = []
FULL_SESSION = False
while len(sys.argv) > 1 and sys.argv[1].startswith("--"):
    flag = sys.argv.pop(1)
    if flag == "--airport":
        RESCORE_ARGS = ["--airport", sys.argv.pop(1)]
    elif flag == "--session":
        FULL_SESSION = True
    else:
        sys.exit(f"unknown option {flag}")

DIGITS = {"zero": "0", "one": "1", "two": "2", "three": "3", "tree": "3", "four": "4", "five": "5", "fife": "5",
          "six": "6", "seven": "7", "eight": "8", "nine": "9", "niner": "9"}


def words(text):
    t = text.lower()
    t = re.sub(r"\b(" + "|".join(DIGITS) + r")\b", lambda m: DIGITS[m.group(1)], t)
    t = re.sub(r"(?<=\d)[\s,-]+(?=\d\b)", "", t)  # "3 0 0" -> "300"
    t = re.sub(r"[^a-z0-9?.\s]", " ", t).replace(". ", " ")
    return [w.strip(".") for w in t.split() if w.strip(".")]


def edit_distance(ref, hyp):
    """Word edit distance; a '???' in the reference matches any single word for free."""
    prev = list(range(len(hyp) + 1))
    for i, r in enumerate(ref, 1):
        cur = [i] + [0] * len(hyp)
        for j, h in enumerate(hyp, 1):
            same = r == h or r == "???"
            cur[j] = min(prev[j] + 1, cur[j - 1] + 1, prev[j - 1] + (0 if same else 1))
        prev = cur
    return prev[-1]


def rescore(rows):
    """Run rows ({file, text}) through `howcopyatc rescore`; returns {file: row with slots/callsigns}."""
    with tempfile.TemporaryDirectory() as d:
        src, dst = Path(d) / "in.jsonl", Path(d) / "out.jsonl"
        src.write_text("\n".join(json.dumps(r, ensure_ascii=False) for r in rows) + "\n", encoding="utf-8")
        subprocess.run([str(EXE), "rescore", str(src), str(dst), *RESCORE_ARGS], check=True, capture_output=True)
        return {r["file"]: r for r in (json.loads(l) for l in dst.read_text(encoding="utf-8").splitlines() if l.strip())}


def items(row):
    return {(s["kind"], s["value"]) for s in row.get("slots", [])}


def calls(row):
    return {h["code"] for h in row.get("callsigns", [])}


def main():
    refs_path, report = Path(sys.argv[1]), Path(sys.argv[2])
    runs = [a.split("=", 1) for a in sys.argv[3:]]
    all_refs = json.loads(refs_path.read_text(encoding="utf-8"))
    # Only checked references: unchecked ones still hold a model's draft and would favour it.
    refs_list = [r for r in all_refs if r.get("done") and not r.get("unclear")]
    refs = rescore([{"file": r["file"], "text": r["reference"]} for r in refs_list])
    checked = sum(1 for r in refs_list if r.get("done"))

    lines = ["# 평가 결과\n", f"정답 {len(refs)}건 (확인 표시 {checked}건, 제외 건은 빼고 계산).\n"]
    lines.append("| 설정 | WER | 핵심 항목 재현율 | 핵심 항목 정밀도 | 콜사인 재현율 | 콜사인 정밀도 | 받아 적기 중앙값 | 90% |")
    lines.append("|---|---|---|---|---|---|---|---|")
    details = {}
    for name, path in runs:
        raw = [json.loads(l) for l in open(path, encoding="utf-8") if l.strip()]
        # Only the evaluated clips, in the same order as the references: callsign resolution
        # remembers earlier transmissions, so both sides must see the same history.
        if not FULL_SESSION:
            raw = [r for r in raw if r["file"] in refs]
        hyp = rescore([{"file": r["file"], "text": r.get("raw_text") or r["text"]} for r in raw])
        timing = [r["asr_ms"] for r in raw if r["file"] in refs]
        err = tot = 0
        ir = it = ip = ipt = cr = ct = cp = cpt = 0
        misses = []
        for f, ref in refs.items():
            h = hyp.get(f, {"text": "", "slots": [], "callsigns": []})
            rw, hw = words(ref["text"]), words(h["text"])
            err += edit_distance(rw, hw)
            tot += len([w for w in rw if w != "???"])
            ri, hi = items(ref), items(h)
            ir += len(ri & hi); it += len(ri); ip += len(ri & hi); ipt += len(hi)
            rc, hc = calls(ref), calls(h)
            cr += len(rc & hc); ct += len(rc); cp += len(rc & hc); cpt += len(hc)
            for k, v in ri - hi:
                misses.append((f, k, v, sorted(f"{a}={b}" for a, b in hi)))
        pct = lambda a, b: f"{100 * a / b:.1f}% ({a}/{b})" if b else "-"
        lines.append(
            f"| {name} | {100 * err / max(1, tot):.1f}% | {pct(ir, it)} | {pct(ip, ipt)} | {pct(cr, ct)} | {pct(cp, cpt)} | "
            f"{st.median(timing):.0f}ms | {sorted(timing)[int(len(timing) * 0.9) - 1]}ms |"
        )
        details[name] = misses
    for name, misses in details.items():
        lines.append(f"\n## {name}: 놓친 핵심 항목 {len(misses)}개\n")
        for f, k, v, got in misses[:60]:
            lines.append(f"- `{f}` {k} = **{v}** (모델: {', '.join(got) or '없음'})")
    report.write_text("\n".join(lines) + "\n", encoding="utf-8")
    print("\n".join(lines[:4 + len(runs)]))


if __name__ == "__main__":
    main()
