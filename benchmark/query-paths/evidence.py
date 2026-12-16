"""Audit the two fixed mixed pilots and export path-free evidence. Python 3.10+."""
import csv
import hashlib
import json
import math
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent
CAT = json.loads((ROOT / 'catalog.json').read_bytes())
MIX = CAT['suites']['mixed']
SCHEDULE = {'first-use': 1, 'warmup': 2, 'pressure': 20}
HEAVY = {'mixed-fanout', 'mixed-skew'}


def require(ok, context):
    if not ok:
        raise ValueError(context)


def digest(body):
    return hashlib.sha256(body).hexdigest()


def load(path):
    return json.loads(path.read_bytes())


def table(path, rows):
    with path.open('x', newline='') as stream:
        writer = csv.DictWriter(stream, fieldnames=list(rows[0]), delimiter='\t', lineterminator='\n')
        writer.writeheader()
        writer.writerows(rows)


def audit(directory, order, reports, bodies):
    report = load(directory / 'report.json')
    require(report['complete'] and report['comparable'] and not report['errors'], 'incomplete pair')
    require(report['workload'] == 'mixed' and report['mode'] == 'pilot'
            and report['order'].upper() == order, 'wrong protocol')
    require(report['protocol']['concurrency'] == 4, 'wrong concurrency')
    require({g['graphId'] for g in report['sourceInputs']} == set(CAT['graphs']), 'wrong fixture')
    samples, resources = [], []
    for name in ['base', 'candidate']:
        arm = report['arms'][name]
        require(arm['complete'] and not arm['errors'] and arm['mixedStorageOracle'], name)
        key = (report['manifestSha256'], report['catalogSha256'], arm['binarySha256'])
        require(reports.setdefault(name, key) == key, 'inputs changed between pairs')
        load_only = arm['loading']['lifetime']
        query = arm['queryLifecycle']
        resources.append(dict(order=order, arm=name, binary=arm['binarySha256'],
                              manifest=report['manifestSha256'], catalog=report['catalogSha256'],
                              readyMs=load(directory / name / 'load-only/ready.json')['wallMs'],
                              loadCpuS=load_only['cpuSeconds'], loadRssBytes=load_only['kernelPeakRssBytes'],
                              pressureMs=arm['pressure']['wallMs'], pressureCpuS=arm['pressure']['cpuSeconds'],
                              queryCpuS=query['cpuSeconds'], queryRssBytes=query['kernelPeakRssBytes']))
        require(len(arm['samples']) == sum(SCHEDULE.values()) * len(MIX), 'incomplete arm')
        for stage, rounds in SCHEDULE.items():
            records = sorted((r for r in arm['samples'] if r['stage'] == stage), key=lambda r: r['sequence'])
            require(len(records) == len(MIX) * rounds, stage)
            for i, row in enumerate(records):
                case = MIX[i % len(MIX)]
                require(row['case'] == case and row['sequence'] == i and row['passed'], case)
                require(row['querySha256'] == CAT['cases'][case]['sha256'], case)
                require(sorted(row['graphIds']) == sorted(CAT['graphs']), 'wrong request scope')
                prefix = directory / name / 'query' / stage / f'{i:06}'
                receipt = load(prefix.with_suffix('.receipt.json'))
                raw = prefix.with_suffix('.json').read_bytes()
                require(receipt['complete'] and receipt['passed'] and receipt['status'] == 200
                        and receipt['bodySha256'] == digest(raw) and len(raw) == receipt['bodyBytes'], case)
                body = json.loads(raw)
                require(body['graphCount'] == 64 and bodies.setdefault(case, body) == body, case)
                require(math.isfinite(row['requestMs']) and row['requestMs'] > 0, case)
                samples.append(dict(order=order, arm=name, stage=stage, sequence=i, case=case,
                                    worker=row['worker'], startNs=row['startNs'], endNs=row['endNs'],
                                    requestMs=row['requestMs'], bodySha256=digest(raw)))
    return samples, resources


