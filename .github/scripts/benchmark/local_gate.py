"""Recompute the local real64 gate from all requests, independently of report verdicts."""
import argparse
import gzip
import hashlib
import json
import math
from pathlib import Path
import re
import subprocess
import sys

import local_pins

# Public real64 provenance and ordered (id, query) pairs from the reviewed Rust
# controller. A change to the corpus, catalog or protocol needs a policy review.
SOURCES = '9011cfbc92a8840398a144dddbf50997692ad0ffd7faa1561daa02be26bcd7e3'
CATALOG = '002b58d82fcfee92ed82b122599d1f9da69850aed64df0be328b1fd34e487974'
COMPLEX_CATALOG = 'a329bd30cc37deb134481c39cfb22c82a3dd8d4d344581a33bac874a4e66fb81'
COMPLEX_PROTOCOL = '0c2e63ddd989214d7fc59f89a6b5d6f3352935a1697c10c2104c5252b60b3c2f'
PROTOCOL = '12cdb022aea5120efc2edf7210a7fc7e0470393f4eb731d529ab8f4bc2760900'
ROLES = {'M': 'main', 'S': 'stable', 'H': 'head'}
SCHEDULE = [[i, ROLES[role]] for i, block in enumerate(('MSH', 'HSM', 'SHM', 'MHS', 'HMS', 'SMH'))
            for role in block]
WALL = {'loading.wallMs', 'throughFirstUse.wallMs', 'pressure.wallMs'}
RESOURCES = {'loading.ready.cpuSeconds', 'loading.lifetime.cpuSeconds', 'loading.lifetime.peakRssBytes',
             'first-use.cpuSeconds', 'warmup.cpuSeconds', 'pressure.cpuSeconds',
             'query.lifetime.cpuSeconds', 'query.lifetime.peakRssBytes'}
MAX_BYTES = 8 * 1024 * 1024


def require(condition, message):
    if not condition:
        raise ValueError(message)


def digest(value):
    raw = json.dumps(value, separators=(',', ':'), ensure_ascii=False, sort_keys=True)
    return hashlib.sha256(raw.encode()).hexdigest()


def check_sha(value):
    require(re.fullmatch('[a-f0-9]{64}', value) and value != '0' * 64, 'Invalid SHA-256')


def unique(pairs):
    result = dict(pairs)
    require(len(result) == len(pairs), 'Duplicate JSON key')
    return result


def read_evidence(path):
    require(path.stat().st_size <= MAX_BYTES, 'Oversized evidence')
    with gzip.open(path, 'rb') as file:
        data = file.read(2 * MAX_BYTES + 1)
    require(len(data) <= 2 * MAX_BYTES, 'Oversized expanded evidence')
    return json.loads(data, object_pairs_hook=unique)


def positive(value):
    return type(value) in (int, float) and math.isfinite(value) and 0 < value < 2**63


