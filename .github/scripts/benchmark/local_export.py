"""Export both verified components of a formal query pair without host data."""

import argparse
import gzip
import hashlib
import json
import math
from pathlib import Path
import re
import subprocess


ROLES = {'M': 'main', 'S': 'stable', 'H': 'head'}
ORDERS = ('MSH', 'HSM', 'SHM', 'MHS', 'HMS', 'SMH')
SCHEDULE = [[block, ROLES[letter]] for block, order in enumerate(ORDERS) for letter in order]
PROTOCOL = {
    'graphs': 64, 'cases': 73, 'concurrency': 4, 'firstUsePerCase': 1,
    'warmupPerCase': 2, 'pressurePerCase': 20, 'isolatedPerCase': 40,
    'isolatedThresholdMs': 100, 'serverTimeoutMs': 60000, 'clientTimeoutMs': 70000,
}


def require(valid, message):
    if not valid:
        raise ValueError(message)


def read(path):
    return json.loads(path.read_bytes())


def encode(value):
    # Rust's serde_json preserves insertion order when hashing the controller's Values.
    return json.dumps(value, ensure_ascii=False, separators=(',', ':'), allow_nan=False).encode()


def digest(value):
    return hashlib.sha256(encode(value)).hexdigest()


def validate_plan(plan, report, pins):
    require(set(plan) == {'pins', 'formal', 'schedule', 'products', 'settings', 'performanceAcceptance',
                          'diagnostic', 'querySession'}
            and plan['schedule'] == SCHEDULE, 'expected all six interleaved blocks')
    for doc in (plan, report):
        require(doc['formal'] is True and doc['diagnostic'] is False and doc['performanceAcceptance'] is False
                and doc['pins'] == pins and set(doc['products']) == set(ROLES.values()), 'invalid formal run')
    require(set(pins) == {'head', 'candidate', 'mergeBase', 'main', 'stable', 'tree', 'tag'}
            and all(re.fullmatch('[a-f0-9]{40}', pins[k]) for k in pins if k != 'tag')
            and pins['tree'] == plan['products']['head']['tree'], 'missing or inconsistent pins')
    observed = report.get('observedRefs', {})
    require(observed.get('changed') is False and observed == {
        'changed': False, **{k: pins[k] for k in ('head', 'main', 'stable', 'tag')}
    }, 'unavailable or stale references')
    comparisons = report['comparisons']
    require(set(comparisons) == {'main', 'stable'} and all(
        row['paired'] is True and row['metrics'] for row in comparisons.values()
    ), 'incomplete formal comparisons')
    for role in ROLES.values():
        product = report['products'][role]
        require(plan['products'][role] == {'tree': product['tree'], 'sha256': product['sha256'], 'blocks': []}
                and len(product['blocks']) == len(ORDERS)
                and re.fullmatch('[a-f0-9]{40}', product['tree'])
                and re.fullmatch('[a-f0-9]{64}', product['sha256']), f'incomplete product {role}')
    settings = plan['settings']
    require(set(settings) == {'environment', 'conditions', 'workload', 'controllerSha256',
                              'manifestSha256', 'catalogSha256', 'sourceInputs', 'aggregate', 'resources', 'cache'}
            and settings['workload'] in ('regression', 'complex') and settings['environment']
            and settings['conditions'].strip()
            and all(re.fullmatch('[a-f0-9]{64}', settings[k]) for k in ('manifestSha256', 'controllerSha256')),
            'invalid measurement settings')
    sources = settings['sourceInputs']
    require(len(sources) == 64, 'expected 64 graphs')
    for i, source in enumerate(sources):
        corpus = ('android', 'tika', 'hive', 'kotlin-compiler')[i // 16]
        require(set(source) == {'classCount', 'corpus', 'graphId', 'shard', 'shardBytecodeSha256', 'sourceJarSha256'}
                and source['graphId'] == f'fixture-{corpus}-{i % 16:02}' and source['corpus'] == corpus
                and int(source['shard']) == i % 16 and int(source['classCount']) > 0
                and all(re.fullmatch('[a-f0-9]{64}', source[k]) for k in ('sourceJarSha256', 'shardBytecodeSha256')),
                'expected fixed real64 sources')
    return sorted(source['graphId'] for source in sources)


def samples(rows, cases, ids, threshold, protocol):
    # Within a stage workers append in completion order, independent of sequence.
    results = []
    hashes = [hashlib.sha256(query.encode()).hexdigest() for _, query in cases]
    pressure = [[] for _ in cases]
    for stage, repeats in [('first-use', 1), ('warmup', 2), ('pressure', protocol['pressurePerCase']),
                           ('isolated', protocol['isolatedPerCase'])]:
        tasks = list(range(len(cases))) * repeats
        if stage == 'isolated':
            tasks = [i for i, times in enumerate(pressure)
                     if sorted(times)[9] < threshold for _ in range(repeats)]
        seen = set()
        start = len(results)
        for row in rows[start:start + len(tasks)]:
            seq = row['sequence']
            require(type(seq) is int and 0 <= seq < len(tasks) and seq not in seen,
                    f'unexpected {stage} sequence')
            seen.add(seq)
            i = tasks[seq]
            require(row['stage'] == stage and row['passed'] is True and row['error'] is None
                    and type(row['caseIndex']) is int and row['caseIndex'] == i and row['case'] == cases[i][0]
                    and row['querySha256'] == hashes[i] and row['graphIds'] == ids
                    and type(row['worker']) is int and row['worker'] in range(1 if stage == 'isolated' else 4),
                    f'invalid {stage} request {seq}')
            ms = row['requestMs']
            require(type(ms) in (float, int) and math.isfinite(ms) and 0 <= ms <= row['validatedRequestMs']
                    and type(row['endNs']) is int and row['endNs'] >= row['startNs'] >= 0,
                    f'invalid {stage} timing {seq}')
            if stage == 'pressure':
                pressure[i].append(ms)
            results.append([stage, seq, i, ms, row['endNs']])
        require(len(seen) == len(tasks), f'incomplete {stage}')
    require(len(results) == len(rows), 'unexpected extra samples')
    return results


def resources(arm, ready, records):
    def cpu(snapshot):
        return snapshot['userSeconds'] + snapshot['systemSeconds']

    load = arm['loading']
    pressure = arm['pressure']
    require(ready['resources'] == load['ready'], 'mismatched load-only readiness')
    metrics = {
        'loading.wallMs': ready['wallMs'],
        'loading.ready.cpuSeconds': cpu(load['ready']),
        'throughFirstUse.wallMs': max(row[4] for row in records if row[0] == 'first-use') / 1e6,
        'first-use.cpuSeconds': cpu(arm['afterFirstUse']) - cpu(arm['queryReady']),
        'warmup.cpuSeconds': cpu(pressure['before']) - cpu(arm['afterFirstUse']),
        'pressure.cpuSeconds': cpu(pressure['after']) - cpu(pressure['before']),
        'pressure.wallMs': pressure['wallMs'],
    }
    for name, lifetime in [('loading', load['lifetime']), ('query', arm['queryLifecycle'])]:
        metrics[f'{name}.lifetime.cpuSeconds'] = lifetime['cpuSeconds']
        metrics[f'{name}.lifetime.peakRssBytes'] = lifetime['kernelPeakRssBytes']
    return metrics


def export_arm(directory, block, role, settings, ids, report):
    raw = read(directory / 'report.json')
    arm = raw['arms']['base']
    product = report['products'][role]
    require(set(raw['arms']) == {'base'} and raw['mode'] == 'measure' and raw['workload'] == settings['workload']
            and all(doc['complete'] is True and doc['errors'] == [] for doc in (raw, arm))
            and arm['binarySha256'] == product['sha256'], f'{directory.name}: incomplete or wrong binary')
    require(all(raw[k] == settings[k] for k in ('catalogSha256', 'manifestSha256', 'sourceInputs')),
            'input drift')
    protocol = raw['protocol']
    threshold = protocol['isolatedThresholdMs']
    expected = PROTOCOL.copy()
    if settings['workload'] == 'complex':
        expected.update(cases=6, pressurePerCase=100, isolatedPerCase=0)
    require(protocol == read(directory / 'protocol.json')['protocol']
            and all(protocol[k] == v for k, v in expected.items()), 'unexpected measurement protocol')
    queries = read(directory / 'queries.json')
    cases = [[q['id'], q['query']] for q in queries]
    require(len(cases) == protocol['cases'] and digest(cases) == settings['catalogSha256']
            and all(hashlib.sha256(q['query'].encode()).hexdigest() == q['sha256'] for q in queries),
            'catalog drift')
    seal = (directory / 'fixture-seal.json').read_bytes()
    identity = digest([settings, protocol, hashlib.sha256(seal).hexdigest()])
    require(sorted({row['graph'] for row in json.loads(seal)}) == ids
            and identity == report['identity'], 'fixture or protocol drift')
    oracle = arm['oracle']
    oracle_sha = digest(oracle)
    require(len(oracle) == len(cases) and oracle_sha == report['oracleSha256']
            and all(row['graphCount'] == len(ids) and row['rowCount'] == len(row['rows']) for row in oracle),
            'typed responses differ')
    records = samples(arm['samples'], cases, ids, threshold, protocol)
    metrics = resources(arm, read(directory / 'base/load-only/ready.json'), records)
    # Re-parsing JSON in the Rust collector can differ by a few floating-point ulps.
    summary = product['blocks'][block]
    require(all(math.isfinite(v) and v >= 0 and math.isclose(v, summary[k], rel_tol=1e-12, abs_tol=1e-12)
                for k, v in metrics.items()), 'invalid or inconsistent resource metrics')
    return cases, {
        'block': block, 'role': role, 'binarySha256': arm['binarySha256'], 'identity': identity,
        'oracleSha256': oracle_sha, 'protocolSha256': digest(protocol), 'samples': records, 'resources': metrics,
    }


def export(run: Path) -> dict:
    require(not (run / 'failure.json').exists(), 'failed collection')
    plan = read(run / 'plan.json')
    report = read(run / 'report.json')
    ids = validate_plan(plan, report, read(run / 'pins.json'))
    settings = plan['settings']
    arms = []
    for block, role in SCHEDULE:
        directory = run / f'{block}-{role.title()}'
        cases, arm = export_arm(directory, block, role, settings, ids, report)
        arms.append(arm)
    for key in ('conditions', 'environment'):
        settings[key + 'Sha256'] = digest(settings.pop(key))
    return {'plan': plan, 'fixtureSha256': hashlib.sha256((run / '0-Main/fixture-seal.json').read_bytes()).hexdigest(),
            'observedRefs': report['observedRefs'], 'identity': report['identity'],
            'oracleSha256': report['oracleSha256'], 'cases': cases, 'arms': arms}


def export_pair(path):
    manifest = read(path)
    require(set(manifest) == {'regression', 'complex'}, 'expected a query pair manifest')
    subprocess.run(['graphite-benchmark', 'verify-query-pair', str(path)], check=True)
    pair = {'manifest': manifest}
    for workload, entry in manifest.items():
        name = entry['run']
        require(re.fullmatch(r'run-[A-Za-z0-9-]+', name), 'invalid run directory')
        component = export(path.parent / name)
        plan = component['plan']
        require(plan['settings']['workload'] == workload and plan['querySession'] == manifest['regression']['run'],
                'wrong workload or query session')
        pair[workload] = component
    require(read(path) == manifest, 'query pair changed during export')
    return pair


def save(run, output):
    data = gzip.compress(encode(export_pair(run)), compresslevel=9, mtime=0)
    with output.open('xb') as destination:
        destination.write(data)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('run', type=Path)
    parser.add_argument('output', type=Path)
    args = parser.parse_args()
    try:
        save(args.run, args.output)
    except (ValueError, KeyError, TypeError, OverflowError, OSError, subprocess.CalledProcessError) as error:
        parser.error(f'cannot export local benchmark: {error}')
