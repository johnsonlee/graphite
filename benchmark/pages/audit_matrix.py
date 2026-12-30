"""Check the private receipts against the planned run before publishing aggregate data."""
import json
import math
import platform
import re
from datetime import date
from pathlib import Path

from model import require, unique

ARMS = ('stable', 'head', 'main')
CASES = ('nodes', 'methods', 'edges')
ORDERS = [ARMS[i:] + ARMS[:i] for i in range(len(ARMS))]
CLIENTS = 4
REPEATS = 20


def canonical(value):
    # Python equality alone would let boolean or floating-point hits replace integers.
    return json.dumps(value, allow_nan=False, sort_keys=True, separators=(',', ':'))


def read(path):
    require(path.is_file() and not path.is_symlink(), f'missing or linked receipt: {path.name}')
    return json.loads(path.read_bytes(), object_pairs_hook=unique)


def positive(value):
    return type(value) in (int, float) and math.isfinite(value) and value > 0


def check_plan(folder, plan, result):
    saved = read(folder / 'plan.json')
    require(canonical(saved) == canonical(plan), 'plan changed after collection started')
    require(canonical(plan['orders']) == canonical(ORDERS)
            and tuple(saved['cases']) == tuple(plan['cases']) == CASES
            and all(isinstance(q, str) and q.strip() for q in plan['cases'].values())
            and canonical([plan['clients'], plan['repeats']]) == canonical([CLIENTS, REPEATS]),
            'unexpected schedule')
    require(date.fromisoformat(plan['date']).isoformat() == plan['date']
            and re.fullmatch(r'v[0-9]+\.[0-9]+\.[0-9]+', plan['stableTag'])
            and all(re.fullmatch('[0-9a-f]{64}', plan[k]) for k in ('script', 'sources'))
            and plan['policy'].strip(), 'invalid plan metadata')
    for name, size in [('revisions', 40), ('binaries', 64)]:
        values = plan[name]
        require(set(values) == set(ARMS) and len(set(values.values())) == len(ARMS)
                and all(re.fullmatch(f'[0-9a-f]{{{size}}}', v) for v in values.values()), f'invalid {name}')
    fields = {k: plan[k] for k in ('date', 'stableTag', 'revisions', 'sources')}
    fields['binaryHashes'] = plan['binaries']
    require(result['groups'] and result == dict(fields, groups=result['groups']), 'unmatched public metadata')


def oracle(counts, key):
    rows = [{'graph': name, 'hits': row[key], '$metadata': {'graphIds': [name]}}
            for name, row in sorted(counts.items()) if row[key]]
    require(len(rows) >= 2, f'{key} requires at least two contributing graphs')
    return canonical(dict(columns=['graph', 'hits'], rows=rows, rowCount=len(rows),
                          graphCount=len(counts), total=dict(value=len(rows), relation='eq')))


def check_registry(folder, counts, command):
    raw = read(folder / 'registry.json')
    require(raw['loadMode'] == 'MAPPED' and type(raw['count']) is int
            and raw['count'] == len(counts) == len(raw['graphs']), 'incomplete registry')
    registered = {}
    for graph in raw['graphs']:
        name = graph['id']
        require(name not in registered and graph['loadMode'] == 'MAPPED'
                and all(type(graph[k]) is int and graph[k] == counts[name][k] for k in CASES),
                'registry graph mismatch')
        registered[name] = graph['path']
    require(len(set(registered.values())) == len(counts) and all(
        type(raw['totals'][k]) is int and raw['totals'][k] == sum(c[k] for c in counts.values())
        for k in CASES), 'wrong registry totals or paths')
    args = command[12:]
    require(command[1:5] == ['serve', '--bind-address', '127.0.0.1', '--port']
            and 0 < int(command[5]) < 65536
            and command[6:12] == ['--cypher-max-timeout-ms', '300000', '--max-concurrent-cypher',
                                 str(CLIENTS), '--load-mode', 'MAPPED']
            and args[::2] == ['--graph'] * len(counts)
            and sorted(args[1::2]) == sorted(f'{k}:{v}' for k, v in registered.items()), 'wrong launch command')


def check_phase(path, repeats, answers):
    # Threads append in completion order. Recover the dispatch sequence for every case.
    schedule = CASES * repeats
    times = [None] * len(schedule)
    require(path.is_file() and not path.is_symlink(), f'missing or linked receipt: {path.name}')
    with path.open(encoding='utf-8') as stream:
        for line_number, line in enumerate(stream, 1):
            row = json.loads(line, object_pairs_hook=unique)
            i = row['sequence']
            require(type(i) is int and 0 <= i < len(schedule) and times[i] is None
                    and row['query'] == schedule[i] and type(row['client']) is int
                    and 0 <= row['client'] < CLIENTS and row['ok'] is True
                    and positive(row['ms']) and canonical(row['answer']) == answers[schedule[i]],
                    f'invalid request at {path.name}:{line_number}')
            times[i] = row['ms']
    require(None not in times, f'incomplete {path.name}')
    return {key: times[i::len(CASES)] for i, key in enumerate(CASES)}


