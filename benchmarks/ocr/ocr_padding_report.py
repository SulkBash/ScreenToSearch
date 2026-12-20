"""Build the three-way OCR padding benchmark report from scored CSV files."""
import csv
import json
from pathlib import Path
from statistics import mean

ROOT = Path('rust/target/rounding-bench/padding')
VARIANTS = ('current', 'floor', 'padding')


def read(path):
    with path.open(encoding='utf-8-sig', newline='') as stream:
        return list(csv.DictReader(stream))


def cell(value):
    return str(value).replace('|', r'\|').replace('\n', ' ') or '(missing)'


def table(headers, rows):
    return '\n'.join(['| ' + ' | '.join(headers) + ' |',
                      '| ' + ' | '.join('---' for _ in headers) + ' |'] +
                     ['| ' + ' | '.join(cell(v) for v in row) + ' |' for row in rows])


def report(root=ROOT):
    summaries = read(root / 'summary.csv')
    regions = read(root / 'regions.csv')
    index = {(r['case'], r['variant']): r for r in summaries}
    cases = sorted({r['case'] for r in summaries})
    if len(index) != len(summaries) or set(index) != {(c, v) for c in cases for v in VARIANTS}:
        raise ValueError('Expected exactly one summary per case and variant')
    if any(int(r['trials']) != 20 for r in summaries):
        raise ValueError('Expected 20 measured trials per case and variant')
    if set(cases) != {r['case'] for r in regions}:
        raise ValueError('Summary and region cases differ')

    def group(r):
        if not r['case'].startswith('desktop_'):
            return 'Screenshots'
        return 'Isolated digits' if r['expected'].isdigit() else 'Other synthetic labels'

    provider = summaries[0]['provider']
    out = ['# OCR padding comparison', '',
           f'Optimized PP-OCRv6 run on {provider} with {len(cases)*60} measured scans. Current uses the default resize rule. Floor rounds down to the nearest multiple of 32 without subtracting an extra block.', '',
           'The three variants use the same inputs and scoring. Padding keeps native resolution up to 2048 pixels on the longest side, resizes proportionally above that limit, and pads the right and bottom to the next multiple of 32 with neutral gray. Recognition uses original pixels.', '',
           '## Accuracy', '']
    rows = []
    for name in ('Screenshots', 'Isolated digits', 'Other synthetic labels', 'Overall'):
        items = [r for r in regions if name == 'Overall' or group(r) == name]
        chars = sum(len(''.join(r['expected'].split())) for r in items)
        for v in VARIANTS:
            errors = sum(int(r[v + '_errors']) for r in items)
            exact = sum(int(r[v + '_errors']) == 0 for r in items)
            rows.append((name, v, f'{exact}/{len(items)}', f'{errors / chars:.2%}' if chars else 'n/a'))
    out += [table(('Set', 'Variant', 'Exact regions', 'CER'), rows), '',
            'Each annotated region counts once. Words are assigned by center. Scoring ignores whitespace and preserves case and punctuation. CER is total edit distance divided by reference characters. Predictions outside labeled regions are unscored.', '',
            '## Timing by input', '', 'Times are milliseconds. First and total are medians. The p95 is the 19th sorted value of 20 trials.', '']
    def change(new, old):
        return f"{(new / old - 1):+.1%}"

    rows = []
    for c in cases:
        current = float(index[c, 'current']['total_ms'])
        for v in VARIANTS:
            row = index[c, v]
            rows.append((c, v, row['detector'], f"{row['exact']}/{row['regions']}",
                         row['first_ms'], row['total_ms'], row['p95_total_ms'],
                         change(float(row['total_ms']), current) if v != 'current' else '-'))
    out += [table(('Input', 'Variant', 'Detector pixels', 'Exact', 'First', 'Total',
                   'p95 total', 'Total vs current'), rows), '',
            '## Equal-weight timing means', '',
            'Each input contributes its median once. The desktop_2048 aligned control is excluded.', '']
    rows = []
    for label, selected in [('Desktop', [c for c in cases if c.startswith('desktop_') and c != 'desktop_2048']),
                            ('Screenshots', [c for c in cases if not c.startswith('desktop_')]),
                            ('Overall', [c for c in cases if c != 'desktop_2048'])]:
        if not selected:
            continue
        for v in VARIANTS:
            first = mean(float(index[c, v]['first_ms']) for c in selected)
            total = mean(float(index[c, v]['total_ms']) for c in selected)
            if v == 'current':
                base_first, base_total = first, total
            rows.append((label, v, f"{first:.2f}", change(first, base_first) if v != 'current' else '-',
                         f"{total:.2f}", change(total, base_total) if v != 'current' else '-'))
    out += [table(('Set', 'Variant', 'Mean first ms', 'First vs current',
                   'Mean total ms', 'Total vs current'), rows), '']
    changes = [r for r in regions if len({int(r[v + '_errors']) == 0 for v in VARIANTS}) > 1]
    if 'slime' in cases:
        out += ['## Desktop label spacing', '',
                'The accuracy metric ignores spaces. These are the full first lines from the engine, before scoring by region.', '']
        lines = []
        for v in VARIANTS:
            doc = json.loads((root / f'slime-{v}.json').read_bytes())
            lines.append((v, doc['text'].splitlines()[0] if doc['text'] else ''))
        out += [table(('Variant', 'First line'), lines), '']
    out += ['## Exact-match changes', '',
            'Regions are shown when exact-match status differs across variants.', '']
    out += [table(('Input', 'Expected', *VARIANTS), [(r['case'], r['expected'], *(r[v] for v in VARIANTS)) for r in changes]) if changes else 'No exact-match status changes.', '',
            '## Method and limitations', '',
            'Two warmups per variant and input precede 20 measured trials, with variant order rotating. Each scan makes one detector call. First text and final document times include input preparation. When there is no partial result, first and final times coincide.', '',
            'The aligned control uses the same detector dimensions and must produce identical OCR documents across variants. Its timing differences give a rough indication of measurement noise.', '',
            'These results describe the selected inputs and machine. Small timing differences can reflect system load. Screen capture, image decoding, model startup, worker IPC, rendering and rescans are excluded. Synthetic labels repeat across desktop fixtures, and screenshot crops do not represent full-display capture or large-display tiling.', '',
            'See [summary.csv](summary.csv), [regions.csv](regions.csv) and [runs.jsonl](runs.jsonl) for scores, predictions and raw timings.', '',
            '## Reproduce with the local inputs', '',
            'From the repository root, with the original PNG and TSV files in rust/target/rounding-bench/inputs, run the following in PowerShell.', '',
            '~~~powershell', "$env:SCREEN_TO_SEARCH_HW_ACCEL = '1'",
            'cargo test --manifest-path rust/Cargo.toml --offline -p sts-core --release ocr::rounding_bench -- --include-ignored --nocapture --test-threads=1',
            'python benchmarks/ocr/ocr_rounding_score.py', 'python benchmarks/ocr/ocr_padding_report.py', '~~~', '']
    (root / 'comparison.md').write_text('\n'.join(out), encoding='utf-8')


if __name__ == '__main__':
    report()
