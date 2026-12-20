"""Score OCR regions by word centers and summarize three-way release timings.

Run from the repo root after benchmarks/ocr/ocr_rounding_fixture.ps1 and
cargo test --manifest-path rust/Cargo.toml --release -p sts-core benchmark_rounding -- --ignored
Then run python benchmarks/ocr/ocr_padding_report.py to produce the report.
To add screenshots, put a PNG and a matching UTF-8 TSV (x, y, w, h, text, no
header) in the inputs directory. Use non-overlapping boxes, one line per box.
"""
import csv
import json
import math
from collections import defaultdict
from pathlib import Path
from statistics import median

BASE = Path("rust/target/rounding-bench")
ROOT = BASE / "padding"
VARIANTS = ("current", "floor", "padding")


def distance(a, b):
    row = list(range(len(b) + 1))
    for i, x in enumerate(a, 1):
        prev, row = row, [i]
        for j, y in enumerate(b, 1):
            row.append(min(row[-1] + 1, prev[j] + 1, prev[j-1] + (x != y)))
    return row[-1]


def predictions(case, variant, labels):
    doc = json.loads((ROOT / f"{case}-{variant}.json").read_text(encoding="utf-8"))
    rows = [[] for _ in labels]
    outside = []
    for line in doc["lines"]:
        for word in line["words"]:
            b = word["bounds"]
            cx, cy = b["x"] + b["width"]/2, b["y"] + b["height"]/2
            for row, (x, y, w, h, _) in zip(rows, labels):
                if x <= cx < x+w and y <= cy < y+h:
                    row.append((b["x"], word["text"]))
                    break
            else:
                outside.append(word["text"])
    return [" ".join(t for _, t in sorted(row)) for row in rows], outside


def normalized(text):
    return "".join(text.split())


def write_csv(name, rows):
    with (ROOT / name).open("w", newline="", encoding="utf-8-sig") as f:
        writer = csv.DictWriter(f, fieldnames=list(rows[0]))
        writer.writeheader()
        writer.writerows(rows)


def main():
    groups = defaultdict(list)
    for line in (ROOT / "runs.jsonl").read_text().splitlines():
        run = json.loads(line)
        groups[run["case"], run["variant"]].append(run)
    assert groups, "Missing trials"
    cases = {case for case, _ in groups}
    assert len({r["provider"] for runs in groups.values() for r in runs}) == 1
    assert cases == {p.stem for p in (BASE / "inputs").glob("*.png")}
    summaries, details = [], []
    for case in sorted(cases):
        orders = list(zip(*(groups[case, v] for v in VARIANTS)))
        for trial in orders:
            assert sorted(r["position"] for r in trial) == [0, 1, 2]
            assert len({tuple(r["input"]) for r in trial}) == 1
        if case == "desktop_2048":
            assert len({(ROOT / f"{case}-{v}.json").read_bytes() for v in VARIANTS}) == 1, (
                "Aligned control should have identical OCR output"
            )
        with (BASE / "inputs" / f"{case}.tsv").open(encoding="utf-8-sig") as f:
            labels = [(*map(int, parts[:4]), parts[4]) for parts in csv.reader(f, delimiter="\t")]
        entries = [dict(case=case, x=x, y=y, expected=t) for x, y, _, _, t in labels]
        for v in VARIANTS:
            runs = groups[case, v]
            assert [r["trial"] for r in runs] == list(range(20)), case
            assert all(r["stable"] for r in runs), f"Non-deterministic OCR for {case}/{v}"
            assert all(0 < r["detect_ms"] <= r["first_ms"] <= r["total_ms"] for r in runs)
            actual, outside = predictions(case, v, labels)
            s = dict(case=case, variant=v, provider=runs[0]["provider"],
                     detector="x".join(map(str, runs[0]["detector"])), trials=len(runs))
            for metric in ("detect_ms", "first_ms", "total_ms"):
                values = sorted(r[metric] for r in runs)
                s[metric] = round(median(values), 2)
                s["p95_"+metric] = round(values[math.ceil(0.95*len(values))-1], 2)
            s.update(exact=0, regions=len(entries), errors=0, characters=0,
                     extra_words=len(outside) if case.startswith("desktop_") else "")
            for e, value in zip(entries, actual):
                target, observed = normalized(e["expected"]), normalized(value)
                e[v] = value
                e[v+"_errors"] = distance(target, observed)
                s["errors"] += e[v+"_errors"]
                s["characters"] += len(target)
                s["exact"] += int(target == observed)
            summaries.append(s)
        details.extend(entries)
    write_csv("summary.csv", summaries)
    write_csv("regions.csv", details)
    for group in ("screenshots", "digits", "labels"):
        def category(e):
            if not e["case"].startswith("desktop_"):
                return "screenshots"
            return "digits" if e["expected"].isdigit() else "labels"
        items = [e for e in details if category(e) == group]
        if items:
            for v in VARIANTS:
                exact = sum(e[v+"_errors"] == 0 for e in items)
                errors = sum(e[v+"_errors"] for e in items)
                chars = sum(len(normalized(e["expected"])) for e in items)
                print(group, v, f"exact {exact}/{len(items)}, CER {errors}/{chars} ({errors/chars:.2%})")


if __name__ == "__main__":
    main()
