"""Run a same-session multi-graph comparison on an audited open corpus, retaining private evidence."""
import argparse
import concurrent.futures
import hashlib
import http.client
import json
import os
import platform
import socket
import subprocess
import threading
import time
import zipfile
from datetime import datetime, timezone
from pathlib import Path

from audit_matrix import audit
from matrix import load_sources

ORDERS = [('stable', 'head', 'main'), ('head', 'main', 'stable'), ('main', 'stable', 'head')]
QUERIES = {
    'nodes': 'MATCH (n) RETURN n.graphId AS graph, count(*) AS hits ORDER BY graph',
    'methods': 'MATCH (m:Method) RETURN m.graphId AS graph, count(*) AS hits ORDER BY graph',
    'edges': 'MATCH (a)-[r]->(b) RETURN a.graphId AS graph, count(*) AS hits ORDER BY graph',
}
CLIENTS = 4
REPEATS = 20


def check(condition, message):
    if not condition:
        raise ValueError(message)


def write(path, data):
    path.write_text(json.dumps(data, indent=2, allow_nan=False) + '\n', encoding='utf-8')


def sha(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def seal(paths):
    return {name: {str(item.relative_to(path)): sha(item) for item in sorted(path.rglob('*'))
                   if item.is_file()} for name, path in paths.items()}


def stats(raw, paths):
    result = {}
    check(raw['count'] == len(paths) == len(raw['graphs']) and raw['loadMode'] == 'MAPPED', 'partial registry')
    for entry in raw['graphs']:
        key = entry['id']
        check(key not in result and Path(entry['path']).resolve() == paths[key], 'graph identity')
        scales = {field: entry[field] for field in QUERIES}
        check(all(type(v) is int and v >= 0 for v in scales.values()) and scales['nodes'] > 0, 'empty graph')
        # JVM graphs reserve a sentinel node. Rust interchange graphs start at node zero.
        path = paths[key]
        if path.is_dir():
            raw_props = (path/'forward.properties').read_text()
            parallel = path/'graph.parallel'
            extra = parallel.read_bytes()[:4] if parallel.is_file() else b''
        else:
            with zipfile.ZipFile(path) as archive:
                raw_props = archive.read('forward.properties').decode('utf-8')
                extra = archive.read('graph.parallel')[:4] if 'graph.parallel' in archive.namelist() else b''
        props = dict(line.split('=', 1) for line in raw_props.splitlines() if '=' in line)
        check(int(props['arcs']) + int.from_bytes(extra, 'big') == scales['edges'] and
              int(props['nodes']) - scales['nodes'] in (0, 1), 'saved graph count mismatch')
        result[key] = scales
    check(all(sum(row[k] for row in result.values()) == raw['totals'][k] for k in QUERIES), 'wrong totals')
    return result


def check_answer(data, key, scales):
    expected = [{'graph': name, 'hits': row[key], '$metadata': {'graphIds': [name]}}
                for name, row in sorted(scales.items()) if row[key]]
    exact = dict(columns=['graph', 'hits'], rows=expected, graphCount=len(scales), rowCount=len(expected),
                 total=dict(value=len(expected), relation='eq'))
    check(json.dumps(data, sort_keys=True, allow_nan=False) == json.dumps(exact, sort_keys=True),
          f'{key}: expected {exact} got {data}')


def request(port, method, endpoint, body=None):
    conn = http.client.HTTPConnection('127.0.0.1', port, timeout=310)
    start = time.monotonic_ns()
    try:
        conn.request(method, endpoint, body, {'Content-Type': 'application/json', 'Connection': 'close'})
        response = conn.getresponse()
        raw = response.read()
        ms = (time.monotonic_ns() - start) / 1e6
        check(response.status == 200, f'HTTP {response.status}: {raw[:250]}')
        check(int(response.getheader('Content-Length', len(raw))) == len(raw), 'truncated')
        return json.loads(raw), ms
    finally:
        conn.close()


def phase(port, counts, repeats, oracle, folder):
    queue = iter(enumerate(list(QUERIES) * repeats))
    barrier = threading.Barrier(CLIENTS, timeout=20)
    lock = threading.Lock()
    finished = []
    answers = {}

    def worker(client):
        barrier.wait()
        while True:
            with lock:
                task = next(queue, None)
            if task is None:
                return
            seq, key = task
            record = dict(query=key, client=client, sequence=seq, ok=False)
            try:
                answer, ms = request(port, 'POST', '/api/cypher',
                                     json.dumps({'query': QUERIES[key], 'timeoutMs': 300000}))
                record.update(ms=ms, answer=answer)
                check_answer(answer, key, counts)
                if oracle is not None:
                    check(answer == oracle[key], 'full response drift')
                record['ok'] = True
            finally:
                with lock:
                    finished.append(record)
                    log.write(json.dumps(record, allow_nan=False) + '\n')
                    log.flush()

    with folder.open('x') as log, concurrent.futures.ThreadPoolExecutor(max_workers=CLIENTS) as pool:
        list(pool.map(worker, range(CLIENTS)))
    check(len(finished) == repeats * len(QUERIES), 'incomplete batch')
    for row in sorted(finished, key=lambda r: r['sequence']):
        answers.setdefault(row['query'], []).append(row)
    return answers


def run(binary, paths, out, oracle=None, measure=False):
    """Always use a fresh production server. Freeze exact typed answers before measurement."""
    check(len(paths) == len(set(paths.values())) >= 2, 'multiple distinct graphs required')
    check(not measure or oracle is not None, 'missing correctness oracle')
    out.mkdir(parents=True)
    with socket.socket() as probe:
        probe.bind(('127.0.0.1', 0))
        port = probe.getsockname()[1]
    cmd = [str(binary), 'serve', '--bind-address', '127.0.0.1', '--port', str(port),
           '--cypher-max-timeout-ms', '300000', '--max-concurrent-cypher', str(CLIENTS), '--load-mode', 'MAPPED']
    for name, path in paths.items():
        cmd.extend(['--graph', f'{name}:{path}'])
    write(out/'command.json', cmd)
    with (out/'server.log').open('xb') as log:
        start = time.monotonic_ns()
        server = subprocess.Popen(cmd, stdout=log, stderr=log, cwd=out)
        try:
            while True:
                check(time.monotonic_ns() - start < 300e9, 'startup timeout')
                check(server.poll() is None, f'server exited, see {out}/server.log')
                try:
                    registry, _ = request(port, 'GET', '/api/graphs')
                    ready = (time.monotonic_ns() - start) / 1e6
                    break
                except ConnectionRefusedError:
                    time.sleep(.005)
            write(out/'registry.json', registry)
            counts = stats(registry, paths)
            if oracle is not None:
                check(counts == oracle['counts'], 'scale drift')
            first = phase(port, counts, 1, oracle and oracle['answers'], out/'first.jsonl')
            answers = {key: rows[0]['answer'] for key, rows in first.items()}
            if measure:
                phase(port, counts, 2, answers, out/'warmup.jsonl')
                pressure = phase(port, counts, REPEATS, answers, out/'pressure.jsonl')
                elapsed = (time.monotonic_ns() - start) / 1e6
        finally:
            if server.returncode is None:
                server.terminate()
                _, status, usage = os.wait4(server.pid, 0)
                server.returncode = os.waitstatus_to_exitcode(status)
                write(out/'exit.json', dict(code=server.returncode, user=usage.ru_utime,
                                           system=usage.ru_stime, rss=usage.ru_maxrss))
    check(server.returncode in (0, -15), 'unexpected server exit')
    if not measure:
        return {'counts': counts, 'answers': answers}
    return dict(ready=ready, elapsed=elapsed, cpu=usage.ru_utime + usage.ru_stime,
                rss=usage.ru_maxrss / (1048576 if platform.system() == 'Darwin' else 1024),
                **{key: [r['ms'] for r in rows] for key, rows in pressure.items()})


def collect(args):
    args.out.mkdir(parents=True)
    receipt = json.loads(args.receipt.read_bytes())
    revisions = {arm: receipt['pins'][arm] for arm in ORDERS[0]}
    sources = load_sources(args.sources)
    check(len(set(revisions.values())) == 3, 'three distinct revisions required')
    bins = {arm: getattr(args, arm).resolve(strict=True) for arm in ORDERS[0]}
    files = {arm: sha(p) for arm, p in bins.items()}
    check(len(set(files.values())) == len(files), 'identical binaries')
    for arm in bins:
        check(files[arm] == receipt['identity'][arm+'.bin'], 'wrong binary for '+arm)
    groups = {}
    for sample in sources:
        family, name = sample['family'], sample['id']
        directory = 'aar' if family == 'aar-classes' else family
        path = args.corpus/directory/name/'v3'
        check(path.resolve().is_relative_to(args.corpus.resolve()), 'path outside corpus')
        if directory in ('jar', 'war', 'classes', 'apk', 'fatjar', 'aar'):
            built = json.loads((path.parent/'v3.built.json').read_bytes())
            source = {k: built['source'][k] for k in sample}
            check(built['tool'] == 'stable.jar' and source == dict(sample, family=directory), 'JVM receipt drift')
        else:
            group = 'v3js' if family in ('js', 'mjs', 'cjs', 'jsdir') else 'v3apple'
            check(sample in json.loads((args.corpus/(group+'.json')).read_bytes()), 'source receipt drift')
        check(name not in groups.setdefault(family, {}), 'duplicate sample')
        groups[family][name] = path.resolve(strict=True)
    date = datetime.now(timezone.utc).date().isoformat()
    plan = dict(date=date, stableTag=receipt['pins']['stableTag'], revisions=revisions, binaries=files, orders=ORDERS, cases=QUERIES,
                clients=CLIENTS, repeats=REPEATS, sources=sha(args.sources), script=sha(Path(__file__)),
                policy='Fresh process per block per arm. Pre-read files, all graphs, full response. '
                       'First and two warmups excluded. Rank 10/19 within block then equal means. '
                       'Wall to registry, total wall including validation, lifetime user+system CPU and peak RSS.')
    write(args.out/'plan.json', plan)
    oracles, identities = {}, {}
    for family, paths in groups.items():
        print('Checking', family, flush=True)
        identity = seal(paths)
        check(len({json.dumps(x) for x in identity.values()}) == len(paths), 'duplicate contents')
        identities[family] = identity
        write(args.out/(family+'.json'), identity)
        for arm in ORDERS[0]:
            frozen = run(bins[arm], paths, args.out/'check'/family/arm, oracles.get(family))
            oracles.setdefault(family, frozen)
        for key in QUERIES:
            check(sum(r[key] > 0 for r in frozen['counts'].values()) >= 2, f'need two graphs with {key}')
        check(seal(paths) == identity and all(sha(bins[a]) == files[a] for a in files), 'preflight drift')
    if args.check:
        return
    result = {}
    for family, paths in groups.items():
        rows = result[family] = {'counts': oracles[family]['counts'], 'blocks': []}
        for block, order in enumerate(ORDERS):
            values = {}
            for arm in order:
                print('Measuring', family, block, arm, flush=True)
                check(sha(bins[arm]) == files[arm] and seal(paths) == identities[family], 'artifact drift')
                values[arm] = run(bins[arm], paths, args.out/family/str(block)/arm, oracles[family], True)
                write(args.out/family/str(block)/arm/'data.json', values[arm])
            rows['blocks'].append(values)
        check(seal(paths) == identities[family], 'graph drift')
    public = dict(date=date, revisions=revisions, groups=result, stableTag=plan['stableTag'],
                  binaryHashes=files, sources=plan['sources'])
    audit(args.out, plan, public)
    write(args.out/'matrix.json', public)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for label in ['corpus', 'sources', 'receipt', 'stable', 'main', 'head', 'out']:
        parser.add_argument('--'+label, type=Path, required=True)
    parser.add_argument('--check', action='store_true')
    collect(parser.parse_args())
