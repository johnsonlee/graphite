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
from model import subjects, differences, value, CONSTRUCTION, ARMS, QUERIES, change, load_data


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
                    self.assertIn(f'class="{arm}">{mean(cols[arm]):,.3f}', line)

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
            cols['head'] = [max(x, y) + 0.031 for x,y in zip(cols['stable'], cols['head'])]
            cols['stable'] = [x - 0.031 for x in cols['head']]
        en, zh = self.render()
        self.assertIn('8 changed by less than 0.1 ms', en)
        self.assertNotIn('largest increase', en)
        self.assertNotIn('增幅最大', zh)

    def test_overlapping_ranges_do_not_skew_headline_or_largest_increase(self):
        metrics = self.data['series']['v3']
        n = len(metrics['fanout.p95']['head'])
        for case in QUERIES:
            for arm in ARMS:
                metrics[case+'.p50'][arm] = [1] * n
                metrics[case+'.p95'][arm] = [5] * n
        metrics['fanout.p95']['head'] = [4] * (n-1) + [4 + 10*n]
        metrics['skew.p95']['head'] = [5.25] * n
        metrics['deep.p95']['head'] = [2] * (n-1) + [6]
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
            self.assertNotIn('>HEAD<', page)
            names = subjects(self.data, lambda english, chinese: english if page == en else chinese)
            self.assertIn(f'class="head">{names[1]}</th>', page)
            self.assertIn(differences(names)[1], page)
            self.assertIn(f'<code>{measured}</code>', page)
            self.assertNotIn(f'/commit/{measured}', page)
            self.assertIn('/commit/' + 'a'*40, page)

    def test_snapshot_dates_stay_with_the_measured_code_when_run_date_changes(self):
        self.data['date'] = '2031-03-10'
        for page in self.render():
            header, chart = page.split('<section class="decision">')
            self.assertIn('2031-03-10', header)
            chart = chart.split('</section>')[0]
            self.assertNotIn('2031-03-10', chart)
            self.assertEqual(re.findall(r'<b>([^<]+)</b><time datetime="([^"]+)">([^<]+)</time>', chart),
                             [('v2.19.0', '2026-11-16', '2026-11-16'),
                              ('PR #300', '2026-12-26', '2026-12-26'),
                              ('main', '2026-12-30', '2026-12-30')])
            self.assertRegex(chart, r'code snapshots \(KST\)|代码提交日期（韩国时间）')
            self.assertRegex(chart, r'2026-12-30</time><small>(Includes PR #300|已合入 #300)</small>')

    def test_data_only_update_rebuilds_both_languages_and_csv(self):
        self.data.pop('comparisonSource', None)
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
            names = subjects(self.data, lambda english, chinese: english if page == en else chinese)
            self.assertIn(differences(names)[1], page)
            self.assertNotIn('649bb717', page.split('id="sources"', 1)[0])
            self.assertNotIn('>HEAD<', page)
            for text in ('2031-03-10', '187.250','552.100','585.250','+364.850','−33.150'):
                self.assertIn(text, page)
        self.assertIn('lower P95 latency for 0 of 8 queries', en)
        self.assertIn('有 0 项 P95 下降', zh)
        self.assertNotIn('Other build jobs overlapped', en)
        self.assertNotIn('独立补测', zh)
        with (self.output / 'comparison.csv').open(encoding='utf-8-sig', newline='') as f:
            rows = list(csv.DictReader(f))
        self.assertEqual(rows[0]['metric'], 'fanout.p95')
        self.assertEqual(float(rows[0][subjects(self.data)[0]]), 187.25)
        self.assertEqual(float(rows[0][subjects(self.data)[1]]), 552.1)
        self.assertEqual(float(rows[0][differences(subjects(self.data))[0]]), -33.15)
        self.assertEqual(float(rows[0][differences(subjects(self.data))[1]]), 364.85)
        self.assertFalse(any(r['series']=='recheck' for r in rows))
        self.assertEqual(next(r for r in rows if r['metric']=='build-save')['unit'], 's')

    def test_construction_preserves_records_without_comparing_shared_or_disturbed_runs(self):
        en, zh = self.render()
        for page in (en, zh):
            section = page.split('id="build"')[1].split('</section>')[0]
            self.assertNotIn('dcol', section)
            self.assertNotIn('5%', section)
            self.assertNotIn('649bb717', section)
            names = subjects(self.data, lambda english, chinese: english if page == en else chinese)
            self.assertEqual(re.findall('<summary>(.*?)</summary>', section), [names[0], names[2]])
            self.assertEqual(section.count('<li>'), 9)
        with (self.output/'comparison.csv').open(encoding='utf-8-sig') as f:
            rows = [r for r in csv.DictReader(f) if r['raw value']]
        expected = [(scope, name, key, str(i+1), value(self.data['series'][scope], key, arm, i))
                    for scope in ('build','recheck')
                    for arm, name in zip(ARMS, [subjects(self.data)[i] for i in (0, 2, 2)])
                    for key in CONSTRUCTION
                    for i in range(len(self.data['series'][scope][key][arm]))]
        self.assertCountEqual([(r['series'],r['graph writer'],r['metric'],r['construction block'],
                           float(r['raw value'])) for r in rows], expected)
        self.assertTrue(all(not r[k] for r in rows for k in r if ' − ' in k))

    def test_exact_names_in_both_languages_and_every_csv(self):
        en, zh = self.render()
        english = ["v2.19.0", "PR #300", "main"]
        chinese = ["v2.19.0", "PR #300", "main"]
        for page, names in [(en, english), (zh, chinese)]:
            expected = names + [names[1]+' − '+names[i] for i in (2,0)]
            rows = re.findall(r'<tr data-.*?</tr>', page)
            self.assertGreater(len(rows), 400)
            for row in rows:
                self.assertEqual(re.findall(r'data-label="([^"]+)"', row), expected)
            for table in page.split('<table class="')[1:]:
                if table.startswith('sizes'):
                    continue
                self.assertEqual(re.findall(r'<th [^>]*>([^<]*)</th>', table.split('</thead>')[0])[1:], expected)
            visible = re.sub('<[^>]+>', '', page.split('id="sources"')[0])
            self.assertNotRegex(visible, r'(?i)\b(HEAD|rebase|record [HM])\b|main\.jar|#304|[a-f0-9]{40,}')
            for sha in self.data['revisions'].values():
                self.assertNotIn(sha[:8], visible)
            self.assertIn('PR #303', visible)
        for name in ('matrix','comparison','native'):
            with (self.output/(name+'.csv')).open(encoding='utf-8-sig') as stream:
                content = stream.read()
                self.assertNotRegex(content, r'(?i)\b(HEAD|rebase|record [HM])\b|main\.jar|#304|[a-f0-9]{40,}')
                for sha in self.data['revisions'].values():
                    self.assertNotIn(sha[:8], content)
                header = next(csv.reader(content.splitlines()))
            for label in english + [english[1]+' − '+english[i] for i in (2,0)]:
                self.assertEqual(header.count(label), 1)

    def test_overview_precedes_inventory_and_tracks_replacements(self):
        en, zh = self.render()
        for page in (en, zh):
            self.assertLess(page.index('class="lead"'), page.index('id="matrix"'))
            self.assertLess(page.index('id="matrix"'), page.index('id="inputs"'))
            self.assertIn('P95', page.split('id="matrix"')[0])
            self.assertIn('attributed to PR #300 alone' if page == en else '不能单独归因于 PR #300', page)
            before_sources = page.split('id="sources"')[0]
            self.assertNotRegex(before_sources, r'变基|合入(?! (?:PR )?#300)|首次提交|pre-rebase|after merging|PR base')
            self.assertEqual(page.split('<h1>')[0].count('<time '), 1)
            self.assertEqual(page.count('<time '), 4)
            self.assertLess(page.index('<time '), page.index('<h1>'))
            self.assertIn('P95', page.split('<thead>')[1].split('</thead>')[0])

    def test_summary_is_before_navigation_and_has_complete_apk_differences(self):
        for page in self.render():
            title, card = page.split('<section id="summary">')
            self.assertIn('</h1>', title)
            self.assertNotIn('<nav>', title)
            card, rest = card.split('</section>', 1)
            self.assertIn('<nav>', rest)
            self.assertRegex(title, r'GRAPHITE.*(SUMMARY|摘要)')
            self.assertRegex(title, r'无法判断|cannot isolate')
            self.assertEqual(title.count('<div class="reading">'), 3)
            for item in ('v2.19.0', 'PR #300', 'main', '13.53','10.94','9.52'):
                self.assertIn(item, title)
            self.assertRegex(card, r'<h2>(Comparison details|对照明细)</h2>')
            self.assertRegex(card, r'无法判定这项改动是否引入性能回退|cannot isolate a regression')
            self.assertIn('15/15', card)
            self.assertIn('12/15', card)
            for text in ('13.53', '10.94', '9.52', '−2.59', '−19.2%',
                         '+1.42', '+14.9%', '+1.16', '+12.1%'):
                self.assertIn(text, card)
            self.assertRegex(card, r'unsupported|缺测')
            self.assertRegex(card, r'Next step|下一步')

    def test_summary_recalculates_an_increase_a_tie_and_new_v4_data(self):
        self.data['buildInterference'] = False
        for arm, x in zip(ARMS, (200, 250, 250)):
            totals = self.data['series']['v3']['total']
            totals[arm] = [x]*len(totals[arm])
        v4 = self.data['series']['v4']
        for columns in v4.values():
            columns['stable'] = columns['head'][:]
        self.data['requests'] += len(v4['load']['stable'])*len(QUERIES)*(self.data['pressure']+3)
        for page in self.render():
            card = page.split('<section id="summary">')[1].split('</section>')[0]
            self.assertIn('+0.05', card)
            self.assertIn('+25.0%', card)
            self.assertIn('(0.0%)', card)
            self.assertRegex(card, r'common code baseline|同一代码基线')
            self.assertNotRegex(card, r'unsupported|缺测|建图性能未知|Build performance is unknown')

    def test_unknown_pins_do_not_inherit_descriptions(self):
        for arm in ARMS:
            old = self.data['revisions'][arm]
            self.data.pop('comparisonSource', None)
            self.data['revisions'][arm] = old[:8] + 'a'*32
            with self.assertRaisesRegex(ValueError, 'Unverified reader'):
                self.render()
            self.assertFalse(self.output.exists())
            self.data['revisions'][arm] = old
        self.data['stableTag'] = 'v88.4.1'
        with self.assertRaisesRegex(ValueError, 'Unverified reader'):
            self.render()

    def test_missing_reference_is_not_zero(self):
        for cols in self.data['series']['v4'].values():
            if 'stable' in cols:
                self.data['requests'] -= 184 * len(cols['stable']) if cols is self.data['series']['v4']['load'] else 0
                del cols['stable']
        en, zh = self.render()
        for page in (en, zh):
            row = page.split('data-key="v4/fanout.p95"',1)[1].split('</tr>',1)[0]
            self.assertIn('class="stable"><span class="na">N/A</span>', row)
            self.assertEqual(row.count('N/A'), 2)
        self.assertEqual(change(7, 0), (7, None))
        self.assertEqual(change(7, None), (None, None))

    def test_block_breach_visible_even_when_mean_falls(self):
        rss = self.data['series']['v3']['query-rss']
        n = len(rss['main'])
        rss.update(stable=[100]*n, head=[106]+[50]*(n-1))
        en, zh = self.render()
        self.assertIn(f"Query process peak RSS · {subjects(self.data)[1]} vs {subjects(self.data)[0]} · 1/{n}", en)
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

