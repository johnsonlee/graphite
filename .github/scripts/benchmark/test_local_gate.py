"""Deterministic protocol and arithmetic tests only. No performance evidence."""
import gzip
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import local_gate as gate


PINS = dict(head='a' * 40, main='b' * 40, stable='c' * 40, tag='v2',
            mergeBase='b' * 40, candidate='a' * 40, tree='d' * 40)
TREES = dict(head=PINS['tree'], main='e' * 40, stable='f' * 40)
CASES = [[f'case/{i}', f'query-{i}'] for i in range(73)]
SHA = '1' * 64


def arm(block, role, offset):
    resources = dict.fromkeys(gate.RESOURCES | gate.WALL, 100)
    resources['throughFirstUse.wallMs'] = 2000
    rows = []
    for stage, n in [('first-use', 1), ('warmup', 2), ('pressure', 20), ('isolated', 40)]:
        for seq in range(n * 73):
            case = seq // n if stage == 'isolated' else seq % 73
            end = (2000 if stage == 'first-use' else 3000 + offset) * 10**6 + seq - 72
            rows.append([stage, seq, case, 99 if case == 0 else 100, end])
    return dict(resources=resources, block=block, role=role, binarySha256=SHA,
                protocolSha256=gate.PROTOCOL, oracleSha256=SHA, identity=SHA, samples=rows)


def evidence():
    settings = dict(workload='regression', sourceInputs=[], catalogSha256=gate.digest(CASES),
                    controllerSha256=SHA, manifestSha256=SHA, environmentSha256=SHA, conditionsSha256=SHA)
    products = {role: dict(tree=tree, sha256=SHA, blocks=[]) for role, tree in TREES.items()}
    plan = dict(pins=PINS.copy(), formal=True, schedule=gate.SCHEDULE, settings=settings, products=products)
    refs = {key: PINS[key] for key in ('head', 'main', 'stable', 'tag')}
    return dict(plan=plan, observedRefs=dict(refs, changed=False), identity=SHA, oracleSha256=SHA,
                cases=CASES, arms=[arm(*item, i) for i, item in enumerate(gate.SCHEDULE)])


