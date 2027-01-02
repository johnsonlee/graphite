"""Synthetic, offline receipts for one family, two graphs and three interleaved blocks."""
import json
import platform
import tempfile
import unittest
from copy import deepcopy
from pathlib import Path

from audit_matrix import audit

ARMS = ('stable', 'head', 'main')
ORDERS = [ARMS, ('head', 'main', 'stable'), ('main', 'stable', 'head')]
COUNTS = {'alpha': dict(nodes=3, methods=1, edges=2), 'beta': dict(nodes=5, methods=2, edges=4)}
CASES = ('nodes', 'methods', 'edges')


def write(path, value):
    path.write_text(json.dumps(value), encoding='utf-8')


def sample_run(folder, arm, block=None):
    folder.mkdir(parents=True)
    graphs = [dict(id=k, path='/graphs/' + k, loadMode='MAPPED', **v) for k, v in COUNTS.items()]
    cmd = [f'/bin/{arm}', 'serve', '--bind-address', '127.0.0.1', '--port', str(4000 + (block or 0)),
           '--cypher-max-timeout-ms', '300000', '--max-concurrent-cypher', '4', '--load-mode', 'MAPPED']
    for item in graphs:
        cmd.extend(['--graph', item['id'] + ':' + item['path']])
    write(folder / 'command.json', cmd)
    write(folder / 'registry.json', dict(count=2, graphs=graphs, loadMode='MAPPED',
                                         totals=dict(nodes=8, methods=3, edges=6)))
    write(folder / 'exit.json', dict(code=-15, user=1.0, system=0.25,
                                     rss=8388608 if platform.system() == 'Darwin' else 8192))
    data = dict(ready=500.0, elapsed=3000.0, cpu=1.25, rss=8.0, nodes=[], methods=[], edges=[])
    phases = [('first', 1)] if block is None else [('first', 1), ('warmup', 2), ('pressure', 20)]
    for phase, n in phases:
        lines = []
        for seq, key in enumerate(CASES * n):
            ms = n + (block or 0) + ARMS.index(arm) + seq / 100
            rows = [{'graph': k, 'hits': v[key], '$metadata': {'graphIds': [k]}} for k, v in COUNTS.items()]
            answer = dict(columns=['graph', 'hits'], rows=rows, rowCount=2, graphCount=2,
                          total=dict(value=2, relation='eq'))
            lines.append(json.dumps(dict(sequence=seq, query=key, client=seq % 4, ok=True, ms=ms, answer=answer)))
            if phase == 'pressure':
                data[key].append(ms)
        # Arrival order differs from dispatch order.
        (folder / f'{phase}.jsonl').write_text('\n'.join(reversed(lines)) + '\n', encoding='utf-8')
    if block is not None:
        write(folder / 'data.json', data)
        return data


class MatrixAuditTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        tmp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(tmp.cleanup)
        cls.root = Path(tmp.name)
        revisions = {arm: char*40 for arm, char in zip(ARMS, 'abc')}
        hashes = {arm: char*64 for arm, char in zip(ARMS, 'def')}
        cls.plan = dict(date='2026-12-30', stableTag='v1.0.0', revisions=revisions, sources='a'*64,
                        binaries=hashes, orders=ORDERS, cases={k: f'count {k}' for k in CASES},
                        clients=4, repeats=20, script='b'*64, policy='Three cyclic orders')
        write(cls.root / 'plan.json', cls.plan)
        write(cls.root / 'jar.json', {k: {'forward.graph': h*64} for k, h in zip(COUNTS, 'ab')})
        for arm in ARMS:
            sample_run(cls.root / 'check' / 'jar' / arm, arm)
        blocks = [{a: sample_run(cls.root / 'jar' / str(i) / a, a, i) for a in order}
                  for i, order in enumerate(ORDERS)]
        cls.result = dict(date=cls.plan['date'], stableTag='v1.0.0', revisions=revisions, sources='a'*64,
                          binaryHashes=hashes, groups={'jar': dict(counts=COUNTS, blocks=blocks)})

    def test_all_receipts_match_despite_completion_order(self):
        self.assertIsNone(audit(self.root, self.plan, self.result))

    def test_changed_public_data_or_schedule(self):
        for mutation in [
            lambda r: r.update(sources='f'*64),
            lambda r: r['binaryHashes'].update(main='0'*64),
            lambda r: r['groups']['jar']['blocks'].pop(),
            lambda r: r['groups']['jar']['blocks'].reverse(),
            lambda r: r['groups']['jar']['counts']['alpha'].update(methods=9),
            lambda r: r['groups']['jar']['blocks'][0]['stable']['nodes'].reverse(),
        ]:
            result = deepcopy(self.result)
            mutation(result)
            with self.subTest(mutation=mutation), self.assertRaises(ValueError):
                audit(self.root, self.plan, result)

    def test_invalid_run_evidence(self):
        for name, mutation in [
            ('plan.json', lambda p: p.update(repeats=1)),
            ('jar.json', lambda p: p.pop('alpha')),
            ('check/jar/main/command.json', lambda c: c.pop()),
            ('check/jar/head/registry.json', lambda r: r['totals'].update(edges=5)),
            ('check/jar/stable/exit.json', lambda r: r.update(code=1)),
            ('jar/0/stable/exit.json', lambda r: r.update(rss=r['rss']*2)),
            ('jar/0/stable/exit.json', lambda r: r.update(user=0.2)),
            ('jar/0/stable/data.json', lambda r: r.update(ready=-1)),
            ('jar/0/stable/data.json', lambda r: r['methods'].pop()),
        ]:
            path = self.root / name
            original = path.read_bytes()
            data = json.loads(original)
            mutation(data)
            try:
                write(path, data)
                with self.subTest(file=name), self.assertRaises(ValueError):
                    audit(self.root, self.plan, self.result)
            finally:
                path.write_bytes(original)

    def test_untrusted_or_incomplete_responses(self):
        for phase, mutation in [
            ('check/jar/stable/first', lambda rows: rows[1]['answer']['rows'][0].update(hits=True)),
            ('check/jar/main/first', lambda rows: rows[0]['answer']['total'].update(relation='gte')),
            ('jar/0/stable/first', lambda rows: rows[0].update(ok=False)),
            ('jar/0/stable/warmup', lambda rows: rows.pop()),
            ('jar/0/stable/warmup', lambda rows: rows[0].update(client=4)),
            ('jar/0/stable/pressure', lambda rows: rows.append(rows[0])),
            ('jar/0/stable/pressure', lambda rows: rows[0].update(sequence=0)),
            ('jar/0/stable/pressure', lambda rows: rows[0].update(ms=0.25)),
            ('jar/0/stable/pressure', lambda rows: rows[0].update(ms=float('nan'))),
            ('jar/0/stable/pressure', lambda rows: rows[0].update(query='methods')),
            ('jar/2/head/pressure', lambda rows: rows[0]['answer']['rows'][0].pop('$metadata')),
        ]:
            path = self.root / f'{phase}.jsonl'
            original = path.read_bytes()
            rows = [json.loads(line) for line in original.splitlines()]
            mutation(rows)
            try:
                path.write_text('\n'.join(map(json.dumps, rows)))
                with self.subTest(phase=phase, mutation=mutation), self.assertRaises(ValueError):
                    audit(self.root, self.plan, self.result)
            finally:
                path.write_bytes(original)

    def test_missing_preflight_rejected(self):
        path = self.root / 'check/jar/head/first.jsonl'
        self.addCleanup(path.write_bytes, path.read_bytes())
        path.unlink()
        with self.assertRaises(ValueError):
            audit(self.root, self.plan, self.result)