def summarize(arm, cases):
    """Replay the local controller’s staged requests in full."""
    metrics = arm['resources'].copy()
    require(metrics.keys() == WALL | RESOURCES and all(map(positive, metrics.values())),
            'Missing or invalid per-operation wall time, CPU or peak RSS')
    samples = arm['samples']
    count = len(cases)
    offset = 0
    stock = arm['protocolSha256'] == COMPLEX_PROTOCOL
    isolated = []
    for stage, repeats in [('first-use', 1), ('warmup', 2), ('pressure', 100 if stock else 20), ('isolated', 40)]:
        # Pressure repeats the catalog. Isolated repeats each qualifying case in turn.
        tasks = ([i for i in isolated for _ in range(repeats)] if stage == 'isolated'
                 else list(range(count)) * repeats)
        rows = samples[offset:offset + len(tasks)]
        offset += len(tasks)
        require(len(rows) == len(tasks), f'Incomplete {stage}')
        values = [[] for _ in cases]
        seen = set()
        for label, seq, case, ms, end_ns in rows:
            require(label == stage and type(seq) is int and 0 <= seq < len(tasks)
                    and seq not in seen and type(case) is int and tasks[seq] == case
                    and positive(ms) and ms <= 70000 and type(end_ns) is int
                    and ms * 1e6 <= end_ns < 2**63, f'Invalid {stage} request')
            seen.add(seq)
            values[case].append(ms)
        if stage == 'first-use':
            require(metrics['throughFirstUse.wallMs'] == max(row[4] for row in rows) / 1e6,
                    'Through-first-use boundary differs from request records')
        for i, times in enumerate(values):
            if not times or stage == 'warmup':
                continue
            key = f'{stage}.{cases[i][0]}'
            if stage == 'first-use':
                metrics[key + '.requestMs'] = times[0]
                continue
            times.sort()
            for p in (50, 95):
                metrics[f'{key}.p{p}Ms'] = times[(len(times) * p - 1) // 100]
            if not stock and stage == 'pressure' and metrics[key + '.p50Ms'] < 100:
                isolated.append(i)
    require(len(samples) == offset, 'Unexpected extra requests')
    return metrics


def validate(data, pins, trees, protocol=PROTOCOL, workload='regression'):
    plan = data['plan']
    observed = {k: pins[k] for k in ('head', 'main', 'stable', 'tag')}
    require(plan['pins'] == pins and data['observedRefs'] == dict(observed, changed=False)
            and data['observedRefs']['changed'] is False, 'Wrong or stale head, main, stable or merge')
    require(plan['formal'] is True and plan['diagnostic'] is False and plan['schedule'] == SCHEDULE
            and len(data['arms']) == len(SCHEDULE), 'Require all six fresh formal blocks')
    settings = plan['settings']
    cases = data['cases']
    count, catalog = {'regression': (73, CATALOG), 'complex': (6, COMPLEX_CATALOG)}[workload]
    require(settings['workload'] == workload and len(cases) == count
            and digest(cases) == settings['catalogSha256'] == catalog
            and digest(settings['sourceInputs']) == SOURCES, f'Expected the full real64 {workload} workload')
    for key in ('environmentSha256', 'conditionsSha256', 'controllerSha256', 'manifestSha256'):
        check_sha(settings[key])
    for key in ('identity', 'oracleSha256'):
        check_sha(data[key])
    blocks = {role: [] for role in ROLES.values()}
    require(plan['products'].keys() == blocks.keys(), 'Expected exactly main, stable and head')
    for role, product in plan['products'].items():
        require(product['tree'] == trees[role] and product['blocks'] == [], 'Wrong product tree or cached blocks')
        check_sha(product['sha256'])
    sessions = set()
    for (block, role), arm in zip(SCHEDULE, data['arms'], strict=True):
        require(type(arm['block']) is int and arm['block'] == block and arm['role'] == role
                and arm['binarySha256'] == plan['products'][role]['sha256']
                and arm['protocolSha256'] == protocol and arm['identity'] == data['identity']
                and arm['oracleSha256'] == data['oracleSha256'], f'Inconsistent block {block} {role}')
        metrics = summarize(arm, cases)
        # Identical request clocks across processes indicate replayed evidence.
        clocks = tuple(sample[4] for sample in arm['samples'])
        require(clocks not in sessions, 'Reused measurement arm')
        sessions.add(clocks)
        blocks[role].append(metrics)
    return blocks


def latency_limit(ms):
    return ms + max(100, ms * 0.05)


def timing_verdict(key, reference, before, after):
    # Historical CI intervals (9273333a7) never establish local performance acceptance.
    # A cheap case takes its engine tail from the separate isolated p95 row.
    if key in {'loading.wallMs', 'pressure.wallMs'}:
        rule, limits = 'wall', before
    elif key.startswith('pressure.') and key.endswith('.p95Ms') and all(
            key.replace('pressure.', 'isolated.', 1) in b for b in reference) and max(
            b[key.removesuffix('.p95Ms') + '.p50Ms'] for b in reference) < 50:
        peak = max(before)
        rule, limits = 'collision', [max(2 * peak, peak + 250)] * len(before)
    else:
        rule, limits = 'query', [latency_limit(ms) for ms in before]
    if max(after) <= min(limits) or (rule == 'wall' and after == before):
        status = 'within-limit'
    elif min(after) > max(limits):
        status = 'regression'
    else:
        status = 'indeterminate'
    return dict(status=status, rule=rule, passLimitMs=min(limits), failLimitMs=max(limits),
                pairedPassed=[h <= limit for h, limit in zip(after, limits, strict=True)])


def compare(blocks):
    for role in ('main', 'stable'):
        arms = blocks[role] + blocks['head']
        keys = set().union(*arms)
        same_work = all(row.keys() == keys for row in arms)
        for key in sorted(keys):
            before = [b.get(key) for b in blocks[role]]
            after = [b.get(key) for b in blocks['head']]
            complete = None not in before and None not in after
            require(complete or key.startswith('isolated.'), f'Missing required metric {key}')
            # Only the query process includes the extra isolated work.
            if not complete or (not same_work and key.startswith('query.lifetime.')):
                yield dict(reference=role, metric=key, comparable=False, status='incomparable',
                           baseline=before, head=after, reason='different isolated samples')
                continue
            paired = [h - b for b, h in zip(before, after, strict=True)]
            base = math.fsum(before) / len(before)
            head = math.fsum(after) / len(after)
            if key in RESOURCES:
                status = 'regression' if head > 1.05 * base else 'within-limit'
                verdict = dict(status=status, rule='resource', limit=1.05 * base,
                               over5PercentByPair=[h > 1.05 * b for b, h in zip(before, after, strict=True)])
            else:
                verdict = timing_verdict(key, blocks[role], before, after)
            yield dict(reference=role, metric=key, comparable=True, baseline=base, head=head, delta=head - base,
                       baselineBlocks=before, headBlocks=after, percent=100 * (head - base) / base,
                       paired=paired, minimum=min(paired),
                       maximum=max(paired), baselineRange=[min(before), max(before)],
                       headRange=[min(after), max(after)], **verdict)


def compare_pair(data, pins, trees):
    require(set(data) == {'manifest', 'regression', 'complex'}, 'Require the complete query pair')
    manifest = data['manifest']
    require(set(manifest) == {'regression', 'complex'} and manifest['regression']['run'] != manifest['complex']['run'],
            'Require two distinct runs')
    shared = None
    for workload, protocol in [('regression', PROTOCOL),
                               ('complex', COMPLEX_PROTOCOL)]:
        entry = manifest[workload]
        check_sha(entry['seal'])
        require(re.fullmatch('run-[A-Za-z0-9-]+', entry['run']), 'Invalid sealed run name')
        component = data[workload]
        check_sha(component['fixtureSha256'])
        plan = component['plan']
        require(plan['querySession'] == manifest['regression']['run'], 'Different query session')
        settings = {k: v for k, v in plan['settings'].items() if k not in ('workload', 'catalogSha256')}
        inputs = (dict(plan, settings=settings), component['fixtureSha256'])
        require(shared is None or shared == inputs, 'Different plans or graph inputs')
        shared = inputs
        for row in compare(validate(component, pins, trees, protocol, workload)):
            yield dict(workload=workload, **row)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('evidence', type=Path)
    parser.add_argument('--head')
    parser.add_argument('--output', type=Path)
    parser.add_argument('--github-output', type=Path)
    args = parser.parse_args()
    data = read_evidence(args.evidence)
    head = args.head or subprocess.check_output(['git', 'rev-parse', 'HEAD'], text=True).strip()
    pins, trees = local_pins.resolve(head)
    rows = list(compare_pair(data, pins, trees))
    unavailable = [row for row in rows if not row['comparable']]
    failed = [row for row in rows if row['status'] == 'regression']
    uncertain = [row for row in rows if row['status'] == 'indeterminate']
    if args.output:
        report = dict(pins=pins, performanceAcceptance=False, comparisons=rows,
                      indeterminate=[dict(workload=r['workload'], reference=r['reference'], metric=r['metric'])
                                     for r in uncertain])
        args.output.write_text(json.dumps(report, allow_nan=False, indent=2) + '\n')
    print(f"Local real64 on {head} against main {pins['main']} and stable {pins['stable']}")
    for title, group in [('Regressions', failed), ('Indeterminate', uncertain)]:
        if group:
            print(title)
        for row in group:
            print('{workload} {reference} {metric} ({rule}) {baseline:.9g} -> {head:.9g} ({delta:+.9g}, {percent:+.4f}%) '
                  'ranges {baselineRange} -> {headRange}'.format(**row))
    for row in unavailable:
        print('{workload} {reference} {metric} incomparable ({reason}) {baseline} -> {head}'.format(**row))
    print(f'{len(rows)} comparisons, {len(failed)} regressions, {len(uncertain)} indeterminate, '
          f'{len(unavailable)} incomparable. Review timings separately before performance acceptance.')
    if args.github_output and uncertain:
        print(f'::warning::{len(uncertain)} local timing comparisons are indeterminate. '
              'See comparisons.json for the separate results against main and stable.')
    require(not failed and not unavailable,
            f'{len(failed)} regressions and {len(unavailable)} incomparable metrics in {len(rows)} comparisons')
    if args.github_output:
        fingerprint = local_pins.fingerprint(pins['main'], pins['stable'], pins['tag'])
        with args.github_output.open('a') as out:
            print(f'refs={fingerprint}', file=out)


if __name__ == '__main__':
    try:
        main()
    except (ValueError, KeyError, TypeError, OverflowError, EOFError, OSError, subprocess.SubprocessError) as error:
        sys.exit(f'Local benchmark gate failed: {error}')