class GateTest(unittest.TestCase):
    def setUp(self):
        # A mock catalog can exercise the policy only inside this test process.
        policy = patch.multiple(gate, CATALOG=gate.digest(CASES), SOURCES=gate.digest([]))
        policy.start()
        self.addCleanup(policy.stop)

    def test_uploaded_gzip_to_complete_comparisons(self):
        with tempfile.TemporaryDirectory() as temp:
            path, result = Path(temp, 'receipt.gz'), Path(temp, 'report.json')
            path.write_bytes(gzip.compress(json.dumps(evidence()).encode()))
            with patch('sys.argv', ['gate', str(path), '--head', PINS['head'], '--output', str(result)]), \
                    patch('subprocess.check_output', return_value='f' * 40), \
                    patch('local_pins.resolve', return_value=(PINS, TREES)) as pins:
                gate.main()
            pins.assert_called_once_with(PINS['head'])
            report = json.loads(result.read_bytes())
            self.assertEqual(report['indeterminate'], [])
            rows = report['comparisons']
            self.assertEqual(len(rows), 2 * (73 * 5 + 11))
            self.assertTrue(all(row['status'] == 'within-limit' and row['paired'] == [0] * 6 for row in rows))
            self.assertEqual({row['reference'] for row in rows}, {'main', 'stable'})

    def test_indeterminate_results_are_separate_in_the_receipt_and_do_not_fail(self):
        with tempfile.TemporaryDirectory() as temp:
            path, result = Path(temp, 'receipt.gz'), Path(temp, 'report.json')
            data = evidence()
            data['arms'][2]['samples'][0][3] = 200
            path.write_bytes(gzip.compress(json.dumps(data).encode()))
            with patch('sys.argv', ['gate', str(path), '--head', PINS['head'], '--output', str(result)]), \
                    patch('subprocess.check_output', return_value='f' * 40), \
                    patch('local_pins.resolve', return_value=(PINS, TREES)):
                gate.main()
            report = json.loads(result.read_bytes())
            self.assertEqual(report['indeterminate'], [
                dict(reference=role, metric='first-use.case/0.requestMs') for role in ('main', 'stable')])


    def test_each_baseline_and_each_metric_blocks_independently(self):
        for key in ['pressure.case.p50Ms', 'pressure.case.p95Ms', 'isolated.case.p95Ms',
                    'first-use.case.requestMs', *gate.WALL, *gate.RESOURCES]:
            for reference in ('main', 'stable'):
                with self.subTest(key=key, reference=reference):
                    blocks = {r: [{key: 100 if r == reference else 110} for _ in range(6)] for r in TREES}
                    limit = 105 if key in gate.RESOURCES else 200
                    if key in ('loading.wallMs', 'pressure.wallMs'):
                        limit = 100
                    blocks['head'] = [{key: limit} for _ in range(6)]
                    if key == 'pressure.case.p95Ms':
                        for rows in blocks.values():
                            for row in rows:
                                row['pressure.case.p50Ms'] = 50
                    self.assertTrue(all(r['status'] == 'within-limit' for r in gate.compare(blocks)))
                    for row in blocks['head']:
                        row[key] += 0.001
                    failures = [r for r in gate.compare(blocks) if r['status'] == 'regression']
                    self.assertEqual([r['reference'] for r in failures], [reference])
                    self.assertAlmostEqual(failures[0]['delta'], limit - 100 + 0.001)
                    self.assertAlmostEqual(failures[0]['maximum'], limit - 100 + 0.001)

    def test_indeterminate_timing_cannot_excuse_a_resource_overrun(self):
        key, cpu = 'pressure.case.p50Ms', 'pressure.cpuSeconds'
        def blocks(times, usage):
            return [{key: t, cpu: u} for t, u in zip(times, usage, strict=True)]
        baseline = blocks([10, 11, 12, 13, 14, 15], [100] * 6)
        head = blocks([111, 112, 113, 114, 115, 116], [99, 99, 99, 99, 99, 136])
        stable = blocks([10] * 6, [101] * 6)
        rows = {(r['reference'], r['metric']): r for r in gate.compare(
            dict(main=baseline, head=head, stable=stable))}
        self.assertEqual(rows['main', key]['status'], 'indeterminate')
        self.assertEqual(rows['main', key]['baselineRange'], [10, 15])
        self.assertEqual(rows['main', key]['headRange'], [111, 116])
        self.assertEqual(rows['main', key]['paired'], [101] * 6)
        self.assertEqual(rows['main', cpu]['status'], 'regression')
        self.assertEqual(rows['stable', key]['status'], 'regression')
        self.assertEqual(rows['stable', cpu]['status'], 'within-limit')

    def test_query_intervals_use_the_larger_of_100ms_and_five_percent_at_both_ends(self):
        for base, limit in ((10, 110), (2000, 2100), (4000, 4200)):
            self.assertEqual(gate.latency_limit(base), limit)
        for key in ('first-use.a.requestMs', 'throughFirstUse.wallMs', 'pressure.a.p50Ms',
                    'isolated.a.p50Ms', 'isolated.a.p95Ms'):
            def decide(after):
                return gate.timing_verdict(key, [], [1200, 4000], after)
            self.assertEqual(decide([1100, 1300])['status'], 'within-limit')
            self.assertEqual(decide([4200, 4201])['status'], 'indeterminate')
            self.assertEqual(decide([4200.01, 4201])['status'], 'regression')
            result = decide([1400, 4150])
            self.assertEqual(result['pairedPassed'], [False, True])
            self.assertEqual((result['passLimitMs'], result['failLimitMs']), (1300, 4200))
            self.assertEqual(result['status'], 'indeterminate')

    def test_cheap_tail_uses_reference_specific_isolation_and_collision_limits(self):
        p50, p95, tail = 'pressure.a.p50Ms', 'pressure.a.p95Ms', 'isolated.a.p95Ms'
        def case(low, high, isolated):
            return {p50: low, p95: high, tail: isolated}
        blocks = dict(main=[case(49, 100, 20)] * 6, stable=[case(49, 100, 20)] * 5 + [case(50, 100, 20)],
                      head=[case(49, 350, 121)] * 6)
        rows = {(r['reference'], r['metric']): r for r in gate.compare(blocks)}
        self.assertEqual(rows['main', p95]['rule'], 'collision')
        self.assertEqual(rows['main', p95]['status'], 'within-limit')
        self.assertEqual(rows['main', tail]['status'], 'regression')
        self.assertEqual(rows['stable', p95]['rule'], 'query')
        self.assertEqual(rows['stable', p95]['status'], 'regression')
        for after, status in [([550, 600], 'within-limit'), ([600, 601], 'indeterminate'),
                              ([601, 602], 'regression')]:
            result = gate.timing_verdict(p95, blocks['main'], [100, 300], after)
            self.assertEqual((result['status'], result['failLimitMs']), (status, 600))

    def test_recompute_nearest_rank_with_out_of_order_completions(self):
        data = arm(0, 'main', 0)
        samples = data['samples']
        for i in range(20):
            samples[(3 + i) * 73 + 1][3] = 100 + i
        samples[219:1679] = reversed(samples[219:1679])
        values = gate.summarize(data, CASES)
        self.assertEqual(109, values['pressure.case/1.p50Ms'])
        self.assertEqual(118, values['pressure.case/1.p95Ms'])
        self.assertEqual(99, values['isolated.case/0.p95Ms'])
        self.assertEqual(100, values['isolated.case/1.p95Ms'])

    def test_threshold_crossing_keeps_matched_work_and_cannot_drop_samples(self):
        baseline, head = arm(0, 'main', 0), arm(0, 'head', 1)
        for item, latency in [(baseline, 105), (head, 95)]:
            for row in item['samples']:
                if row[0] == 'pressure' and row[2] == 1:
                    row[3] = latency
        before, after = gate.summarize(baseline, CASES), gate.summarize(head, CASES)
        self.assertEqual(before.keys(), after.keys())
        self.assertEqual(105, before['pressure.case/1.p50Ms'])
        self.assertEqual(95, after['pressure.case/1.p50Ms'])
        self.assertEqual(100, before['isolated.case/1.p95Ms'])
        del baseline['samples'][1719:]
        with self.assertRaisesRegex(ValueError, 'Incomplete isolated'):
            gate.summarize(baseline, CASES)
        baseline['protocolSha256'] = gate.OLD_PROTOCOL
        legacy = gate.summarize(baseline, CASES)
        self.assertNotIn('isolated.case/1.p95Ms', legacy)
        self.assertEqual(99, legacy['isolated.case/0.p95Ms'])

    def test_cannot_replay_or_substitute_other_inputs(self):
        data = evidence()
        plan, first = data['plan'], data['arms'][0]
        changes = [(plan['pins'], k, 'stale') for k in PINS] + [
            (plan, 'formal', False), (plan, 'schedule', gate.SCHEDULE[::-1]),
            (data, 'arms', data['arms'][:-1]), (data['observedRefs'], 'changed', True),
            (plan['products']['main'], 'tree', TREES['head']), (plan['settings'], 'sourceInputs', [{}]),
            (data, 'cases', CASES[::-1]), (first, 'role', 'head'), (first, 'binarySha256', 'f' * 64),
            (first, 'protocolSha256', SHA), (first, 'oracleSha256', '2' * 64),
            (first, 'identity', '3' * 64), (first, 'samples', data['arms'][1]['samples'])]
        for obj, key, bad in changes:
            with self.subTest(key=key), patch.dict(obj, {key: bad}), self.assertRaises(ValueError):
                gate.validate(data, PINS, TREES)

    def test_fail_closed_on_bad_requests_and_incomparable_or_invalid_metrics(self):
        for col, bad in [(0, 'warmup'), (1, 1), (2, 4), (3, float('nan')), (3, True),
                         (3, 0), (3, 70001), (4, -1)]:
            data = arm(0, 'head', 0)
            data['samples'][0][col] = bad
            with self.subTest(col=col), self.assertRaises(ValueError):
                gate.summarize(data, CASES)
        for key, bad in [('samples', []), ('resources', {}), ('resources', dict.fromkeys(gate.RESOURCES | gate.WALL, float('inf')))]:
            with self.assertRaises(ValueError):
                gate.summarize(dict(arm(0, 'head', 0), **{key: bad}), CASES)
        with self.assertRaisesRegex(ValueError, 'Incomparable'):
            list(gate.compare({'head': [{}], 'main': [{'isolated.case.p50Ms': 10}], 'stable': [{}]}))

    def test_bad_archive_never_passes(self):
        with tempfile.TemporaryDirectory() as temp, patch.object(gate, 'MAX_BYTES', 128):
            path = Path(temp, 'bad.gz')
            for raw in (b'bad', b'x' * 129, gzip.compress(b' ' * 257), gzip.compress(b'{"x":1,"x":2}')):
                path.write_bytes(raw)
                with self.assertRaises((ValueError, OSError)):
                    gate.read_evidence(path)