class DecisionPageTest(unittest.TestCase):
    def test_changed_totals_update_bar_lengths_values_and_csv_without_claiming_causality(self):
        with tempfile.TemporaryDirectory() as tmp:
            data = load_data(ROOT/'data/apk.json')
            source, out = Path(tmp)/'apk.json', Path(tmp)/'out'
            for arm, ms in zip(ARMS, (10000, 20000, 15000)):
                totals = data['series']['v3']['total']
                totals[arm] = [ms] * len(totals[arm])
            source.write_text(json.dumps(data))
            build(out, source)
            for lang in ('index.html', 'zh/index.html'):
                page = (out/lang).read_text()
                cover = page.split('<section class="decision">')[1].split('</section>')[0]
                self.assertRegex(cover, 'cannot isolate|无法判断')
                self.assertEqual(re.findall(r'width:([0-9.]+)%', cover),
                                 ['50.0000', '100.0000', '75.0000'])
                self.assertEqual(re.findall(r'<strong>([0-9.]+) ', cover), ['10.00','20.00','15.00'])
                self.assertNotIn('13.53', cover)
            with (out/'comparison.csv').open(encoding='utf-8-sig') as stream:
                row = next(r for r in csv.DictReader(stream) if r['series']=='v3' and r['metric']=='total')
            self.assertEqual([float(row[k]) for k in ('v2.19.0','PR #300','main','PR #300 − main',
                                                       'PR #300 − v2.19.0')], [10000,20000,15000,5000,10000])

    def test_missing_reader_partial_block_and_zero_time_stop_before_rendering(self):
        with tempfile.TemporaryDirectory() as tmp:
            source, out = Path(tmp)/'apk.json', Path(tmp)/'out'
            for mutation in ('reader','block','zero'):
                data = load_data(ROOT/'data/apk.json')
                totals = data['series']['v3']['total']
                if mutation == 'reader':
                    del totals['stable']
                elif mutation == 'block':
                    totals['head'].pop()
                else:
                    for times in totals.values():
                        times[:] = [0] * len(times)
                source.write_text(json.dumps(data))
                with self.subTest(mutation=mutation), self.assertRaises(ValueError):
                    build(out, source)
                self.assertFalse(out.exists())


class StageReportTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.data = load_data(ROOT/'data/apk.json')

    def render(self):
        path = self.root/'input.json'
        path.write_text(json.dumps(self.data))
        build(self.root/'site', path)
        return [(self.root/'site'/name).read_text() for name in ('index.html', 'zh/index.html')]

    def test_quick_view_has_three_stages_and_no_detail_tables(self):
        for html in self.render():
            preview, details = html.split('<details class="evidence">')
            self.assertNotIn('<table', preview)
            self.assertIn('<table', details)
            cover, writers, startup, queries = preview.split('<section class="stage">')
            self.assertEqual(cover.count('class="reading"'), 3)
            self.assertEqual(re.findall('<h3>(.*?)</h3>', writers), ['v2.19.0', 'main'])
            self.assertEqual(writers.count('class="observation '), 9)
            self.assertIn('0–300', writers)
            self.assertRegex(writers, 'no ranking|不作排名')
            self.assertRegex(writers, 'no independent writer|没有独立写入器')
            self.assertNotIn('phase-bar', writers)
            self.assertNotRegex(writers, 'faster|slower|更快|更慢')
            for part, pair in [(startup, ('load','through-first')), (queries, ('first','pressure'))]:
                data = self.data['series']['v3']
                maximum = max(mean(data[k][arm]) for k in pair for arm in ARMS)
                for key in pair:
                    plot = part.split(f'data-phase="{key}"')[1].split('</figure>')[0]
                    self.assertEqual(re.findall('<b>(.*?)</b>', plot), ['v2.19.0','PR #300','main'])
                    means = [mean(data[key][arm]) for arm in ARMS]
                    self.assertEqual(re.findall(r'<strong>([0-9.]+) ', plot), [f'{x/1000:.{3 if pair[0] == "load" else 2}f}' for x in means])
                    self.assertEqual(re.findall(r'width:([0-9.]+)%', plot), [f'{100*x/maximum:.4f}' for x in means])
            self.assertIn('P95', queries)
            self.assertIn('160', queries)

    def test_writer_bars_use_one_zero_based_scale_and_preserve_blocks(self):
        for html in self.render():
            chart = html.split('<figure class="writers">')[1].split('</figure>')[0]
            rows = chart.split('<div class="writer">')[1:]
            for row, arms in zip(rows, [('stable',), ('head', 'main')]):
                bars = re.findall(r'observation (\w+)"><span>[^<]+ (\d+)</span>.*?width:([\d.]+)%.*?<strong>([\d.]+) ', row)
                expected = []
                for scope in ('build', 'recheck'):
                    series = self.data['series'][scope]['build-save']
                    values = [series[arm][i]/1000 for i in range(len(series['stable'])) for arm in arms]
                    for n, seconds in enumerate(values, 1):
                        expected.append((scope, str(n), f'{100*seconds/300:.5f}', f'{seconds:.1f}'))
                self.assertEqual(bars, expected)

    def test_printable_details_have_every_table_and_language_switch(self):
        for prefix, switch, html in zip(('', 'zh/'), ('zh/', '../'), self.render()):
            detail = (self.root/'site'/prefix/'details.html').read_text()
            self.assertIn('href="details.html"', html)
            self.assertIn(f'href="{switch}details.html"', detail)
            self.assertIn('href="index.html"', detail)
            self.assertNotIn('class="stage"', detail)
            self.assertNotIn('class="evidence"', detail)
            self.assertNotRegex(detail, r'<details(?! open)')
            tables = r'<table\b.*?</table>'
            self.assertEqual(re.findall(tables, html, re.S), re.findall(tables, detail, re.S))
            self.assertGreater(detail.count('<table'), 0)

    def test_identical_times_remain_visible(self):
        for scope in ('build', 'recheck'):
            for times in self.data['series'][scope]['build-save'].values():
                times[:] = [350000] * len(times)
        for html in self.render():
            chart = html.split('<figure class="writers">')[1].split('</figure>')[0]
            self.assertIn('0–350', chart)
            self.assertEqual(chart.count('width:100.00000%'), 9)
            self.assertEqual(chart.count('<strong>350.0 '), 9)

    def test_reversal_ties_and_missing_repeat(self):
        self.data['series'].pop('recheck')
        self.data['series']['build']['build-save']['main'][0] = 130000
        self.data['buildInterference'] = False
        for key, values in [('load', (1000, 1000, 2000)), ('pressure', (2000, 3000, 3000))]:
            for arm, x in zip(ARMS, values):
                times = self.data['series']['v3'][key][arm]
                times[:] = [x]*len(times)
        en, zh = self.render()
        for page in (en, zh):
            _, writers, startup, queries = page.split('<section class="stage">')
            self.assertEqual(writers.count('class="observation '), 6)
            self.assertIn('130.0 ', writers)
            self.assertNotRegex(writers, 'overlapped|其他作业|补测|Independent repeat')
            startup, queries = startup.replace('\u00a0',' '), queries.replace('\u00a0',' ')
            self.assertRegex(startup, r'1.000 s shorter than main|比 main 少 1.000 秒')
            self.assertRegex(queries, r'1.00 s longer than v2.19.0|比 v2.19.0 多 1.00 秒')
            self.assertIn('0.0005', startup)
            self.assertIn('0.005', queries)

    def test_missing_or_zero_stage_never_renders_an_apparent_gain(self):
        for key in ('load','through-first','first','pressure'):
            for missing in (True, False):
                self.data = load_data(ROOT/'data/apk.json')
                columns = self.data['series']['v3'][key]
                if missing:
                    del columns['head']
                else:
                    columns['head'][0] = 0
                with self.subTest(key=key, missing=missing), self.assertRaises(ValueError):
                    self.render()
                self.assertFalse((self.root/'site').exists())
