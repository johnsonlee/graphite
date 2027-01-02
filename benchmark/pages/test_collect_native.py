"""Offline collector checks. Do not start readers, JVMs or performance tests."""
import tempfile
import unittest
from copy import deepcopy
from pathlib import Path
from unittest.mock import patch

from collect_native import (ARMS, QUERIES, REJECTION, TWO_READERS, UNSUPPORTED_V4, audit_native,
                            compatibility, signature_proof, write)
from test_audit_matrix import COUNTS, sample_run


class NativeCollectionTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.graphs = {k: self.root/k for k in COUNTS}
        for graph in self.graphs.values():
            graph.mkdir()
            (graph/'graph.nodedata').write_bytes(b'GRN\x04')

    def test_unsupported_requires_exact_rejection_for_each_graph(self):
        def reject(_, graphs, folder):
            self.assertEqual(graphs, self.graphs)
            self.assertEqual(next(iter(graphs)), folder.name)
            folder.mkdir(parents=True)
            (folder/'server.log').write_text(message)
            raise ValueError('server exited, see log')

        with patch('collect_native.run', side_effect=reject) as mock:
            message = REJECTION
            result = compatibility('stable', self.graphs, self.root/'ok')
            self.assertEqual(result, {'stable': UNSUPPORTED_V4})
            self.assertEqual(mock.call_count, len(COUNTS))
            message = 'Error: missing graph'
            with self.assertRaisesRegex(ValueError, 'unclassified'):
                compatibility('stable', self.graphs, self.root/'other')
            message = REJECTION
            (self.graphs['beta']/'graph.nodedata').write_bytes(b'GRN\x03')
            with self.assertRaisesRegex(ValueError, 'header'):
                compatibility('stable', self.graphs, self.root/'mixed')
        with patch('collect_native.run', return_value={}):
            self.assertEqual(compatibility('stable', self.graphs, self.root/'supported'), {})
        with patch('collect_native.run', side_effect=ValueError('startup timeout')):
            with self.assertRaisesRegex(ValueError, 'timeout'):
                compatibility('stable', self.graphs, self.root/'timeout')

    def test_every_signature_matches_including_duplicate_owners(self):
        rows = [dict(owner='A', signature=sig) for sig in ('a', 'b')]
        with patch('collect_native.signatures', side_effect=[rows, rows[::-1]]):
            result = signature_proof('reader', 'graph', 'control', {'A'}, 'a'*64)
            self.assertEqual(result['native'], result['control'])
            self.assertEqual((result['methods'], result['owners']), (2,1))
        with patch('collect_native.signatures', side_effect=[rows, [rows[0]]*2]):
            with self.assertRaisesRegex(ValueError, 'differ'):
                signature_proof('reader', 'graph', 'control', {'A'}, 'a'*64)

    def test_native_receipts_and_audit_failures(self):
        # Use the same two-graph offline fixture as the three-reader audit.
        folder = self.root/'audit'
        paths = {'dex': {k: Path('/graphs')/k for k in COUNTS}}
        binaries = {a: Path('/bin')/a for a in ARMS}
        for arm in TWO_READERS[0]:
            sample_run(folder/'check'/'dex'/arm, arm)
        blocks = [{a: sample_run(folder/'dex'/str(i)/a, a, i) for a in order}
                  for i, order in enumerate(TWO_READERS)]
        plan = dict(clients=4, repeats=20, cases=QUERIES, orders={'dex': TWO_READERS},
                    unsupported={'dex': {'stable': UNSUPPORTED_V4}})
        write(folder/'plan.json', plan)
        data = dict(unsupported=plan['unsupported'], groups={'dex': dict(counts=COUNTS, blocks=blocks)})
        audit_native(folder, plan, data, paths, binaries)
        for change in (lambda b: b.reverse(), lambda b: b.pop(),
                       lambda b: b[0]['head']['methods'].pop(), lambda b: b[1]['main'].update(cpu=42)):
            altered = deepcopy(data)
            change(altered['groups']['dex']['blocks'])
            with self.assertRaises(ValueError):
                audit_native(folder, plan, altered, paths, binaries)
        (folder/'dex/1/main/pressure.jsonl').write_text('')
        with self.assertRaisesRegex(ValueError, 'incomplete'):
            audit_native(folder, plan, data, paths, binaries)