class SubmitTest(unittest.TestCase):
    def test_submission_preserves_checkout_and_updates_evidence_by_fast_forward(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)

            def git(*args):
                return subprocess.check_output(['git', *args], cwd=root, text=True).strip()

            git('init', '-q')
            git('config', 'user.name', 'Local test')
            git('config', 'user.email', 'test@example.invalid')
            git('commit', '-qm', 'product', '--allow-empty')
            head = git('rev-parse', 'HEAD')
            repo = root / 'remote.git'
            git('init', '-q', '--bare', str(repo))
            git('remote', 'add', 'origin', str(repo))
            script = root / 'submit-local.sh'
            script.write_bytes(Path(__file__).with_name(script.name).read_bytes())
            # Isolate Git transport from the gate CLI tested above.
            (root / 'local_gate.py').write_text('import sys\nassert sys.argv[2] == "' + head + '"')
            file = root / 'receipt'
            for i in (1, 2):
                file.write_text(str(i))
                subprocess.run(['bash', str(script), str(file), 'origin'], cwd=root, check=True, capture_output=True)
                source = 'refs/heads/benchmark-evidence/' + head
                self.assertEqual(git('--git-dir', str(repo), 'rev-list', '--count', source), str(i))
                self.assertEqual(git('--git-dir', str(repo), 'ls-tree', '--name-only', source), 'real64.json.gz')
                self.assertEqual(git('--git-dir', str(repo), 'show', source + ':real64.json.gz'), str(i))
                self.assertEqual(git('rev-parse', 'HEAD'), head)
