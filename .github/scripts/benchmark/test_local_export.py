"""Exercise the evidence handoff offline. No synthetic records qualify as measurements."""

import gzip
import hashlib
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import local_export as exporter


def write(path, value):
    path.write_bytes(exporter.encode(value))


class LocalExportTest(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        root = Path(directory.name)
        self.run = root / 'run-regression'
        self.run.mkdir()
        self.pair = root / 'run-regression-query-pair.json'
        write(self.pair, {key: dict(run='run-' + key, seal='a'*64) for key in ('regression', 'complex')})
        verify = patch('local_export.subprocess.run')
        self.verify = verify.start()
        self.addCleanup(verify.stop)
        # Keep the real schedule, request counts and graph scope with a one-case test catalog.
        protocol = patch.dict(exporter.PROTOCOL, cases=1)
        protocol.start()
        self.addCleanup(protocol.stop)
        self.pins = dict(head='1'*40, candidate='1'*40, main='2'*40, mergeBase='2'*40,
                         stable='3'*40, tag='v1', tree='4'*40)
        write(self.run / 'pins.json', self.pins)
        sources = [dict(graphId=f'fixture-{corpus}-{i:02}', shard=str(i), corpus=corpus,
                        classCount='1', sourceJarSha256='e'*64, shardBytecodeSha256='f'*64)
                   for corpus in ('android', 'tika', 'hive', 'kotlin-compiler') for i in range(16)]
        ids = sorted(source['graphId'] for source in sources)
        seal = [dict(graph=graph, path='/private/graph') for graph in ids]
        queries = [dict(id='example', query='RETURN 1', sha256=hashlib.sha256(b'RETURN 1').hexdigest())]
        inputs = dict(catalogSha256=exporter.digest([['example', 'RETURN 1']]),
                      manifestSha256='a'*64, sourceInputs=sources)
        settings = dict(conditions='private load', environment={'host': 'private runner'},
                        controllerSha256='b'*64, workload='regression', aggregate='mean',
                        resources='cpu', cache='fresh', **inputs)
        products = {role: dict(tree='4'*40, sha256=str(i)*64, blocks=[])
                    for i, role in enumerate(exporter.ROLES.values(), 1)}
        common = dict(formal=True, diagnostic=False, performanceAcceptance=False, pins=self.pins, products=products)
        self.plan = dict(**common, settings=settings, schedule=exporter.SCHEDULE, querySession=self.run.name)
        write(self.run / 'plan.json', self.plan)
        oracle = [dict(graphCount=64, rowCount=1, rows=[{'column': 'private raw result'}])]
        identity = exporter.digest([settings, exporter.PROTOCOL, exporter.digest(seal)])
        observed = dict(changed=False, **{k: self.pins[k] for k in ('head', 'main', 'stable', 'tag')})
        self.report = dict(**common, identity=identity, oracleSha256=exporter.digest(oracle),
                           comparisons={role: dict(paired=True, metrics={'loading.wallMs': {}})
                                        for role in ('main', 'stable')}, observedRefs=observed)
        ready = dict(userSeconds=1, systemSeconds=2)
        self.metrics = {
            'loading.wallMs': 80, 'loading.ready.cpuSeconds': 3, 'throughFirstUse.wallMs': 90,
            'first-use.cpuSeconds': 2, 'warmup.cpuSeconds': 7, 'pressure.cpuSeconds': 9,
            'pressure.wallMs': 500, 'loading.lifetime.cpuSeconds': 4,
            'loading.lifetime.peakRssBytes': 500, 'query.lifetime.cpuSeconds': 27,
            'query.lifetime.peakRssBytes': 700,
        }
        rows = [dict(stage=stage, caseIndex=0, case='example', sequence=seq, worker=0, graphIds=ids,
                     querySha256=queries[0]['sha256'], passed=True, error=None, bodyPath='/private/result',
                     startNs=0, endNs=90000000, requestMs=15, validatedRequestMs=20)
                for stage, count in [('first-use', 1), ('warmup', 2), ('pressure', 20), ('isolated', 40)]
                for seq in reversed(range(count))]
        for block, role in exporter.SCHEDULE:
            arm_dir = self.run / f'{block}-{role.title()}'
            (arm_dir / 'base/load-only').mkdir(parents=True)
            write(arm_dir / 'base/load-only/ready.json', dict(wallMs=80, resources=ready))
            write(arm_dir / 'queries.json', queries)
            write(arm_dir / 'fixture-seal.json', seal)
            write(arm_dir / 'protocol.json', dict(protocol=exporter.PROTOCOL, complete=False))
            product = products[role]
            product['blocks'].append(self.metrics)
            arm = dict(complete=True, errors=[], samples=rows, oracle=oracle, binarySha256=product['sha256'],
                       loading=dict(ready=ready, lifetime=dict(cpuSeconds=4, kernelPeakRssBytes=500)),
                       queryReady=ready, afterFirstUse=dict(userSeconds=3, systemSeconds=2),
                       pressure=dict(before=dict(userSeconds=8, systemSeconds=4),
                                     after=dict(userSeconds=13, systemSeconds=8), wallMs=500),
                       queryLifecycle=dict(cpuSeconds=27, kernelPeakRssBytes=700))
            write(arm_dir / 'report.json', dict(complete=True, errors=[], mode='measure', workload='regression',
                                                arms=dict(base=arm), protocol=exporter.PROTOCOL, **inputs))
        write(self.run / 'report.json', self.report)
        self.raw_path = self.run / '0-Main/report.json'
        self.stock = root / 'run-complex'
        self.stock.mkdir()
        stock = dict(exporter.PROTOCOL, cases=6, pressurePerCase=100, isolatedPerCase=0)
        catalog = Path(__file__).parents[3] / 'benchmark/complex_aggregation_queries.json'
        queries = [dict(id=q['id'], query=q['query'], sha256=hashlib.sha256(q['query'].encode()).hexdigest())
                   for q in json.loads(catalog.read_bytes())]
        inputs['catalogSha256'] = exporter.digest([[q['id'], q['query']] for q in queries])
        settings = dict(settings, workload='complex', **inputs)
        plan = dict(self.plan, settings=settings, products={k: dict(v, blocks=[]) for k, v in products.items()})
        write(self.stock / 'pins.json', self.pins)
        write(self.stock / 'plan.json', plan)
        oracle *= 6
        identity = exporter.digest([settings, stock, exporter.digest(seal)])
        write(self.stock / 'report.json', dict(self.report, identity=identity, oracleSha256=exporter.digest(oracle)))
        records = [dict(rows[0], stage=stage, caseIndex=i, case=q['id'], sequence=j*6+i, querySha256=q['sha256'])
                   for stage, count in [('first-use', 1), ('warmup', 2), ('pressure', 100)]
                   for j in range(count) for i, q in enumerate(queries)]
        for block, role in exporter.SCHEDULE:
            directory = self.stock / f'{block}-{role.title()}'
            (directory / 'base/load-only').mkdir(parents=True)
            write(directory / 'base/load-only/ready.json', dict(wallMs=80, resources=ready))
            write(directory / 'queries.json', queries)
            write(directory / 'fixture-seal.json', seal)
            write(directory / 'protocol.json', dict(protocol=stock))
            base = dict(arm, samples=records, oracle=oracle, binarySha256=products[role]['sha256'])
            write(directory / 'report.json', dict(complete=True, errors=[], mode='measure', workload='complex',
                                                 arms=dict(base=base), protocol=stock, **inputs))

    def test_export_retains_all_requests_and_resources_without_local_details(self):
        output = self.run / 'output.gz'
        other = self.run / 'second.gz'
        exporter.save(self.pair, output)
        self.verify.assert_called_once_with(['graphite-benchmark', 'verify-query-pair', str(self.pair)], check=True)
        exporter.save(self.pair, other)
        self.assertEqual(output.read_bytes(), other.read_bytes())
        with self.assertRaises(FileExistsError):
            exporter.save(self.pair, output)
        raw = gzip.decompress(output.read_bytes())
        self.assertNotIn(b'private', raw)
        pair = json.loads(raw)
        self.assertEqual(len(pair['complex']['arms']), 18)
        self.assertTrue(all(len(a['samples']) == 618 for a in pair['complex']['arms']))
        data = pair['regression']
        settings = data['plan']['settings']
        for key in ('environment', 'conditions'):
            self.assertNotIn(key, settings)
            self.assertEqual(settings[key + 'Sha256'], exporter.digest(self.plan['settings'][key]))
        self.assertEqual([['example', 'RETURN 1']], data['cases'])
        self.assertEqual(exporter.SCHEDULE, [[a['block'], a['role']] for a in data['arms']])
        for arm in data['arms']:
            self.assertEqual(self.metrics, arm['resources'])
            self.assertEqual(63, len(arm['samples']))
            self.assertEqual(['pressure', 19, 0, 15, 90000000], arm['samples'][3])
            self.assertEqual(data['identity'], arm['identity'])
            self.assertEqual(data['oracleSha256'], arm['oracleSha256'])
            self.assertEqual(exporter.digest(exporter.PROTOCOL), arm['protocolSha256'])

    def test_stale_and_failed_runs_do_not_write_output(self):
        output = self.run / 'output.gz'
        self.report['observedRefs']['main'] = 'f'*40
        write(self.run / 'report.json', self.report)
        with self.assertRaisesRegex(ValueError, 'stale'):
            exporter.save(self.pair, output)
        write(self.run / 'failure.json', {})
        with self.assertRaisesRegex(ValueError, 'failed collection'):
            exporter.save(self.pair, output)
        self.assertFalse(output.exists())

    def test_rejects_corruption_before_discarding_raw_fields(self):
        original = self.raw_path.read_bytes()
        for path, invalid in [
            (['complete'], False), (['sourceInputs'], []), (['protocol', 'concurrency'], 1),
            (['arms', 'base', 'binarySha256'], '0'*64), (['arms', 'base', 'oracle', 0, 'rows'], [{}]),
            (['arms', 'base', 'pressure', 'wallMs'], 1),
            *[(['arms', 'base', 'samples', 3, field], value) for field, value in
              [('passed', False), ('error', 'failed'), ('querySha256', 'b'*64), ('graphIds', []),
               ('case', 'another'), ('sequence', 18), ('worker', 4), ('requestMs', -1)]],
        ]:
            with self.subTest(path=path):
                raw = json.loads(original)
                target = raw
                for key in path[:-1]:
                    target = target[key]
                target[path[-1]] = invalid
                write(self.raw_path, raw)
                with self.assertRaises(ValueError):
                    exporter.export(self.run)


if __name__ == '__main__':
    unittest.main()