def check_run(folder, arm, counts, answers, commands, binaries, summary=None):
    command = read(folder / 'command.json')
    check_registry(folder, counts, command)
    # Ports are ephemeral. The executable, options and ordered graph set must stay fixed.
    require(binaries.setdefault(arm, command[0]) == command[0]
            and len(set(binaries.values())) == len(binaries), 'inconsistent executable')
    require(commands.setdefault('graphs', command[12:]) == command[12:], 'graph list changed since preflight')
    status = read(folder / 'exit.json')
    require(type(status['code']) is int and status['code'] in (0, -15)
            and all(type(status[k]) in (int, float) and math.isfinite(status[k]) and status[k] >= 0
                    for k in ('user', 'system'))
            and type(status['rss']) is int and status['rss'] > 0, 'invalid exit or resource receipt')
    phases = {'first': 1}
    if summary is not None:
        phases.update(warmup=2, pressure=REPEATS)
    require({f.stem for f in folder.glob('*.jsonl')} == set(phases)
            and (folder / 'data.json').is_file() == (summary is not None), 'unexpected phase or summary')
    values = {phase: check_phase(folder / f'{phase}.jsonl', repeats, answers)
              for phase, repeats in phases.items()}
    if summary is None:
        return
    data = read(folder / 'data.json')
    # Phases run sequentially. No phase can finish faster than its longest request.
    minimum_ms = sum(max(map(max, samples.values())) for samples in values.values())
    require(positive(data['ready']) and positive(data['elapsed'])
            and data['elapsed'] >= data['ready'] + minimum_ms,
            'invalid wall times')
    # wait4 reports bytes on macOS and KiB on Linux. Audit on the collection host.
    rss = status['rss'] / (1048576 if platform.system() == 'Darwin' else 1024)
    expected = dict(ready=data['ready'], elapsed=data['elapsed'],
                    cpu=status['user'] + status['system'], rss=rss, **values['pressure'])
    require(positive(expected['cpu']), 'missing process CPU')
    require(canonical(data) == canonical(expected) == canonical(summary), 'summary differs from receipts')


def directories(folder):
    return {p.name for p in folder.iterdir() if p.is_dir() and not p.is_symlink()}


def audit(folder: Path, plan: dict, result: dict) -> None:
    """Read every preflight and measured block. Fail closed without running the benchmark."""
    context = folder
    try:
        check_plan(folder, plan, result)
        groups = result['groups']
        binaries = {}
        require(directories(folder / 'check') == set(groups)
                and directories(folder) == set(groups) | {'check'}, 'missing or unexpected family')
        for family, group in groups.items():
            context = folder / family
            counts, blocks = group['counts'], group['blocks']
            seals = read(folder / f'{family}.json')
            require(set(group) == {'counts', 'blocks'} and set(seals) == set(counts)
                    and len(set(map(canonical, seals.values()))) == len(counts)
                    and all(files and all(re.fullmatch('[0-9a-f]{64}', h) for h in files.values())
                            for files in seals.values()), 'inconsistent graph identities')
            require(all(set(c) == set(CASES) and all(type(x) is int and x >= 0 for x in c.values())
                        and c['nodes'] > 0 for c in counts.values()), 'invalid graph counts')
            answers = {key: oracle(counts, key) for key in CASES}
            preflight = folder / 'check' / family
            require(directories(preflight) == set(ARMS) and len(blocks) == len(ORDERS)
                    and directories(context) == {str(i) for i in range(len(ORDERS))}, 'incomplete run')
            commands = {}
            for arm in ARMS:
                context = preflight / arm
                check_run(context, arm, counts, answers, commands, binaries)
            for i, (order, block) in enumerate(zip(ORDERS, blocks)):
                context = folder / family / str(i)
                require(tuple(block) == order and directories(context) == set(ARMS), 'wrong block order or arms')
                for arm in order:
                    context = folder / family / str(i) / arm
                    require(type(block[arm]) is dict, 'missing result')
                    check_run(context, arm, counts, answers, commands, binaries, block[arm])
    except (OSError, KeyError, IndexError, TypeError, AttributeError, ValueError, OverflowError) as e:
        raise ValueError(f'matrix audit failed at {context}: {e}') from e
