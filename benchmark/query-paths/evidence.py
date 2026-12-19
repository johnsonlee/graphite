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


def verify_interval(row):
    start, end = int(row['startNs']), int(row['endNs'])
    ms = float(row['requestMs'])
    require(0 <= start < end and math.isfinite(ms) and 0 < ms <= (end - start) / 1_000_000,
            f"{row['case']} request outside client interval")


def verify_sample(row, record, receipt):
    require(row == record, f"{row['case']} report and record differ")
    require(row['requestMs'] == receipt['requestMs'], f"{row['case']} receipt duration differs")
    verify_interval(row)


# wait4 reports user and system time to microsecond precision.
CPU_EPSILON = 2e-6


def cpu(snapshot):
    parts = [snapshot[k] for k in ('userSeconds', 'systemSeconds')]
    require(all(math.isfinite(v) and v >= 0 for v in parts), 'invalid process CPU')
    return sum(parts)


def verify_lifetime(total, snapshots):
    require(math.isclose(cpu(total), total['cpuSeconds'], rel_tol=0, abs_tol=CPU_EPSILON),
            'lifetime CPU differs from user plus system')
    previous = 0
    for point in snapshots:
        observed = cpu(point)
        require(point['pid'] == snapshots[0]['pid'] and previous <= observed <= total['cpuSeconds'] + CPU_EPSILON,
                'inconsistent process CPU snapshots')
        require(0 < point['residentBytes'] <= total['kernelPeakRssBytes'], 'RSS outside lifetime peak')
        previous = observed


def verify_pressure(wall, seconds, lifetime, samples):
    start = min(int(r['startNs']) for r in samples)
    end = max(int(r['endNs']) for r in samples)
    require(math.isfinite(wall) and wall >= (end - start) / 1_000_000 > 0,
            'pressure shorter than client interval')
    require(math.isfinite(lifetime) and 0 <= seconds <= lifetime + CPU_EPSILON,
            'pressure CPU exceeds lifetime')


def verify_resources(directory, arm):
    loading = arm['loading']
    require(arm == load(directory / 'arm.json'), 'report differs from raw arm')
    require(loading == load(directory / 'loading.json'), 'loading differs from raw load')
    ready = load(directory / 'load-only/ready.json')
    require(ready['resources'] == loading['ready'] and
            load(directory / 'query/ready.json')['resources'] == arm['queryReady'], 'readiness mismatch')
    verify_lifetime(loading['lifetime'], [loading['ready']])
    pressure = arm['pressure']
    verify_lifetime(arm['queryLifecycle'], [arm['queryReady'], arm['afterFirstUse'],
                                          pressure['before'], pressure['after'], arm['queryEnd']])
    require(math.isclose(cpu(pressure['after']) - cpu(pressure['before']), pressure['cpuSeconds'],
                         rel_tol=0, abs_tol=CPU_EPSILON), 'pressure CPU differs from snapshots')
    verify_pressure(pressure['wallMs'], pressure['cpuSeconds'], arm['queryLifecycle']['cpuSeconds'],
                    [r for r in arm['samples'] if r['stage'] == 'pressure'])
    return ready['wallMs']


def inventory():
    expected = [dict(id=case, query=CAT['cases'][case]['query'], sha256=CAT['cases'][case]['sha256'])
                for case in MIX]
    pairs = [[q['id'], q['query']] for q in expected]
    require(all(digest(q['query'].encode()) == q['sha256'] for q in expected), 'invalid catalog case')
    return expected, digest(json.dumps(pairs, separators=(',', ':'), ensure_ascii=False).encode())


def verify_inputs(directory, report, reports):
    queries, sha = inventory()
    require(load(directory / 'queries.json') == queries, 'request inventory differs from catalog')
    require(report['catalogSha256'] == sha, 'wrong query inventory digest')
    sources = sorted(report['sourceInputs'], key=lambda row: row['graphId'])
    require([row['graphId'] for row in sources] == sorted(CAT['graphs']), 'wrong fixture')
    require(reports.setdefault('sources', sources) == sources, 'source inputs changed between pairs')

    # Workload IDs describe the inputs and can survive a change to storage.
    seal = load(directory / 'fixture-seal.json')
    graphs = set(CAT['graphs'])
    require({f['graph'] for f in seal} == graphs, 'fixture file coverage')
    files = {}
    for entry in seal:
        key = entry['graph'], Path(entry['path']).name
        require(key not in files, 'duplicate sealed file')
        files[key] = entry['bytes'], entry['sha256']
    require(reports.setdefault('files', files) == files, 'sealed files changed between pairs')
    for name in ('graph.manifest', 'graph.nodedata', 'forward.graph', 'graph.labels'):
        require(all((graph, name) in files for graph in graphs), f'incomplete seal for {name}')
    parallel = {graph for graph, name in files if name == 'graph.parallel'}
    require(not parallel or parallel == graphs, 'partial graph.parallel coverage')
    facts = load((ROOT if parallel else ROOT / 'pilot') / 'oracle.json')

    def counts(key, field):
        return [{'graph': g, field: v, '$metadata': {'graphIds': [g]}}
                for g, v in sorted(facts[key].items())]

    return {'mixed-fanout': counts('fanout', 'fanout'), 'mixed-deep': counts('deep', 'paths'),
            'mixed-skew': [{'target': target, 'calls': n, '$metadata': {'graphIds': ids}}
                           for target, (n, ids) in facts['skew']]}


