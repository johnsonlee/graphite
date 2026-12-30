import csv
import hashlib
import json
import re
import tempfile
import unittest
from pathlib import Path
from statistics import mean
from unittest.mock import patch

from build import ROOT, build
from model import ARMS, QUERIES, change, load_data


class ReportTest(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.tmp = Path(temporary.name)
        self.data = load_data(ROOT / 'data/apk.json')
        self.source = self.tmp / 'input.json'
        self.output = self.tmp / 'report'

    def render(self, archive=None):
        self.source.write_text(json.dumps(self.data), encoding='utf-8')
        build(self.output, self.source, archive=archive)
        return [(self.output / path).read_text(encoding='utf-8') for path in ('index.html', 'zh/index.html')]

    def test_offline_site_navigation_and_data(self):
        en, zh = self.render()
        self.assertIn('lang="en"', en)
        self.assertIn('lang="zh-Hans"', zh)
        self.assertIn('href="zh/index.html"', en)
        self.assertIn('href="../index.html"', zh)
        self.assertIn('Query P95', en)
        self.assertIn('查询 P95', zh)
        self.assertEqual(load_data(self.output / 'data/apk.json'), self.data)
        self.assertFalse((self.output / 'archive').exists())
        for page, base in [(en, self.output), (zh, self.output/'zh')]:
            self.assertNotIn('archive/index.html', page)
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

    def test_pinned_archive_copied_byte_for_byte_and_linked(self):
        archive = self.tmp / 'original.html'
        previous = b'<!doctype html>\r\n<title>Previous report</title>\n'
        archive.write_bytes(previous)
        with patch('build.ARCHIVE_SHA256', hashlib.sha256(previous).hexdigest()):
            en, zh = self.render(archive)
        self.assertEqual((self.output / 'archive/index.html').read_bytes(), previous)
        self.assertIn('href="./archive/index.html"', en)
        self.assertIn('href="../archive/index.html"', zh)

    def test_invalid_archive_fails_before_writing(self):
        archive = self.tmp / 'changed.html'
        archive.write_bytes(b'<script>altered</script>')
        link = self.tmp / 'link.html'
        link.symlink_to(archive)
        for bad in (archive, link, self.tmp, self.tmp / 'missing'):
            with self.subTest(bad=bad), self.assertRaisesRegex(ValueError, 'archive'):
                self.render(bad)
            self.assertFalse(self.output.exists())

    def test_headline_and_colors_share_the_timing_threshold(self):
        metrics = self.data['series']['v3']
        # Exact boundary cases, tiny improvements and increases, and a tie.
        cases = [(0.2, 0.1), (0.1, 0.2), (0.444, 0.442), (0.5, 0.531),
                 (0.553, 0.549), (0.770, 0.705), (0.5, 0.5), (0.8, 0.899)]
        for case, (stable, main) in zip(QUERIES, cases):
            for arm, x in (('stable', stable), ('main', main), ('head', main)):
                for stat in ('p95', 'p50'):
                    cols = metrics[f'{case}.{stat}']
                    cols[arm] = [x] * len(cols[arm])
        en, zh = self.render()
        self.assertIn('lower P95 latency for 1 of 8 queries', en)
        self.assertIn('1 increased and 6 changed by less than 0.1 ms', en)
        self.assertIn('largest increase is 0.100 ms', en)
        self.assertIn('有 1 项 P95 下降。1 项上升，6 项变化小于 0.1 毫秒', zh)
        for page in (en, zh):
            table = page.split('id="v3-p95"',1)[1].split('</table>',1)[0]
            self.assertEqual(table.count('class="dcol lower"'), 1)
            self.assertEqual(table.count('class="dcol higher"'), 1)
            self.assertIn('−0.002', table)
            self.assertIn('+0.031', table)

    def test_tiny_increases_do_not_trigger_a_regression_callout(self):
        for case in QUERIES:
            cols = self.data['series']['v3'][case+'.p95']
            cols['main'] = [max(x, y) + 0.031 for x,y in zip(cols['stable'], cols['main'])]
            cols['stable'] = [x - 0.031 for x in cols['main']]
        en, zh = self.render()
        self.assertIn('8 changed by less than 0.1 ms', en)
        self.assertNotIn('largest increase', en)
        self.assertNotIn('增幅最大', zh)

    def test_overlapping_ranges_do_not_skew_headline_or_largest_increase(self):
        metrics = self.data['series']['v3']
        n = len(metrics['fanout.p95']['main'])
        for case in QUERIES:
            for arm in ARMS:
                metrics[case+'.p50'][arm] = [1] * n
                metrics[case+'.p95'][arm] = [5] * n
        metrics['fanout.p95']['main'] = [4] * (n-1) + [4 + 10*n]
        metrics['skew.p95']['main'] = [5.25] * n
        metrics['deep.p95']['main'] = [2] * (n-1) + [6]
        en, zh = self.render()
        self.assertIn('lower P95 latency for 0 of 8 queries', en)
        self.assertIn('1 increased and 5 changed by less than 0.1 ms', en)
        self.assertIn('remaining 2, the block ranges overlap or touch', en)
        self.assertIn('largest increase is 0.250 ms (Top 20 called classes)', en)
        self.assertIn('其余 2 项的各轮取值区间重叠或相接', zh)
        self.assertIn('增幅最大的是被调类 Top 20，增加 0.250 毫秒', zh)
        for page in (en, zh):
            row = page.split('data-key="v3/fanout.p95"', 1)[1].split('</tr>', 1)[0]
            self.assertIn('+9.000', row)
            self.assertNotIn('dcol higher', row)

    def test_comparison_identifies_the_measured_revision_and_links_only_the_source_copy(self):
        measured = self.data['revisions']['head']
        self.data['comparisonSource'] = {'measured': measured, 'commit': 'a'*40}
        en, zh = self.render()
        for page in (en, zh):
            self.assertNotIn('HEAD', page)
            self.assertIn(f'class="head">{measured[:8]}</th>', page)
            self.assertIn(f'main − {measured[:8]}', page)
            self.assertIn(f'title="{measured}"', page)
            self.assertNotIn(f'/commit/{measured}', page)
            self.assertIn('/commit/' + 'a'*40, page)

    def test_data_only_update_rebuilds_both_languages_and_csv(self):
        self.data['stableTag'] = 'v88.4.1'
        self.data.pop('comparisonSource', None)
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
            self.assertIn('main − dddddddd', page)
            self.assertNotIn('HEAD', page)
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
        self.assertEqual(float(rows[0]['Comparison dddddddd']), 552.1)
        self.assertEqual(float(rows[0]['main-dddddddd']), 33.15)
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
            lambda d: d['sizes'][0].append('private'),
            lambda d: d['sizes'][0].__setitem__(0, 'private'),
            lambda d: d['sizes'][1].__setitem__(1, d['sizes'][1][1] + 1),
            lambda d: d['revisions'].update(head='file:///home'),
            lambda d: d.update(comparisonSource=dict(measured=d['revisions']['head'],commit='file:///home')),
            lambda d: d.update(comparisonSource=dict(measured='invalid',commit='a'*40)),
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
