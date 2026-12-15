"""Compare `howcopyatc file --jsonl` results from several models on the same segments.

Usage: python tools/compare_models.py <segments dir> <report.md> name=results.jsonl [name=results.jsonl ...]

There is no reference transcript, so the scores use what is known about the airport:
runways and frequencies that exist, and airline callsigns followed by a flight number.
"""
import json
import random
import re
import statistics as st
import sys
from pathlib import Path

# Gimpo (RKSS): runways and AIP frequencies (AD 2.18).
RUNWAYS = {"14L", "14R", "32L", "32R"}
FREQS = {
    "118.1", "118.05", "121.9", "121.95", "130.875", "131.325", "129.525", "131.375", "131.175",
    "121.975", "126.4", "119.05", "119.75", "119.1", "124.7", "120.8", "121.35", "124.2",
    "121.4", "124.8", "125.15",
}
AIRLINES = r"korean ?air|asiana|jeju ?air|jin ?air|teeway|t'?way|air busan|air seoul|eastar|aero ?k|air premia|hi ?air"
CALLSIGN = re.compile(rf"\b(?:{AIRLINES})[\s,]*\d{{2,4}}\b", re.I)
DIGITS = {"zero": "0", "one": "1", "two": "2", "three": "3", "tree": "3", "four": "4", "five": "5",
          "fife": "5", "six": "6", "seven": "7", "eight": "8", "nine": "9", "niner": "9"}
DIGIT_WORD = re.compile(r"\b(" + "|".join(DIGITS) + r")\b", re.I)
DIGIT_RUN = re.compile(r"\b\d\b(?:(?:\s*[-,]\s*|\s+)\d\b)+")


def spoken_digits(text):
    """Same idea as atc::normalize: "EIGHT ZERO ONE ONE" and "8-0-1-1" -> "8011"."""
    t = DIGIT_WORD.sub(lambda m: DIGITS[m.group(1).lower()], text)
    return DIGIT_RUN.sub(lambda m: re.sub(r"\D", "", m.group(0)), t)


def norm_freq(v):
    return v.rstrip("0").rstrip(".") if "." in v else v


def load(path):
    return {r["file"]: r for r in (json.loads(l) for l in open(path, encoding="utf-8"))}


def score(rows):
    asr = [r["asr_ms"] for r in rows.values()]
    rw = [s["value"] for r in rows.values() for s in r["slots"] if s["kind"] == "runway"]
    fq = [norm_freq(s["value"]) for r in rows.values() for s in r["slots"] if s["kind"] == "frequency"]
    calls = sum(1 for r in rows.values() if CALLSIGN.search(spoken_digits(r["text"])))
    return {
        "n": len(rows),
        "asr_med": st.median(asr),
        "asr_p90": sorted(asr)[int(len(asr) * 0.9) - 1],
        "suspect": sum(r["suspect"] for r in rows.values()),
        "runways": len(rw),
        "runway_ok": sum(v in RUNWAYS for v in rw),
        "freqs": len(fq),
        "freq_ok": sum(v in FREQS for v in fq),
        "callsigns": calls,
        "slots": sum(len(r["slots"]) for r in rows.values()),
        "check": sum(1 for r in rows.values() for s in r["slots"] if not s["ok"]),
    }


def pct(a, b):
    return f"{a}/{b} ({100 * a / b:.0f}%)" if b else "-"


def main():
    seg_dir, report = Path(sys.argv[1]), Path(sys.argv[2])
    runs = [a.split("=", 1) for a in sys.argv[3:]]
    results = {name: load(p) for name, p in runs}
    offsets = {json.loads(l)["file"]: json.loads(l)["offset_s"] for l in open(seg_dir / "segments.jsonl", encoding="utf-8")}

    out = ["# 모델 비교: 김포 타워 VATSIM 녹음\n"]
    out.append(f"교신 {len(offsets)}건. 정답 자막이 없어 공항 정보로 타당성을 잽니다.\n")
    out.append("| 모델 | 받아 적기 중앙값 | 90% | (?) | 활주로 타당 (14L/14R/32L/32R) | 주파수 타당 (AIP) | 콜사인+편명 인식 | 핵심 항목 수 | (check) |")
    out.append("|---|---|---|---|---|---|---|---|---|")
    for name, rows in results.items():
        s = score(rows)
        out.append(
            f"| {name} | {s['asr_med']:.0f}ms | {s['asr_p90']}ms | {s['suspect']} | {pct(s['runway_ok'], s['runways'])} | "
            f"{pct(s['freq_ok'], s['freqs'])} | {s['callsigns']} | {s['slots']} | {s['check']} |"
        )

    random.seed(7)
    common = sorted(set.intersection(*(set(r) for r in results.values())))
    sample = sorted(random.sample(common, min(40, len(common))))
    out.append("\n## 무작위 표본 40건\n")
    out.append("`segments` 폴더의 WAV를 들으며 비교하세요. 위치는 원본 녹음(full.wav) 기준입니다.\n")
    for f in sample:
        m, s = divmod(offsets.get(f, 0), 60)
        out.append(f"### {int(m):02d}:{s:04.1f} `{f}`\n")
        out.append("| 모델 | 받아 적은 내용 | 핵심 항목 |\n|---|---|---|")
        for name, rows in results.items():
            r = rows[f]
            slots = " / ".join((x["value"] if x["ok"] else x["value"] + "?") for x in r["slots"])
            text = r["text"].replace("|", "/")
            out.append(f"| {name} | {'(?) ' if r['suspect'] else ''}{text} | {slots} |")
        out.append("")
    report.write_text("\n".join(out) + "\n", encoding="utf-8")
    print(f"wrote {report}")


if __name__ == "__main__":
    main()
