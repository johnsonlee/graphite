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
PROTOCOL = 'f828c4f056bec4ea757cb5666a00d2492c4f40c2c23a98d4e220d850996abb59'
# Before #301 lands, the trusted main controller still selects cases at 100 ms.
OLD_CONTROLLER = 'a348de03c842d3aad61e89ab373bde93be33898a'
OLD_PROTOCOL = '12cdb022aea5120efc2edf7210a7fc7e0470393f4eb731d529ab8f4bc2760900'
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
    adaptive = arm['protocolSha256'] == OLD_PROTOCOL
    isolated = [] if adaptive else list(range(count))
    for stage, repeats in [('first-use', 1), ('warmup', 2), ('pressure', 20), ('isolated', 40)]:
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
            if adaptive and stage == 'pressure' and metrics[key + '.p50Ms'] < 100:
                isolated.append(i)
    require(len(samples) == offset, 'Unexpected extra requests')
    return metrics


def validate(data, pins, trees, protocol=PROTOCOL):
    plan = data['plan']
    observed = {k: pins[k] for k in ('head', 'main', 'stable', 'tag')}
    require(plan['pins'] == pins and data['observedRefs'] == dict(observed, changed=False)
            and data['observedRefs']['changed'] is False, 'Wrong or stale head, main, stable or merge')
    require(plan['formal'] is True and plan['schedule'] == SCHEDULE
            and len(data['arms']) == len(SCHEDULE), 'Require all six fresh formal blocks')
    settings = plan['settings']
    cases = data['cases']
    require(settings['workload'] == 'regression' and len(cases) == 73
            and digest(cases) == settings['catalogSha256'] == CATALOG
            and digest(settings['sourceInputs']) == SOURCES, 'Expected the full real64 regression workload')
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
    # Restore the pressure gate's interval and collision rules (9273333a7).
    # A cheap case takes its engine tail from the separate isolated p95 row.
    if key in {'loading.wallMs', 'pressure.wallMs'}:
        rule, limits = 'wall', before
    elif key.startswith('pressure.') and key.endswith('.p95Ms') and max(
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
    keys = blocks['head'][0].keys()
    require(all(row.keys() == keys for group in blocks.values() for row in group),
            'Incomparable isolated samples and process lifetime')
    for role in ('main', 'stable'):
        for key in sorted(keys):
            before = [b[key] for b in blocks[role]]
            after = [b[key] for b in blocks['head']]
            paired = [h - b for b, h in zip(before, after, strict=True)]
            base = math.fsum(before) / len(before)
            head = math.fsum(after) / len(after)
            if key in RESOURCES:
                status = 'regression' if head > 1.05 * base else 'within-limit'
                verdict = dict(status=status, rule='resource', limit=1.05 * base)
            else:
                verdict = timing_verdict(key, blocks[role], before, after)
            yield dict(reference=role, metric=key, baseline=base, head=head, delta=head - base,
                       percent=100 * (head - base) / base, paired=paired, minimum=min(paired),
                       maximum=max(paired), baselineRange=[min(before), max(before)],
                       headRange=[min(after), max(after)], **verdict)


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
    controller = subprocess.check_output(
        ['git', 'rev-parse', '--verify', pins['main'] + ':benchmark/src/local_query.rs'], text=True).strip()
    protocol = OLD_PROTOCOL if controller == OLD_CONTROLLER else PROTOCOL
    rows = list(compare(validate(data, pins, trees, protocol)))
    failed = [row for row in rows if row['status'] == 'regression']
    uncertain = [row for row in rows if row['status'] == 'indeterminate']
    if args.output:
        report = dict(pins=pins, comparisons=rows,
                      indeterminate=[dict(reference=r['reference'], metric=r['metric']) for r in uncertain])
        args.output.write_text(json.dumps(report, allow_nan=False, indent=2) + '\n')
    print(f"Local real64 on {head} against main {pins['main']} and stable {pins['stable']}")
    for title, group in [('Regressions', failed), ('Indeterminate', uncertain)]:
        if group:
            print(title)
        for row in group:
            print('{reference} {metric} ({rule}) {baseline:.9g} -> {head:.9g} ({delta:+.9g}, {percent:+.4f}%) '
                  'ranges {baselineRange} -> {headRange}'.format(**row))
    print(f'{len(rows)} comparisons, {len(failed)} regressions, {len(uncertain)} indeterminate.')
    if args.github_output and uncertain:
        print(f'::warning::{len(uncertain)} local timing comparisons are indeterminate. '
              'See comparisons.json for the separate results against main and stable.')
    require(not failed, f'{len(failed)} of {len(rows)} local comparisons regressed')
    if args.github_output:
        fingerprint = local_pins.fingerprint(pins['main'], pins['stable'], pins['tag'])
        with args.github_output.open('a') as out:
            print(f'refs={fingerprint}', file=out)


if __name__ == '__main__':
    try:
        main()
    except (ValueError, KeyError, TypeError, OverflowError, EOFError, OSError, subprocess.SubprocessError) as error:
        sys.exit(f'Local benchmark gate failed: {error}')