def verify_rows(case, rows, oracle):
    # JSON distinguishes integral counts from booleans and floating-point values.
    if case in oracle:
        require(json.dumps(rows, sort_keys=True) == json.dumps(oracle[case], sort_keys=True),
                f'{case} storage oracle mismatch')


def audit(directory, order, reports, bodies):
    report = load(directory / 'report.json')
    require(report['complete'] and report['comparable'] and not report['errors'], 'incomplete pair')
    require(report['workload'] == 'mixed' and report['mode'] == 'pilot'
            and report['order'].upper() == order, 'wrong protocol')
    require(report['protocol']['concurrency'] == 4, 'wrong concurrency')
    oracle = verify_inputs(directory, report, reports)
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
                              readyMs=verify_resources(directory / name, arm),
                              loadCpuS=load_only['cpuSeconds'], loadRssBytes=load_only['kernelPeakRssBytes'],
                              pressureMs=arm['pressure']['wallMs'], pressureCpuS=arm['pressure']['cpuSeconds'],
                              queryCpuS=query['cpuSeconds'], queryRssBytes=query['kernelPeakRssBytes']))
        require(len(arm['samples']) == sum(SCHEDULE.values()) * len(MIX), 'incomplete arm')
        verify_schedule(arm['samples'])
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
                verify_rows(case, body['rows'], oracle)
                verify_sample(row, load(prefix.with_suffix('.record.json')), receipt)
                samples.append(dict(order=order, arm=name, stage=stage, sequence=i, case=case,
                                    worker=row['worker'], startNs=row['startNs'], endNs=row['endNs'],
                                    requestMs=row['requestMs'], bodySha256=digest(raw)))
    return samples, resources


def verify_schedule(rows):
    """The next stage starts after all workers finish the preceding one."""
    prior_end = 0
    for stage in SCHEDULE:
        busy_until = {}
        stage_rows = (r for r in rows if r['stage'] == stage)
        for row in sorted(stage_rows, key=lambda r: int(r['sequence'])):
            worker = str(row['worker'])
            require(worker in ('0', '1', '2', '3'), 'invalid worker')
            # Other workers may start in any order after claiming a sequence.
            require(int(row['startNs']) >= busy_until.get(worker, prior_end),
                    f"{stage} worker {worker} overlaps an earlier request or stage")
            busy_until[worker] = int(row['endNs'])
        require(busy_until, f'missing {stage} samples')
        if stage == 'pressure':
            require(len(busy_until) == 4, 'pressure worker coverage')
        prior_end = max(busy_until.values())


def render(samples, resources):
    arms = {(order, arm) for order in ('AB', 'BA') for arm in ('base', 'candidate')}
    usage = {(row['order'], row['arm']): row for row in resources}
    require(len(resources) == len(arms) and usage.keys() == arms, 'missing or duplicate arm')
    require(len({(r['manifest'], r['catalog']) for r in resources}) == 1, 'fixture changed')
    require(usage['AB', 'base']['catalog'] == inventory()[1], 'wrong query inventory digest')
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
        require(row['case'] == case, case)
        verify_interval(row)
        require(hashes.setdefault(case, row['bodySha256']) == row['bodySha256'], case)
    require(not slots, 'missing sample')
    for key, data in usage.items():
        arm_rows = [r for r in samples if (r['order'], r['arm']) == key]
        verify_schedule(arm_rows)
        rows = [r for r in arm_rows if r['stage'] == 'pressure']
        verify_pressure(float(data['pressureMs']), float(data['pressureCpuS']), float(data['queryCpuS']), rows)
        for field in ('readyMs', 'loadCpuS', 'loadRssBytes', 'queryCpuS', 'queryRssBytes'):
            require(0 < float(data[field]) < math.inf, field)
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
            require(len(rows) == 160, arm)
            # startNs precedes HTTP dispatch, endNs follows validation. Count
            # intersection of client cycles, never claim server-side simultaneity.
            heavy = [r for r in rows if r['case'] in HEAVY]
            controls = [r for r in rows if not r['case'].startswith('mixed-')]
            concurrent = sum(any(int(h['worker']) != int(c['worker']) and int(h['startNs']) < int(c['endNs'])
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
