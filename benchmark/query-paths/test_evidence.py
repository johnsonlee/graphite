import unittest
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
