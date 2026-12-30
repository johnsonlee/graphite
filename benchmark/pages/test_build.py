import csv
import json
import re
import tempfile
import unittest
from pathlib import Path
from statistics import mean

from build import ROOT, build
from model import ARMS, change, load_data


class ReportTest(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.tmp = Path(temporary.name)
        self.data = load_data(ROOT / 'data/apk.json')
        self.source = self.tmp / 'input.json'
        self.output = self.tmp / 'report'

    def render(self):
        self.source.write_text(json.dumps(self.data), encoding='utf-8')
        build(self.output, self.source)
        return [(self.output / path).read_text(encoding='utf-8') for path in ('index.html', 'zh/index.html')]

    def test_static_site_navigation_data_and_archive(self):
        en, zh = self.render()
        self.assertIn('lang="en"', en)
        self.assertIn('lang="zh-Hans"', zh)
        self.assertIn('href="zh/index.html"', en)
        self.assertIn('href="../index.html"', zh)
        self.assertIn('Query P95', en)
        self.assertIn('查询 P95', zh)
        self.assertEqual(load_data(self.output / 'data/apk.json'), self.data)
        self.assertEqual((self.output / 'archive/index.html').read_bytes(),
                         (ROOT / 'archive/2026-10-15.html').read_bytes())
        for page, base in [(en, self.output), (zh, self.output/'zh')]:
            self.assertLess(page.index('id="v3-p95"'), page.index('id="v3-p50"'))
            self.assertNotIn('<script', page)
            for ref in re.findall(r'href="([^"]+)"', page):
                if ref.startswith('#'):
                    self.assertIn(f'id="{ref[1:]}"', page)
                elif not ref.startswith('https://'):
                    self.assertTrue((base / ref).is_file(), ref)
            for key, cols in self.data['series']['v3'].items():
                line = page.split(f'data-key="v3/{key}"',1)[1].split('</tr>',1)[0]
                for arm in ARMS:
                    self.assertIn(f'<td class="{arm}">{mean(cols[arm]):,.3f}', line)

    def test_data_only_update_rebuilds_both_languages_and_csv(self):
        self.data['stableTag'] = 'v88.4.1'
        self.data['revisions']['head'] = 'd' * 40
        self.data['date'] = '2031-03-10'
        self.data['buildInterference'] = False
        self.data['series'].pop('recheck', None)
        metrics = self.data['series']['v3']
        for key, cols in metrics.items():
            if key.endswith(('.p95','.p50')):
                for arm, value in zip(ARMS, (187.25, 552.1, 585.25)):
                    cols[arm] = [value]*len(cols[arm])
        en, zh = self.render()
        for page in (en, zh):
            for text in ('2031-03-10', 'v88.4.1','dddddddd','187.250','552.100','585.250','+398.000','+33.150'):
                self.assertIn(text, page)
        self.assertIn('lower P95 latency for 0 of 8 queries', en)
        self.assertIn('有 0 项 P95 下降', zh)
        self.assertNotIn('Other build jobs overlapped', en)
        self.assertNotIn('独立补测', zh)
        with (self.output / 'comparison.csv').open(encoding='utf-8-sig', newline='') as f:
            rows = list(csv.DictReader(f))
        self.assertEqual(rows[0]['metric'], 'fanout.p95')
        self.assertEqual(float(rows[0]['v88.4.1']), 187.25)
        self.assertEqual(float(rows[0]['main-stable']), 398)
        self.assertFalse(any(r['series']=='recheck' for r in rows))
        self.assertEqual(next(r for r in rows if r['metric']=='build-save')['unit'], 's')

    def test_missing_reference_is_not_zero(self):
        for cols in self.data['series']['v4'].values():
            if 'stable' in cols:
                self.data['requests'] -= 184 * len(cols['stable']) if cols is self.data['series']['v4']['load'] else 0
                del cols['stable']
        en, zh = self.render()
        for page in (en, zh):
            row = page.split('data-key="v4/fanout.p95"',1)[1].split('</tr>',1)[0]
            self.assertIn('<td class="stable"><span class="na">N/A</span>', row)
            self.assertEqual(row.count('N/A'), 2)
        self.assertEqual(change(7, 0), (7, None))
        self.assertEqual(change(7, None), (None, None))

    def test_block_breach_visible_even_when_mean_falls(self):
        rss = self.data['series']['v3']['query-rss']
        n = len(rss['main'])
        rss.update(stable=[100]*n, main=[106]+[50]*(n-1))
        en, zh = self.render()
        self.assertIn(f"Query process peak RSS · main vs {self.data['stableTag']} · 1/{n}", en)
        self.assertIn('超过 5% 上限的轮次', zh)

    def test_rejects_unpaired_unknown_and_inconsistent_inputs(self):
        broken = [
            lambda d: d.update(path='/private/anything'),
            lambda d: d.update(stableTag='<script>'),
            lambda d: d.update(requests=1),
            lambda d: d.update(graphs=1),
            lambda d: d['revisions'].update(head='file:///home'),
            lambda d: d['series']['v3']['load']['head'].pop(),
            lambda d: d['series']['v3'].pop('deep.p95'),
            lambda d: d['series']['v3']['load']['head'].__setitem__(0,float('nan')),
            lambda d: d['series']['v4']['deep.p50']['main'].__setitem__(0,1e12),
            lambda d: d['series']['build']['build-cpu'].pop('stable'),
        ]
        for mutation in broken:
            self.data = load_data(ROOT / 'data/apk.json')
            mutation(self.data)
            with self.subTest(mutation=mutation), self.assertRaises(ValueError):
                self.render()
            self.assertFalse(self.output.exists())

    def test_prevents_stray_files_being_published(self):
        self.output.mkdir()
        private = self.output/'private.log'
        private.write_text('private')
        with self.assertRaisesRegex(ValueError,'empty output'):
            self.render()
        self.assertEqual(list(self.output.iterdir()), [private])
