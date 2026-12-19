import unittest
from copy import deepcopy
from unittest.mock import patch
from pathlib import Path

import evidence
import matrix


class EvidenceTests(unittest.TestCase):
    def setUp(self):
        self.samples = matrix.read('pilot/samples.tsv')
        self.resources = matrix.read('pilot/resources.tsv')

    def test_regenerate_both_tables_with_reordered_resources(self):
        root = Path(__file__).resolve().parent
        self.assertEqual(matrix.render(), (root / 'matrix.md').read_text())
        summary = evidence.render(self.samples, self.resources[::-1])
        self.assertIn('](../protocol.md)', summary)
        self.assertEqual(summary, (root / 'pilot/results.md').read_text())

    def test_audit_binds_report_record_and_receipt_to_client_interval(self):
        row = dict(case="mixed-deep", startNs=10, endNs=1_000_010, requestMs=1.0, worker=0)
        evidence.verify_sample(row, row.copy(), {"requestMs": 1.0})
        for report, record, receipt in [(0.5, 1, 1), (1, 0.5, 1), (1, 1, 0.5),
                                       (999999, 999999, 999999), (0, 0, 0)]:
            with self.subTest(report=report, record=record, receipt=receipt), self.assertRaises(ValueError):
                evidence.verify_sample(dict(row, requestMs=report), dict(row, requestMs=record),
                                       {"requestMs": receipt})
        with self.assertRaises(ValueError):
            evidence.verify_sample(row, dict(row, worker=1), {"requestMs": 1.0})

    def test_render_rejects_invalid_or_impossible_elapsed_times(self):
        row = next(r for r in self.samples if r['stage'] == 'pressure')
        for value in ['999999', 'inf', 'nan', '0', '-1']:
            with self.subTest(value=value), self.assertRaises(ValueError):
                row['requestMs'] = value
                evidence.render(self.samples, self.resources)

    def test_render_rejects_impossible_closed_loop_worker_intervals(self):
        for kind in ('worker', 'stage', 'alias'):
            sample = deepcopy(self.samples)
            pressure = sorted((s for s in sample if s['order'] == 'AB' and
                               s['arm'] == 'base' and s['stage'] == 'pressure'),
                              key=lambda s: int(s['sequence']))
            if kind == 'worker':
                # Preserve four IDs but place overlapping requests on one worker.
                for i, row in enumerate(pressure):
                    row['worker'] = str(i if i < 4 else 0)
            elif kind == 'stage':
                # Translate the whole stage without changing its duration.
                floor = min(int(r['startNs']) for r in pressure)
                for row in pressure:
                    for field in ('startNs', 'endNs'):
                        row[field] = str(int(row[field]) - floor)
            else:
                for row in pressure:
                    row['worker'] = '0' * (1 + int(row['worker']))
            with self.subTest(kind=kind), self.assertRaises(ValueError):
                evidence.render(sample, self.resources)

    def test_query_inventory_and_sealed_graphs_select_matching_storage_oracle(self):
        queries, sha = evidence.inventory()
        sources = [dict(graphId=g) for g in evidence.CAT['graphs']]
        report = dict(catalogSha256=sha, sourceInputs=sources)
        files = [dict(graph=g, path=f"/one/{g}/{name}", bytes=32, sha256='b'*64)
                 for g in evidence.CAT['graphs']
                 for name in ('graph.manifest', 'graph.nodedata', 'forward.graph', 'graph.labels')]
        parallel = [dict(graph=g, path=f"/one/{g}/graph.parallel", bytes=32, sha256='c'*64)
                    for g in evidence.CAT['graphs']]
        load = evidence.load

        def verify(seal, prior, request=queries, info=report):
            def read(path):
                if path.name == 'queries.json':
                    return request
                if path.name == 'fixture-seal.json':
                    return seal
                return load(path)

            with patch.object(evidence, 'load', side_effect=read):
                return evidence.verify_inputs(Path('run'), info, prior)

        oracles = []
        for extras, count in [(parallel, 8368), ([], 8094)]:
            prior = {}
            original = files + extras
            oracle = verify(original, prior)
            oracles.append(oracle)
            self.assertEqual(sum(row['paths'] for row in oracle['mixed-deep']), count)
            moved = [dict(f, path=f['path'].replace('/one/', '/two/')) for f in reversed(original)]
            self.assertEqual(verify(moved, prior), oracle)
            for field, value in [('sha256', 'a'*64), ('bytes', 33)]:
                with self.subTest(field=field), self.assertRaises(ValueError):
                    verify([dict(moved[0], **{field: value}), *moved[1:]], prior)
            with self.assertRaises(ValueError):
                verify(original + [moved[0]], {})
        for current, other in (oracles, oracles[::-1]):
            for case, rows in current.items():
                evidence.verify_rows(case, rows, current)
                with self.assertRaisesRegex(ValueError, 'storage oracle'):
                    evidence.verify_rows(case, rows[:-1], current)
            with self.assertRaisesRegex(ValueError, 'storage oracle'):
                evidence.verify_rows('mixed-deep', other['mixed-deep'], current)
        with self.assertRaisesRegex(ValueError, 'partial'):
            verify(files + parallel[:-1], {})
        with self.assertRaisesRegex(ValueError, 'incomplete'):
            verify(files[1:], {})
        with self.assertRaisesRegex(ValueError, 'inventory'):
            verify(files, {}, [dict(queries[0], query='RETURN 1'), *queries[1:]])
        with self.assertRaisesRegex(ValueError, 'digest'):
            verify(files, {}, info=dict(report, catalogSha256='0'*64))
        with self.assertRaisesRegex(ValueError, 'digest'):
            evidence.render(self.samples, [dict(r, catalog='0'*64) for r in self.resources])

    def test_audit_binds_raw_arm_and_load_and_checks_resource_totals(self):
        def point(seconds):
            return dict(pid=1, userSeconds=seconds, systemSeconds=0, residentBytes=100)

        total = dict(userSeconds=4, systemSeconds=1, cpuSeconds=5, kernelPeakRssBytes=120)
        arm = dict(loading=dict(ready=point(1), lifetime=total.copy()), queryLifecycle=total,
                   queryReady=point(1), afterFirstUse=point(2), queryEnd=point(5),
                   pressure=dict(before=point(2), after=point(4), cpuSeconds=2, wallMs=10),
                   samples=[dict(stage='pressure', startNs=0, endNs=10_000_000)])

        def verify(report, raw, loading):
            with patch.object(evidence, 'load', side_effect=[
                    raw, loading, dict(resources=point(1), wallMs=1), dict(resources=point(1))]):
                return evidence.verify_resources(Path('candidate'), report)

        self.assertEqual(verify(arm, arm, arm['loading']), 1)
        with self.assertRaises(ValueError):
            verify(arm, arm, {})
        for section, field, value in [('queryLifecycle', 'cpuSeconds', 1),
                                      ('queryLifecycle', 'kernelPeakRssBytes', 99),
                                      ('pressure', 'wallMs', 9), ('pressure', 'cpuSeconds', 1)]:
            wrong = deepcopy(arm)
            wrong[section][field] = value
            with self.subTest(field=field):
                with self.assertRaisesRegex(ValueError, 'raw arm'):
                    verify(wrong, arm, arm['loading'])
                with self.assertRaises(ValueError):
                    verify(wrong, wrong, arm['loading'])

    def test_render_rejects_pressure_outside_lifetime_or_sample_span(self):
        for field, value in [('queryCpuS', '1'), ('pressureMs', '1'), ('queryRssBytes', 'nan')]:
            resources = deepcopy(self.resources)
            resources[0][field] = value
            with self.subTest(field=field), self.assertRaises(ValueError):
                evidence.render(self.samples, resources)

    def test_reject_duplicate_arm_and_missing_case(self):
        self.resources[1]['arm'] = 'base'
        with self.assertRaises(ValueError):
            evidence.render(self.samples, self.resources)
        with self.assertRaises(ValueError):
            evidence.render(self.samples[:-1], matrix.read('pilot/resources.tsv'))

    def test_reject_swapped_query_negative_latency_or_wrong_body(self):
        for key, value in [('case', 'wrong'), ('requestMs', '-1'), ('bodySha256', '0'*64)]:
            with self.subTest(key=key), self.assertRaises(ValueError):
                evidence.render([dict(self.samples[0], **{key:value}), *self.samples[1:]], self.resources)

    def test_aliases_and_variant_substitution(self):
        catalog = evidence.CAT
        suites = catalog['suites']
        keys = [catalog['cases'][case]['sha256'] for case in suites['regression']]
        self.assertEqual((len(keys), len(set(keys))), (73, 69))
        for suffix, mask in [('wide', 'sparse-mask'), ('dense', 'dense-mask')]:
            variant = set(suites[f'complex-{suffix}-distinct'])
            changed = f'bi-dependency-co-use-{suffix}-distinct'
            self.assertEqual(variant ^ set(suites['complex']), {'bi-dependency-co-use', changed})
            trace, = [t for t in matrix.read('dispatch.tsv') if t['case'] == changed]
            self.assertIn(mask, trace['dispatches'].split(','))
