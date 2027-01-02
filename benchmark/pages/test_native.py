"""Exercise the native Android public schema independently of any real timings."""
import hashlib
import json
import tempfile
import unittest
from copy import deepcopy
from pathlib import Path

from native import ARMS, CASES, METADATA, UNSUPPORTED_V4, load_native, validate_native


class NativeTest(unittest.TestCase):
    def setUp(self):
        self.sources = {}
        self.data = dict(date='2026-12-30', stableTag='v2.19.0', writer='5'*40, writerHash='6'*64,
                         revisions={a: str(i)*40 for i, a in enumerate(ARMS)},
                         binaryHashes={a: str(i)*64 for i, a in enumerate(ARMS)},
                         signatures={}, groups={}, unsupported={})
        self.sample = dict(ready=1.1, elapsed=4.5, cpu=0.1, rss=200, **{k: [0.1]*20 for k in CASES})
        for family, original, ids in [('aar', 'aar-classes', ['lottie', 'picasso']), ('dex', 'apk', ['aegis', 'amaze'])]:
            self.data['unsupported'][family] = {'stable': UNSUPPORTED_V4}
            group = dict(counts={}, blocks=[{a: deepcopy(self.sample) for a in order}
                                           for order in [('head', 'main'), ('main', 'head')]])
            self.data['groups'][family] = group
            for key in ids:
                raw = hashlib.sha256(key.encode()).hexdigest()
                package = raw if family == 'aar' else hashlib.sha256((key+'.apk').encode()).hexdigest()
                self.sources[key] = dict(id=key, family=original, sha256=package)
                group['counts'][key] = dict(nodes=10, methods=5, edges=8)
                self.data['signatures'][key] = dict(inputSha256=raw, owners=3, methods=5, native='7'*64, control='7'*64)
        self.raw = json.dumps(list(self.sources.values())).encode()
        self.data['sources'] = hashlib.sha256(self.raw).hexdigest()

    def test_complete_two_or_three_reader_orders(self):
        self.assertIs(validate_native(self.data, self.sources), self.data)
        for family in ('aar', 'dex'):
            self.data['unsupported'][family] = {}
            self.data['groups'][family]['blocks'] = [
                {a: deepcopy(self.sample) for a in ARMS[i:]+ARMS[:i]} for i in range(len(ARMS))]
            self.assertEqual(validate_native(self.data, self.sources), self.data)

    def test_rejects_private_fields_raw_reasons_and_invalid_values(self):
        edits = [
            lambda d: d.update(host='local'),
            lambda d: d.update(writer='/tmp/private'),
            lambda d: d.update(date=None),
            lambda d: d.update(stableTag='v1.2.3/host'),
            lambda d: d['revisions'].update(main=d['revisions']['head']),
            lambda d: d['binaryHashes'].update(stable='unknown'),
            lambda d: d['unsupported']['dex'].update(stable='Error with /private/path'),
            lambda d: d['unsupported']['aar'].update(main=UNSUPPORTED_V4),
            lambda d: d['unsupported'].update(dex={}),
            lambda d: d['groups']['aar'].update(path='/home/example/private'),
            lambda d: d['groups']['aar']['counts'].pop('picasso'),
            lambda d: d['groups']['aar']['counts']['lottie'].update(private=1),
            lambda d: d['groups']['dex']['counts']['amaze'].update(edges=0),
            lambda d: d['groups']['dex']['counts']['amaze'].update(nodes=True),
            lambda d: d['signatures']['amaze'].update(inputSha256=self.sources['amaze']['sha256']),
            lambda d: d['signatures']['lottie'].update(inputSha256='a'*64),
            lambda d: d['signatures']['aegis'].update(control='9'*64),
            lambda d: d['signatures']['aegis'].update(methods=6),
            lambda d: d['signatures']['picasso'].update(owners=True),
            lambda d: d['signatures']['picasso'].update(user='private'),
            lambda d: d['groups']['aar']['blocks'].reverse(),
            lambda d: d['groups']['dex']['blocks'].pop(),
            lambda d: d['groups']['aar']['blocks'][0].update(stable=None),
            lambda d: d['groups']['aar']['blocks'][0]['main'].update(rss=float('nan')),
            lambda d: d['groups']['aar']['blocks'][0]['main'].update(cpu=float('inf')),
            lambda d: d['groups']['aar']['blocks'][0]['main'].update(ready=5),
            lambda d: d['groups']['aar']['blocks'][0]['main'].update(host='private'),
            lambda d: d['groups']['aar']['blocks'][0]['main']['nodes'].pop(),
            lambda d: d['groups']['aar']['blocks'][0]['main']['methods'].__setitem__(0, True),
        ]
        for index, edit in enumerate(edits):
            with self.subTest(index=index):
                data = deepcopy(self.data)
                edit(data)
                with self.assertRaises(ValueError):
                    validate_native(data, self.sources)

    def test_rejects_concealed_duplicate_key_and_mismatched_inventory_or_build(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            path = root/'native.json'
            raw = json.dumps(self.data)
            path.write_text(raw)
            (root/'sources.json').write_bytes(self.raw)
            base = {k: self.data[k] for k in METADATA}
            self.assertEqual(load_native(root, base, self.sources), self.data)
            with self.assertRaises(ValueError):
                load_native(root, dict(base, stableTag='v1.0.0'), self.sources)
            (root/'sources.json').write_bytes(self.raw+b' ')
            with self.assertRaises(ValueError):
                load_native(root, base, self.sources)
            (root/'sources.json').write_bytes(self.raw)
            path.write_text('{"date":"secret",'+raw[1:])
            with self.assertRaises(ValueError):
                load_native(root, base, self.sources)