def render(samples, resources):
    arms = {(order, arm) for order in ('AB', 'BA') for arm in ('base', 'candidate')}
    usage = {(row['order'], row['arm']): row for row in resources}
    require(len(resources) == len(arms) and usage.keys() == arms, 'missing or duplicate arm')
    require(len({(r['manifest'], r['catalog']) for r in resources}) == 1, 'fixture changed')
    for arm in ('base', 'candidate'):
        require(usage['AB', arm]['binary'] == usage['BA', arm]['binary'], 'binary changed')
    slots = {(order, arm, stage, i) for order, arm in arms for stage, rounds in SCHEDULE.items()
             for i in range(len(MIX) * rounds)}
    hashes = {}
    for row in samples:
        slot = (row['order'], row['arm'], row['stage'], int(row['sequence']))
        require(slot in slots, 'duplicate or unexpected sample')
        slots.remove(slot)
        case = MIX[slot[-1] % len(MIX)]
        ms = float(row['requestMs'])
        require(row['case'] == case and 0 < ms < math.inf, case)
        require(0 <= int(row['worker']) < 4 and 0 <= int(row['startNs']) < int(row['endNs']), case)
        require(hashes.setdefault(case, row['bodySha256']) == row['bodySha256'], case)
    require(not slots, 'missing sample')
    lines = ['# Mixed real64 pilots', '', 'Each [pilot](../protocol.md) has 20 pressure samples per case and arm. '
             'All times below are milliseconds unless marked otherwise. Δ is candidate minus base. '
             'Ranges show the minimum and maximum. Compare the two orders separately.', '']
    for order in ('AB', 'BA'):
        lines.extend([f'## {order}', '', '| Case | Base p50 | Candidate p50 | Δ | Base p95 | Candidate p95 | Δ | Base range | Candidate range |',
                      '|---|---:|---:|---:|---:|---:|---:|---:|---:|'])
        by_arm = {}
        overlap = []
        for arm in ('base', 'candidate'):
            rows = [r for r in samples if r['order'] == order and r['arm'] == arm and r['stage'] == 'pressure']
            require(len(rows) == 160 and len({r['worker'] for r in rows}) == 4, arm)
            # startNs precedes HTTP dispatch, endNs follows validation. Count
            # intersection of client cycles, never claim server-side simultaneity.
            heavy = [r for r in rows if r['case'] in HEAVY]
            controls = [r for r in rows if not r['case'].startswith('mixed-')]
            concurrent = sum(any(h['worker'] != c['worker'] and int(h['startNs']) < int(c['endNs'])
                                 and int(c['startNs']) < int(h['endNs']) for h in heavy) for c in controls)
            require(concurrent > 0, 'missing cross-class overlap')
            overlap.append(f"{arm} {concurrent}/{len(controls)}")
            by_arm[arm] = {c: sorted(float(r['requestMs']) for r in rows if r['case'] == c) for c in MIX}
        for case in MIX:
            a, b = (by_arm[arm][case] for arm in ('base', 'candidate'))
            require(len(a) == len(b) == 20, case)
            lines.append(f'| {case} | {a[9]:.3f} | {b[9]:.3f} | {b[9]-a[9]:+.3f} | '
                         f'{a[18]:.3f} | {b[18]:.3f} | {b[18]-a[18]:+.3f} | '
                         f'{a[0]:.3f}–{a[-1]:.3f} | {b[0]:.3f}–{b[-1]:.3f} |')
        lines.extend(['', 'Control request cycles overlapping a fanout or skew cycle on a different worker '
                      f'({", ".join(overlap)}). Intervals include validation.', '',
                      '| Boundary | Base | Candidate | Δ | Relative | Within +5% |', '|---|---:|---:|---:|---:|---|'])
        for key, label in [('readyMs','Load to registry'), ('loadCpuS','Load CPU (s)'), ('loadRssBytes','Load peak RSS (MiB)'),
                           ('pressureMs','Pressure wall'), ('pressureCpuS','Pressure CPU (s)'),
                           ('queryCpuS','Query lifetime CPU (s)'), ('queryRssBytes','Query lifetime peak RSS (MiB)')]:
            a, b = [float(usage[order, arm][key]) / (2**20 if key.endswith('Bytes') else 1)
                    for arm in ('base', 'candidate')]
            require(0 < a < math.inf and 0 < b < math.inf, key)
            verdict = '—' if key.endswith('Ms') else ('yes' if b <= 1.05*a else 'no')
            lines.append(f'| {label} | {a:.3f} | {b:.3f} | {b-a:+.3f} | {(b/a-1)*100:+.2f}% | {verdict} |')
        lines.append('')
    return '\n'.join(lines)


def export(ab, ba, output):
    samples, resources, reports, bodies = [], [], {}, {}
    for directory, order in [(ab, 'AB'), (ba, 'BA')]:
        rows, usage = audit(directory, order, reports, bodies)
        samples.extend(rows)
        resources.extend(usage)
    summary = render(samples, resources)
    output.mkdir()
    table(output / 'samples.tsv', samples)
    table(output / 'resources.tsv', resources)
    (output / 'results.md').write_text(summary)


if __name__ == '__main__':
    if len(sys.argv) == 1:
        def read(name):
            with (ROOT / 'pilot' / name).open() as stream:
                return list(csv.DictReader(stream, delimiter='\t'))
        print(render(read('samples.tsv'), read('resources.tsv')), end='')
    else:
        export(*map(Path, sys.argv[1:]))
