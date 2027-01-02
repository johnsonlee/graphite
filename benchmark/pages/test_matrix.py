"""Contract tests for public multi-format reports and private collection."""
import csv
import re
import json
import shutil
import tempfile
import unittest
from pathlib import Path

import matrix
from model import subjects, differences
from build import ROOT, build
from collect_matrix import check_answer, run


class MatrixTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.out = Path(tmp.name)/'site'
        self.data = Path(tmp.name)/'data'
        self.data.mkdir()
        for name in ('matrix.json','sources.json','probes.json','native.json'):
            shutil.copyfile(ROOT/'data'/name,self.data/name)
        self.matrix = matrix.read(self.data/'matrix.json')

    def save(self, value, file='matrix.json'):
        (self.data/file).write_text(json.dumps(value))

    def test_bilingual_site_and_csv_follow_one_metric_update(self):
        for i,block in enumerate(self.matrix['groups']['jar']['blocks']):
            block['head']['edges'] = [i+n for n in reversed(range(1,21))]
            block['stable']['edges'] = [i+2 for _ in range(20)]
        self.save(self.matrix)
        build(self.out, matrix_dir=self.data)
        for file, title in [('index.html','Open-source inputs'),('zh/index.html','开源样本')]:
            html = (self.out/file).read_text(encoding='utf-8')
            self.assertIn(title,html)
            for p,value in [(95,'20.000'),(50,'11.000')]:
                row = html.split(f'data-input="jar/edges/p{p}"')[1].split('</tr>',1)[0]
                self.assertIn(f'class="head">{value}</td>',row)
            for source in matrix.read(self.data/'sources.json'):
                self.assertIn(source['name'],html)
                self.assertIn(source['url'],html)
            self.assertIn('DEX · Aegis Authenticator',html)
            self.assertIn('AAR · Airbnb Lottie Android',html)
            self.assertNotIn('data-input="dex/',html)
            self.assertNotIn('data-input="aar/',html)
        with (self.out/'matrix.csv').open(encoding='utf-8-sig') as stream:
            rows = [r for r in csv.DictReader(stream) if r['input']=='jar' and r['metric']=='edges.p95']
        self.assertEqual([float(r[subjects(self.matrix)[1]]) for r in rows],[19,20,21,20])
        self.assertEqual([float(r[differences(subjects(self.matrix))[1]]) for r in rows],[17]*4)
        self.assertEqual(matrix.read(self.out/'data/matrix.json'),self.matrix)

    def test_color_requires_separate_block_ranges_for_each_comparison(self):
        for i, block in enumerate(self.matrix['groups']['jar']['blocks']):
            # One outlier drives the mean up vs head. Every block is below stable.
            block['head']['methods'] = [[2, 3, 10][i]] * 20
            block['main']['methods'] = [3] * 20
            block['stable']['methods'] = [11] * 20
            # Ranges that just touch are inconclusive too, even with a large negative delta.
            block['head']['nodes'] = [[1, 2, 3][i]] * 20
            block['main']['nodes'] = [[3, 4, 5][i]] * 20
            block['stable']['nodes'] = [0.95] * 20
            block['head']['edges'] = [0.2] * 20
            block['main']['edges'] = [0.1] * 20
            block['stable']['edges'] = [0.21] * 20
            for key in ('cpu', 'rss'):
                block['main'][key] = 100
                block['head'][key] = [106, 105, 50][i]
        self.save(self.matrix)
        build(self.out, matrix_dir=self.data)
        for file, legend, warning in [('index.html', 'do not overlap or touch', 'over 5%'),
                                      ('zh/index.html', '既不重叠也不相接', '超过 5%')]:
            html = (self.out/file).read_text(encoding='utf-8')
            self.assertIn(legend, html.split('id="matrix"', 1)[1].split('data-input=', 1)[0])

            def row(metric):
                return html.split(f'data-input="jar/{metric}"', 1)[1].split('</tr>', 1)[0]

            for p in ('p50', 'p95'):
                methods = row('methods/' + p)
                self.assertIn('class="head">5.000</td>', methods)
                self.assertIn('class="dcol lower">-6.000</td>', methods)
                self.assertIn('class="dcol ">+2.000</td>', methods)
                self.assertIn('class="dcol ">-2.000</td>', row('nodes/' + p))
                self.assertIn('class="dcol higher">+1.050</td>', row('nodes/' + p))
                self.assertIn('class="dcol higher">+0.100</td>', row('edges/' + p))
                self.assertIn('class="dcol ">-0.010</td>', row('edges/' + p))
            for key in ('cpu', 'rss'):
                self.assertIn(f'-13.000<small class="warning"> {warning} 1/3', row(key))

    def test_rejects_partial_anonymous_or_invalid_measurements_before_rendering(self):
        bad = [
            lambda d: d['groups'].pop('apk'),
            lambda d: d.update(sources='0'*64),
            lambda d: d['groups']['classes']['counts'].update(secret={}),
            lambda d: d['groups']['mjs']['blocks'].pop(),
            lambda d: d['groups']['swiftpm']['blocks'][0]['main']['edges'].pop(),
            lambda d: d['groups']['swiftpm']['blocks'][0]['stable'].update(rss=True),
            lambda d: d['groups']['jar']['blocks'][0]['stable'].update(cpu=float('nan')),
            lambda d: d['groups']['jar']['blocks'][0]['stable'].update(path='/private'),
            lambda d: d['groups']['jar']['counts']['compress'].update(edges=0),
            lambda d: d['revisions'].update(head=d['revisions']['main']),
        ]
        for change in bad:
            data = matrix.read(ROOT/'data/matrix.json')
            change(data)
            self.save(data)
            with self.assertRaises(ValueError):
                build(self.out,matrix_dir=self.data)
            self.assertFalse(self.out.exists())

    def test_unverified_source_metadata_cannot_enter_public_pages(self):
        for patch in [dict(license='unknown'),dict(id='../bad'),dict(url='file:///private'),
                      dict(name='<script>'),dict(url='https://github.com@bad.example/a'),
                      dict(privatePath='/tmp'),dict(sha256='bad')]:
            rows = matrix.read(ROOT/'data/sources.json')
            rows[0].update(patch)
            self.save(rows,'sources.json')
            with self.assertRaises(ValueError):
                matrix.load_sources(self.data/'sources.json')

    def test_full_exact_response_required_and_one_graph_is_refused(self):
        counts = {'one':{'nodes':1},'two':{'nodes':2}}
        good = dict(columns=['graph','hits'],graphCount=2,rowCount=2,total=dict(value=2,relation='eq'),
                    rows=[{'graph':key,'hits':n,'$metadata':{'graphIds':[key]}} for key,n in [('one',1),('two',2)]])
        check_answer(good,'nodes',counts)
        for patch in [dict(graphCount=1),dict(nextOffset=2),dict(rowCount=2.0),
                      dict(rows=list(reversed(good['rows']))),dict(total=dict(value=2,relation='gte'))]:
            with self.assertRaises(ValueError):
                check_answer(dict(good,**patch),'nodes',counts)
        good['rows'][0]['hits'] = True
        with self.assertRaises(ValueError):
            check_answer(good,'nodes',counts)
        with self.assertRaisesRegex(ValueError,'multiple distinct'):
            run('/unused', {'only': self.data}, self.out)

    def test_native_rows_remain_separate_from_direct_build_failures_and_controls(self):
        data = matrix.read(self.data/'native.json')
        data['date'] = '2099-01-02'
        data['groups']['aar']['counts']['lottie']['nodes'] = 111111
        for index, block in enumerate(data['groups']['dex']['blocks']):
            block['head']['edges'] = [index+n for n in reversed(range(1, 21))]
            block['head']['rss'] = 120 if index else 103
            block['main']['rss'] = 100
            block['main']['edges'] = [3.0]*20
            block['main']['methods'] = [2.0]*20
            block['head']['methods'] = [1.0 if index else 7.0]*20
        self.save(data, 'native.json')
        build(self.out, matrix_dir=self.data)
        for file, title, note in [('index.html', 'Direct AAR and DEX', 'over 5%'),
                                  ('zh/index.html', '原生 AAR 与裸 DEX', '超过 5%')]:
            page = (self.out/file).read_text(encoding='utf-8')
            self.assertIn('<time datetime="2099-01-02">', page)
            prior, section = page.split('<section id="native-android">')
            self.assertIn('id="matrix"', prior)
            self.assertNotIn('data-native=', prior)
            self.assertIn(title, section)
            self.assertIn(data['writer'][:9], section)
            self.assertIn('111,111', section)
            self.assertIn('native.csv', section)
            self.assertIn('data/native.json', section)
            self.assertEqual(section.count('data-native='), 20)
            methods = section.split('data-native="dex/methods/p95"')[1].split('</tr>', 1)[0]
            self.assertIn('class="dcol ">+2.000</td>', methods)
            for metric, value in [('edges/p95','19.500'), ('edges/p50','10.500'), ('rss','111.500')]:
                row = section.split(f'data-native="dex/{metric}"')[1].split('</tr>', 1)[0]
                self.assertIn(f'class="head">{value}</td>', row)
                self.assertIn('class="stable">N/A</td>', row)
                self.assertIn('class="dcol">N/A</td>', row)
                if metric == 'rss':
                    self.assertIn(note+' 1/2', row)
        with (self.out/'native.csv').open(encoding='utf-8-sig') as stream:
            rows = [row for row in csv.DictReader(stream) if row['input']=='dex' and row['metric']=='edges.p95']
        self.assertEqual([float(r[subjects(self.matrix)[1]]) for r in rows], [19,20,19.5])
        self.assertEqual([float(r[differences(subjects(self.matrix))[0]]) for r in rows], [16,17,16.5])
        self.assertTrue(all(r[differences(subjects(self.matrix))[1]]==r[subjects(data)[0]]=='N/A' for r in rows))
        self.assertEqual(matrix.read(self.out/'data/native.json'),data)
        self.assertEqual(matrix.read(self.out/'data/matrix.json'),self.matrix)

    def test_native_change_in_reader_support_requires_three_rotating_blocks(self):
        data = matrix.read(self.data/'native.json')
        data['unsupported']['aar'] = {}
        sample = data['groups']['aar']['blocks'][0]['main']
        data['groups']['aar']['blocks'] = [{arm: sample for arm in matrix.ARMS[i:]+matrix.ARMS[:i]} for i in range(3)]
        self.save(data, 'native.json')
        build(self.out, matrix_dir=self.data)
        page = (self.out/'index.html').read_text(encoding='utf-8')
        self.assertNotIn('N/A', page.split('data-native="aar/cpu"')[1].split('</tr>',1)[0])
        self.assertIn('N/A', page.split('data-native="dex/cpu"')[1].split('</tr>',1)[0])

    def test_summary_counts_strict_directions_without_counting_ties(self):
        for i, group in enumerate(self.matrix['groups'].values()):
            for block in group['blocks']:
                for key in ('methods','edges'):
                    block['head'][key] = [10]*20
                    block['main'][key] = [10]*20
                    block['stable'][key] = [10]*20
                if i == 0:
                    block['main']['edges'] = [9]*20
                if i < 2:
                    block['main']['methods'] = [11]*20
        self.save(self.matrix)
        build(self.out, matrix_dir=self.data)
        for file in ('index.html','zh/index.html'):
            page = (self.out/file).read_text()
            card = page.split('<section id="summary">')[1].split('</section>')[0]
            self.assertEqual(['1/15', '2/15', '0/15', '0/15'], re.findall(r'<strong>([0-9]+/15)</strong>', card))

    def test_unrecognized_probe_cannot_use_the_named_writer(self):
        data = matrix.read(ROOT/'data/probes.json')
        data['revision'] = 'b'*40
        self.save(data, 'probes.json')
        with self.assertRaisesRegex(ValueError, 'Unverified Android'):
            build(self.out, matrix_dir=self.data)
        self.assertFalse(self.out.exists())

    def test_rejects_unverified_native_data_before_writing_any_output(self):
        for change in (lambda d: d['signatures']['picasso'].update(error='private'),
                       lambda d: d.update(writer='a'*40),
                       lambda d: d.update(writerHash='a'*64),
                       lambda d: d['binaryHashes'].update(main='a'*64),
                       lambda d: d['groups']['aar']['blocks'][0].pop('head')):
            data = matrix.read(ROOT/'data/native.json')
            change(data)
            self.save(data, 'native.json')
            with self.assertRaises(ValueError):
                build(self.out, matrix_dir=self.data)
            self.assertFalse(self.out.exists())
