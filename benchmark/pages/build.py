"""Build static English and Chinese multi-graph reports without a network or JavaScript."""
import argparse
import csv
import hashlib
import json
import math
from html import escape
from pathlib import Path

import matrix
from model import CODE_DATES, DIRECT, POST, revision, differences, subjects, writer_groups, require, reader_context
from native import load_native
from model import (ARMS, CONSTRUCTION, DISPLAY_THRESHOLD_MS, METRICS, QUERIES, RESOURCES, STAGES,
                   change, load_data, timing_color, unit, value)

ROOT = Path(__file__).resolve().parent
REPO = 'https://github.com/johnsonlee/graphite'
ARCHIVE_SHA256 = '07d4ac3202168fef9173fb1c0db014a2c22f512cbfb0be43349b3e3018f55d71'


def number(x, digits=3, signed=False):
    return format(x, ('+' if signed and x else '') + f',.{digits}f').replace('-', '−')


def csv_report(data, path):
    names = subjects(data)
    deltas = differences(names)
    with path.open('w', newline='', encoding='utf-8-sig') as stream:
        writer = csv.writer(stream)
        writer.writerow(['series','metric','unit',*names,*deltas,
                         *[delta+' (% of subtracted value)' for delta in deltas],
                         'blocks','date','graph writer','construction block','raw value','interference'])
        for scope in ('v3','v4','build','recheck'):
            if scope not in data['series']:
                continue
            metrics = data['series'][scope]
            if scope in ('build', 'recheck'):
                for name, arms in writer_groups(data):
                    for i in range(len(metrics['build-save']['stable'])):
                        for arm in arms:
                            for key in CONSTRUCTION:
                                writer.writerow([scope,key,unit(key),*['']*7,1,data['date'],name,
                                                 i+1,value(metrics,key,arm,i),data['buildInterference']])
                continue
            for key in METRICS:
                stable, head, main = (value(metrics, key, a) for a in ARMS)
                ds, ps = change(head, stable)
                dm, pm = change(head, main)
                cells = [stable,head,main,dm,ds,pm,ps]
                writer.writerow([scope,key,unit(key),*['N/A' if x is None else round(x,6) for x in cells],
                                 len(metrics[key]['main']),data['date'],'Unrecorded','','',''])


class Report:
    def __init__(self, data, chinese):
        self.data = data
        self.series = data['series']
        self.zh = chinese
        self.names = subjects(data, self.t)
        self.labels = dict(zip(ARMS, self.names))
        self.base = '../' if chinese else './'

    def t(self, en, zh):
        return zh if self.zh else en

    def count(self, scope):
        return len(next(iter(self.series[scope].values()))['main'])

    def table(self, scope, keys, caption, *, block=None, bars=False):
        t = self.t
        deltas = differences(self.names)
        header = [caption, *self.names, *deltas]
        columns = ['', *ARMS, 'dcol', 'dcol']
        parts = [f'<table class="{"bars" if bars else "compare"}"><thead><tr>']
        for name, col in zip(header, columns):
            parts.append(f'<th scope="col" class="{col}">{escape(name)}</th>')
        parts.append('</tr></thead><tbody>')
        for key, label in keys.items():
            values = [value(self.series[scope], key, a, block) for a in ARMS]
            maximum = max(x for x in values if x is not None)
            parts.append(f'<tr data-key="{scope}/{key}"><th scope="row">{escape(label)}</th>')
            for arm, x, name in zip(ARMS, values, self.names):
                cell = '<span class="na">N/A</span>' if x is None else number(x)
                if bars and x is not None and maximum:
                    cell += f'<i aria-hidden="true" style="width:{x/maximum*100:.3f}%"></i>'
                parts.append(f'<td data-label="{name}" class="{arm}">{cell}</td>')
            for i, name in zip((2, 0), deltas):
                diff, pct = change(values[1], values[i])
                color = ''
                cell = '<span class="na">N/A</span>'
                if diff is not None:
                    if unit(key) == 'ms' and block is None:
                        samples = self.series[scope][key]
                        color = timing_color(diff, samples['head'], samples[ARMS[i]])
                    cell = number(diff, signed=True)
                    if pct is not None:
                        cell += f' <small>{number(pct, 2, True)}%</small>'
                parts.append(f'<td data-label="{name}" class="dcol {color}">{cell}</td>')
            parts.append('</tr>')
        parts.append('</tbody></table>')
        return ''.join(parts)

    def queries(self, scope, stat):
        t = self.t
        labels = {f'{k}.{stat}': t(*name) for k,name in QUERIES.items()}
        measure = t('First request', '首次请求') if stat == 'first' else stat.upper()
        return self.table(scope, labels, f'{scope} · {measure} · ' + t('ms','毫秒'), bars=stat=='p95')

    def summary(self, scope):
        t = self.t
        metrics = self.series[scope]
        faster = within = overlap = 0
        increases = []
        for query, label in QUERIES.items():
            key = query + '.p95'
            diff = value(metrics, key, 'head') - value(metrics, key, 'stable')
            color = timing_color(diff, metrics[key]['head'], metrics[key]['stable'])
            if color == 'lower':
                faster += 1
            elif color == 'higher':
                increases.append((diff, label))
            elif abs(diff) < DISPLAY_THRESHOLD_MS:
                within += 1
            else:
                overlap += 1
        slower = len(increases)
        text = t(f'Compared with {self.names[0]}, {self.names[1]} has lower P95 latency for {faster} of {len(QUERIES)} queries.',
                 f'与 {self.names[0]} 相比，{self.names[1]}的 {len(QUERIES)} 项查询中有 {faster} 项 P95 下降。')
        text += t(f' {slower} increased and {within} changed by less than {DISPLAY_THRESHOLD_MS} ms.',
                  f'{slower} 项上升，{within} 项变化小于 {DISPLAY_THRESHOLD_MS} 毫秒。')
        if overlap:
            text += t(f' For the remaining {overlap}, the block ranges overlap or touch.',
                      f'其余 {overlap} 项的各轮取值区间重叠或相接，无法判断快慢。')
        if slower:
            largest, label = max(increases, key=lambda item: item[0])
            name = t(*label)
            text += t(f' Among queries with separate ranges, the largest increase is {number(largest)} ms ({name}).',
                      f'在区间分离的查询中，增幅最大的是{name}，增加 {number(largest)} 毫秒。')
        return text

    def decision(self):
        t = self.t
        times = [value(self.series['v3'], 'total', a) / 1000 for a in ARMS]
        bars = []
        for arm, name, seconds in zip(ARMS, self.names, times):
            sha = self.data['revisions'][arm]
            date = CODE_DATES[sha]
            merged = t('Includes PR #300', '已合入 #300') if sha == POST else ''
            status = f'<small>{merged}</small>' if merged else ''
            bars.append(f'<div class="reading"><div><b>{name}</b><time datetime="{date}">{date}</time>{status}</div>'
                        f'<span><i style="width:{100 * seconds / max(times):.4f}%"></i></span>'
                        f'<strong>{seconds:.2f} {t("s","秒")}</strong></div>')
        return f"""<section class="decision">
<div class="kicker">GRAPHITE　 /　 PR #300　　 {t("SUMMARY","摘要")}</div>
<h1>{t("Did PR #300 introduce a slowdown?", "PR #300 是否引入性能回退？")}</h1>
<p class="answer">{t("These measurements cannot isolate the effect of PR #300.", "仅凭这组数据，无法判断。")}</p>
<p class="why">{t("PR #300 changes how benchmarks reuse baselines and rotate test order. The tested main already includes PR #300 and additional loading and query optimizations.", "PR #300 改的是基准复用和测试顺序。实测的 main 已合入 PR #300，还包含额外的加载与查询优化，因此无法单独判断 PR #300 的影响。")}</p>
<div class="plot"><h2>{t("Time from startup to the last verified response", "从启动到完成全部查询校验")}</h2>
<p>{self.data['graphs']} {t("large APK graphs · v3 · mean of","张大型 APK 图 · v3 ·")} {len(self.series['v3']['total']['head'])} {t("runs · lower is faster","轮平均 · 越短越快")}</p>
<p class="dates">{t("The dates beside the bars identify code snapshots (KST). The measurement date appears above.", "图中日期为代码提交日期（韩国时间），非测量日期。")}</p>
{"".join(bars)}
<p class="take">{t("The chart shows total time, not the cost of running the benchmark tool.", "这里测的是读图与查询的总耗时，不衡量基准工具节省了多少时间。")}</p></div>
<div class="nextstep"><b>{t("Next test","下一步")}</b>
<p>{t("Test the same code with and without PR #300. Verify baseline reuse separately.", "用同一份代码，分别在应用 PR #300 前后复测。另行检查缓存是否命中。")}</p></div>
</section>"""

    def phase_times(self, key):
        return [value(self.series['v3'], key, arm) / 1000 for arm in ARMS]

    def phase_chart(self, key, title):
        times = self.phase_times(key)
        pair = ('load', 'through-first') if key in ('load', 'through-first') else ('first', 'pressure')
        digits = 3 if pair[0] == "load" else 2
        maximum = max(x for metric in pair for x in self.phase_times(metric))
        bars = []
        for name, seconds in zip(self.names, times):
            width = 100 * seconds / maximum if maximum else 0
            bars.append(f'<div class="phase-bar"><b>{name}</b>'
                        f'<span aria-hidden="true"><i style="width:{width:.4f}%"></i></span>'
                        f'<strong>{seconds:.{digits}f} {self.t("s","秒")}</strong></div>')
        return f'<figure class="phase-chart" data-phase="{key}"><figcaption>{title}</figcaption>{"".join(bars)}</figure>'

    def phase_finding(self, key, label):
        t = self.t
        stable, candidate, main = self.names
        values = self.phase_times(key)

        def comparison(name, baseline):
            diff = values[1] - baseline
            digits = 3 if key == 'load' else 2
            threshold = 0.5 * 10 ** -digits
            if abs(diff) < threshold:
                return t(f'within {threshold} s of {name}', f'与 {name} 相差不到 {threshold} 秒')
            amount = f'{abs(diff):.{digits}f}'
            if diff > 0:
                return t(f'{amount} s longer than {name}', f'比 {name} 多 {amount} 秒')
            return t(f'{amount} s shorter than {name}', f'比 {name} 少 {amount} 秒')

        first, second = comparison(main, values[2]), comparison(stable, values[0])
        return t(f'{label} for {candidate} was {first} and {second}.',
                 f'{candidate} {label}{first}，{second}。')

    def writer_chart(self):
        t = self.t
        scopes = [('build', t('Original', '主测')), ('recheck', t('Repeat', '补测'))]
        maximum = max(ms for scope, _ in scopes if scope in self.series
                      for samples in self.series[scope]['build-save'].values() for ms in samples)
        limit = 50 * math.ceil(maximum / 50000)
        plots = []
        for name, arms in writer_groups(self.data, t):
            bars = []
            for scope, label in scopes:
                if scope not in self.series:
                    continue
                samples = self.series[scope]['build-save']
                observations = (samples[arm][i] for i in range(self.count(scope)) for arm in arms)
                for n, ms in enumerate(observations, 1):
                    seconds = ms / 1000
                    bars.append(f'<div class="observation {scope}"><span>{label} {n}</span>'
                                f'<span aria-hidden="true"><i style="width:{100*seconds/limit:.5f}%"></i></span>'
                                f'<strong>{seconds:.1f} {t("s","秒")}</strong></div>')
            count = t(f'{len(bars)} runs', f'{len(bars)} 次')
            plots.append(f'<div class="writer"><h3>{name}</h3><span>{count}</span>{"".join(bars)}</div>')
        caption = t(f'Time per run · 0–{limit} s · no ranking', f'每次建图耗时 · 0–{limit} 秒 · 不作排名')
        return f'<figure class="writers"><figcaption>{caption}</figcaption>{"".join(plots)}</figure>'

    def stages(self):
        t = self.t
        graphs = self.data['graphs']
        blocks = self.count('v3')
        requests = len(QUERIES) * self.data['pressure']
        clients = self.data['concurrency']
        context = t(f'{graphs} large APK graphs · v3 · mean of {blocks} runs',
                    f'{graphs} 张大型 APK 图 · v3 · {blocks} 轮平均')

        def page(index, title, finding, scope, chart, explanation):
            finding = finding.replace("多 ", "多\u00a0").replace("少 ", "少\u00a0")
            finding = finding.replace(" 秒", "\u00a0秒").replace(" s ", "\u00a0s ")
            return (f'<section class="stage"><div class="kicker">GRAPHITE　 /　 PR #300　　 {index:02d} / 03</div>'
                    f'<h2>{title}</h2><p class="finding">{finding}</p><p class="scope">{scope}</p>'
                    f'{chart}<p class="boundary">{explanation}</p></section>')

        issue = t('Other jobs overlapped construction. The timing data cannot establish a regression.',
                  '建图时有其他作业运行，无法判断建图性能是否回退。') if self.data['buildInterference'] else t(
            'There is no independent PR #300 writer measurement.', '没有 PR #300 独立写入器的测量结果。')
        build = page(1, t('Graph construction and save','建图与保存'), issue,
                     t(f'Each bar covers all {graphs} APKs. Run numbers identify records, not execution order. Page one excludes construction.',
                       f'每条横条表示构建并保存 {graphs} 张 APK 图的总耗时。编号仅区分记录，首页总耗时不含建图。'),
                     self.writer_chart(), t('PR #300 had no independent writer. Its runs used the main writer. The saved v3 files have no writer record.',
                                'PR #300 没有独立写入器，使用的是 main 写入器。首页所用的 v3 存量图没有写入器记录。'))
        loading = page(2, t('Startup and loading','启动与加载'),
                       self.phase_finding('load', t('Time to ready','加载至就绪耗时')), context,
                       self.phase_chart('load', t('Startup to ready','启动至服务就绪')) +
                       self.phase_chart('through-first', t('Startup through the first batch','启动至首轮请求全部完成')),
                       t('Separate processes measure these intervals. Only the second is part of the page-one run. '
                         'Do not add the two times. Differences use unrounded data.',
                         '两项分进程测量，不能相加。第二项包含启动时间，计入首页全程。差值按原始值计算。'))
        query = page(3, t('Query execution','查询执行'),
                     self.phase_finding('pressure', t('The pressure phase','压力阶段耗时')),
                     context + t(f' · {clients} clients', f' · {clients} 个并发客户端'),
                     self.phase_chart('first', t(f'First batch · one request per query ({len(QUERIES)} total)',
                                                 f'首轮 · 每种查询各发一次请求，共 {len(QUERIES)} 次')) +
                     self.phase_chart('pressure', t(f'After warm-up · {requests} requests',
                                                    f'预热后压力阶段 · 共 {requests} 次请求')),
                     t('The first batch is included in the preceding startup chart. The total also includes warm-up and checks. '
                       'P95 describes individual request latency and cannot be added to phase times.',
                       '首轮已计入上一页的第二张图。首页全程还包含预热与校验。P95 描述单次请求的延迟分布，不能与阶段耗时相加。'))
        return build + loading + query

    def overview(self, public):
        t = self.t
        graphs = self.data['graphs']
        seconds = t('s', '秒')
        heading = t(f'{graphs} large APKs · Mean time from startup through the final response and checks',
                    f'{graphs} 张大型 APK 图 · 从启动到全部响应和校验完成的平均耗时')
        rows = []
        for scope in ('v3', 'v4'):
            times = [value(self.series[scope], 'total', arm) for arm in ARMS]
            cells = []
            for name, timing in zip(self.names, times):
                text = t('N/A · unsupported', '不支持，缺测') if timing is None else f'{number(timing / 1000, 2)} {seconds}'
                cells.append(f'<div><dt>{name}</dt><dd>{text}</dd></div>')
            for name, i in zip(differences(self.names), (2, 0)):
                delta, pct = change(times[1], times[i])
                text = t('N/A', '无法比较') if delta is None else f'{number(delta / 1000, 2, True)} {seconds}'
                if pct is not None:
                    text += f' ({number(pct, 1, True)}%)'
                cells.append(f'<div><dt>{name}</dt><dd>{text}</dd></div>')
            rows.append(f'<div class="totals"><b>{scope}</b><dl>{"".join(cells)}</dl></div>')
        finding = t(
            'PR #300 reuses local benchmark baselines and interleaves three builds in fresh tests. '
            'Without a common code baseline these results cannot isolate a regression caused by PR #300.',
            'PR #300 引入本地基准复用和三方交错测试。缺少同一代码基线的对照，无法判定这项改动是否引入性能回退。')
        caution = t('Historical diagnostics only. These runs establish neither cache hits nor performance acceptance. ',
                    '历史诊断数据无法证明缓存命中或性能验收通过。')
        if self.data['buildInterference']:
            caution += t('<strong>Build performance is unknown</strong> because other jobs overlapped. ',
                         '<strong>建图性能未知</strong>，测量受其他作业干扰。')
        action = t('Retest with and without PR #300 on the same code baseline, then verify cache hits separately.',
                   '在同一代码基线上分别启用和移除 PR #300 的改动复测，另行核对缓存命中。')
        return (f'<section id="summary"><h2>{t("Comparison details","对照明细")}</h2>'
                f'<p class="lead">{finding}</p><p>{heading}</p>{"".join(rows)}'
                f'<p class="public-result">{matrix.overview(public, t)}</p>'
                f'<p class="next">{caution}<strong>{t("Next step","下一步")}</strong> · {action}</p></section>')

    def measurements(self, scope):
        t = self.t
        n = self.count(scope)
        parts = []
        for stat, rank in [('p95',19),('p50',10)]:
            q = stat.upper()
            key = scope+'-'+stat
            text = t(f'For each query, sort the 20 full response times in each block, take sample {rank} and average over {n} blocks.',
                     f'每轮将同一查询的 20 次完整响应耗时升序排列，取第 {rank} 个，再对 {n} 轮取平均。')
            parts += [f'<section id="{key}"><h2>{scope} · {t("Query","查询")} {q} · {t("ms","毫秒")}</h2>',
                      f'<p class="explain">{text}</p>']
            if stat == 'p95':
                parts.append('<p class="note">'+t('Bars show the means within each row. Negative differences indicate a lower mean for the first named reader.',
                                                  '横条对比同一行的均值。差值为负表示减号左侧读取版本的平均耗时更短。')+'</p>')
                parts.append(matrix.timing_note(t))
            parts.append(self.queries(scope, stat))
            parts.append('<details><summary>'+t(f'Show {q} by block', f'展开各轮 {q}')+'</summary>')
            labels = {f'{k}.{stat}':t(*name) for k,name in QUERIES.items()}
            for i in range(n):
                caption = t(f'Block {i+1}',f'第 {i+1} 轮')
                parts += [f'<details class="case"><summary>{caption}</summary>',
                          self.table(scope,labels,f'{scope} · {q} · {caption} · ms',block=i),'</details>']
            parts.append('</details></section>')

        parts += [f'<section id="{scope}-load"><h2>'+t('Load and startup · means','加载与启动 · 阶段均值')+'</h2>',
                  '<p class="explain">'+t('Readiness and time through the first batch use separate processes. Total time includes warm-up and validation.',
                                          '加载就绪与启动至首轮完成分别使用新进程测量，不能相加。总耗时包含预热和校验间隙。')+'</p>',
                  self.table(scope,{k:t(*v) for k,v in STAGES.items()},scope + t(' · Startup · ms',' · 启动 · 毫秒')),
                  '<details><summary>'+t('First request means','每种查询首次请求的均值')+'</summary>',
                  self.queries(scope,'first'),'</details></section>',
                  f'<section id="{scope}-usage"><h2>'+t('CPU time and peak memory','CPU 与峰值内存')+'</h2>',
                  self.usage(scope, RESOURCES), '</section>']
        return ''.join(parts)

    def usage(self, scope, labels):
        t = self.t
        metrics = self.series[scope]
        body = self.table(scope,{k:t(*name)+' · '+unit(k) for k,name in labels.items()},
                          scope + t(' · CPU / RSS · s / MiB',' · CPU / RSS · 秒 / MiB'))
        # Report individual breaches even if paired means hide them.
        breaches = []
        for key, names in labels.items():
            if key == 'build-save':
                continue
            for arm, ref in (('head','main'), ('head','stable')):
                if ref not in metrics[key]:
                    continue
                pairs = zip(metrics[key][arm],metrics[key][ref])
                count = sum(x > 1.05*y for x,y in pairs)
                if count:
                    breaches.append(f'{t(*names)} · {self.labels[arm]}{t(" vs ", " 相比 ")}'
                                    f'{self.labels[ref]} · {count}/{self.count(scope)}')
        if breaches:
            body += '<p class="note warning">'+t('Blocks above the 5% limit','超过 5% 上限的轮次')+' &nbsp; '+ ' · '.join(breaches)+'</p>'
        else:
            body += '<p class="note">'+t('No measured CPU or RSS increase exceeded 5% in any block.',
                                          '实测各轮 CPU 和 RSS 增幅均未超过 5%。')+'</p>'
        return body

    def build_results(self):
        t = self.t
        parts = ['<section id="build"><h2>'+t('Graph construction and save','建图保存')+'</h2>']
        parts.append('<p>' + t(
            'One JVM per APK. Repeated observations within a block use the same writer and are listed without implying execution order. '
            'Each record covers all five builds and saves. Peak RSS is the largest process peak.',
            '每个 APK 启动一个 JVM。同一轮内同一写入器的多次测量列在一起，排列不代表执行顺序。'
            '每条记录覆盖五个 APK 的建图和保存，峰值 RSS 取各进程峰值中的最大值。') + '</p>')
        if self.data['buildInterference']:
            parts.append('<p class="warning">'+t(
                'Other build jobs overlapped construction. Only raw observations are available. No version effect can be established.',
                '建图期间有其他编译作业运行。这里只保留原始观测，无法判断版本差异。')+'</p>')
        for name, arms in writer_groups(self.data, t):
            parts.append(f'<details><summary>{name}</summary>')
            for scope, title in [('build', t('Original run','主测')), ('recheck', t('Independent repeat','独立补测'))]:
                if scope not in self.series:
                    continue
                parts.append(f'<h3>{title}</h3><ul>')
                for i in range(self.count(scope)):
                    label = t(f'Block {i+1}', f'第 {i+1} 轮')
                    for arm in arms:
                        cells = [f'{t(*metric)} {value(self.series[scope], key, arm, i)} {unit(key)}'
                                 for key, metric in CONSTRUCTION.items()]
                        parts.append(f'<li>{label} · {" · ".join(cells)}</li>')
                parts.append('</ul>')
            parts.append('</details>')
        return ''.join(parts) + '</section>'

    def scales(self):
        t = self.t
        labels = [t('Nodes', '节点数'), t('v3 edges', 'v3 关系数'), t('v4 edges', 'v4 关系数')]
        columns = ''.join(f'<th scope="col">{label}</th>' for label in labels)
        sizes = ''.join('<tr>' + ''.join(f'<td>{n:,}</td>' for n in row) + '</tr>' for row in self.data['sizes'])
        return ('<details><summary>' + t('Graph sizes only · private inputs', '非公开样本 · 仅展示图规模')
                + '</summary><table class="sizes"><thead><tr>' + columns + '</tr></thead><tbody>'
                + sizes + '</tbody></table></details>')

    def html(self, inputs, native, include_archive=False, *, detailed=False):
        t, d = self.t, self.data
        lang = t('en','zh-Hans')
        filename = 'details.html' if detailed else 'index.html'
        switch = t('zh/', '../') + filename
        title = t('Graphite PR #300 performance risk review','Graphite PR #300 性能风险评估')
        nav = [('matrix',t('Public v3 graphs','公开 v3 图')),('inputs', t('Sample list','样本清单')),
               ('native-android', t('AAR and DEX', 'AAR 与 DEX')),
               ('apk',t('Large APKs','大型 APK')),('v3-p95',t('Query P95','查询 P95')),('v3-p50',t('Query P50','查询 P50')),
               ('v3-load',t('Startup','加载与启动')),('v3-usage',t('CPU and RSS','CPU 与内存')),
               ('build',t('Build and save','建图保存')),('v4',t('v4 graphs','v4 图')),
               ('method',t('Method','测量方法'))]
        links = ''.join(f'<a href="#{key}">{label}</a>' for key,label in nav)
        refs = d['revisions']
        revisions = ' · '.join(f'{self.labels[arm]} <code>{sha}</code>' for arm, sha in refs.items())
        if 'comparisonSource' in d:
            source = d['comparisonSource']['commit']
            label = t('Matching backend, CLI and frontend for ', '后端、CLI 和前端源码相同的提交对应 ')
            revisions += f' · <a href="{REPO}/commit/{source}">{label}{self.names[1]} · {source}</a>'
        public = inputs[0]
        dates = [(t('Public graphs', '公开图'), public['date']),
                 ('AAR / DEX', native['date']), (t('Large APKs', '大型 APK'), d['date'])]
        if len({day for _, day in dates}) == 1:
            dates = [('' if detailed else t('Measurement date', '测量日期'), d['date'])]
        date_line = ' · '.join(f'{label} <time datetime="{day}">{day}</time>' for label, day in dates)
        public_refs = ''.join(
            f'<li>{name} · <code>{public["revisions"][arm]}</code> · SHA-256 '
            f'<code>{public["binaryHashes"][arm]}</code></li>'
            for arm, name in zip(ARMS, subjects(public, t)))
        archive_link = ''
        if include_archive:
            archive_link = f'<a href="{self.base}archive/index.html">{t("Previous report","历史报告")}</a>'
        description = t(
            f'{d["graphs"]} graphs · {d["nodes"]:,} nodes · {d["concurrency"]} clients · {d["requests"]:,} verified responses',
            f'{d["graphs"]} 张图 · {d["nodes"]:,} 个节点 · {d["concurrency"]} 客户端并发 · {d["requests"]:,} 次完整响应通过校验')
        v4 = self.series['v4']['load']
        note = ''
        if 'stable' not in v4:
            note = t(f'{self.names[0]} rejected the v4 node header. Its timings are unavailable.',
                     f'{self.names[0]} 拒绝读取 v4 节点文件，无法在这批图上测量。')
        edges = d['edges']
        explain = t(
            f'The v3 set has {edges["v3"]:,} relationships and the v4 set has {edges["v4"]:,}. Compare revisions within each set.',
            f'v3 图有 {edges["v3"]:,} 条关系，v4 图有 {edges["v4"]:,} 条。请在同一批图内比较。')
        format_note = t(
            'A reader upgrade can use existing v3 graphs. Files are versioned independently. A class literal selects node format 4. A stored fact inventory selects metadata format 4. Extra relationships sharing endpoints use a separate file and manifest format 2. A file header change alone cannot recover data missing from an older graph.',
            '先升级读取端即可继续使用 v3 旧图。各文件独立标记版本。含类常量时节点文件使用 v4，保存额外事实时元数据使用 v4，同端点的额外关系另存并使用清单格式 2。只改文件头无法补回旧图缺失的信息。')
        method = [
            t('Each request targets the entire graph set. The client reads the full HTTP response before checking each result. The Activity projection stops at its limit. A zero-match result is a negative control.',
              '每次请求指定全部图。客户端读完整个 HTTP 响应后校验结果。Activity 投影达到行数上限即返回，零匹配用作负对照。'),
            t('One first request and two warm-ups per query are excluded from pressure percentiles. Each interleaved block has equal weight. Differences use unrounded values.',
              '每种查询首轮 1 次、预热 2 次，均不计入压力请求分位数。各交错区组等权，差值按未舍入数据计算。'),
            t('CPU is user plus system time. Peak RSS includes non-heap memory. The query process includes startup. The 5% resource limits apply independently. Build JVMs use an 8 GiB heap limit.',
              'CPU 为用户态与内核态时间之和。峰值 RSS 包含非堆内存。查询进程包含启动阶段。CPU 与 RSS 分别按 5% 上限检查。建图 JVM 堆上限为 8 GiB。'),
            t('Graph files were read before starting each server. This diagnostic does not test cold disks, live graph replacement or saturation. It does not grant performance sign-off.',
              '启动服务前预读图文件。本次诊断未测冷盘、在线换图或饱和吞吐，不能替代正式性能验收。'),
        ]
        if detailed:
            title = t('Detailed results', '详细结果')
            intro = f'<h1>{title}</h1></header><nav><a href="index.html">{t("Overview","返回速览")}</a></nav>'
            end = ''
        else:
            intro = (self.decision() + '</header>' + self.stages()
                     + f'<div class="links"><a href="details.html">{t("Printable detailed results","打印全部明细")}</a></div>'
                     + '<details class="evidence"><summary>'
                     + t('Detailed results, methods and sources','展开数据明细、测量方法与来源') + '</summary>')
            end = '</details>'
        page = f'''<!doctype html>
<html lang="{lang}"><head>
<meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'self' 'unsafe-inline'; base-uri 'none'; form-action 'none'">
<title>Graphite · {title}</title>
<link rel="stylesheet" href="{self.base}style.css">
<link rel="alternate" hreflang="{t('zh-Hans','en')}" href="{switch}">
</head><body><main>
<header>
<div class="meta"><a class="brand" href="{REPO}">GRAPHITE</a>
<span>{date_line}</span>
<a class="language" href="{switch}" lang="{t('zh-Hans','en')}">{t('简体中文','English')}</a>
<a href="{self.base}matrix.csv" download>{t('Inputs CSV','各格式 CSV')} ↓</a>
<a href="{self.base}native.csv" download>AAR / DEX CSV ↓</a>
<a href="{self.base}comparison.csv" download>{t('APK CSV','大型 APK CSV')} ↓</a></div>
{intro}
{self.overview(public)}
{reader_context(t)}
<nav>{links}</nav>
{matrix.render(inputs,t,self.base)}
{matrix.render_native(native,inputs[1],t,self.base)}
<div id="apk" class="fine">
<h2>{t("Large Android graphs", "大型 Android 图")}</h2>
<p class="lead">v3 · {self.summary('v3')}</p>
<p class="explain">{description}</p>
<p>{t('The saved v3 and v4 graph writers are unrecorded. Construction records cannot identify who produced these files.', '存量 v3 和 v4 图均未记录写入器，无法从另测的建图记录确定这两批文件的来源。')}</p>
{self.scales()}</div>
{self.measurements('v3')}
{self.build_results()}
<div id="v4" class="fine"><h2>{t('Graphs written with v4 headers','使用 v4 文件头的图')}</h2>
<p class="explain">{note} {explain}</p>
<details><summary>{t('Why do file versions differ?', '为什么文件版本不同？')}</summary>
<p class="note">{format_note} <a href="{REPO}/blob/main/docs/webgraph-storage.md">{t('Storage format','存储格式')}</a></p></details></div>
{self.measurements('v4')}
<section id="method" class="fine"><h2>{t('Measurement scope','测量范围')}</h2>
<ul>{''.join(f'<li>{item}</li>' for item in method)}</ul></section>
<footer><details id="sources"><summary>{t('Source details','来源明细')}</summary>
<h3>{t('Public and direct Android reader commits and binaries','公开图及 Android 原包图的读取端提交和二进制校验值')}</h3>
<ul>{public_refs}</ul>
<h3>{t('Direct Android graph writer','Android 原包图写入器')}</h3>
<p>{revision(native['writer'], t)} · <code>{native["writer"]}</code> · SHA-256 <code>{native["writerHash"]}</code></p>
<h3>{t('APK reader commits','APK 读取版本提交')}</h3><p>{revisions}</p>
</details><div class="links">
<a href="{self.base}data/apk.json">{t('Benchmark data','压测数据')} JSON</a>
<a href="{self.base}comparison.csv" download>{t('Comparison','三版对照表')} CSV</a>
{archive_link}
<a href="{REPO}/tree/main/benchmark/pages">{t('Reproduce this report','复现报告')}</a>
</div></footer>{end}</main></body></html>
'''
        return page.replace('<details', '<details open') if detailed else page


def build(output, source=ROOT/'data/apk.json', archive=None, matrix_dir=ROOT/'data'):
    data = load_data(source)
    inputs = matrix.load_matrix(matrix_dir)
    native = load_native(matrix_dir, inputs[0], inputs[1])
    # Validate every identity before creating any output, including the direct build probes.
    subjects(data)
    subjects(inputs[0])
    require(inputs[2]['revision'] == POST and native['writer'] == DIRECT
            and native['writerHash'] == '44f7d4c29d591058586e56fc42f6c33d310ea839c4a50ca19883ee4ede186bef',
            'Unverified Android writer or probe')
    if archive is not None:
        if archive.is_symlink() or not archive.is_file() or archive.stat().st_size > 1024 * 1024:
            raise ValueError('Expected a regular archive file of at most 1 MiB')
        previous = archive.read_bytes()
        if hashlib.sha256(previous).hexdigest() != ARCHIVE_SHA256:
            raise ValueError('Unexpected changes to the archived report')
    # Never package an existing directory with stray files or stale results.
    if output.is_symlink() or (output.exists() and any(output.iterdir())):
        raise ValueError('Use a new or empty output directory')
    output.mkdir(parents=True, exist_ok=True)
    for name in ('zh','data'):
        (output/name).mkdir()
    for chinese, file in [(False,'index.html'),(True,'zh/index.html')]:
        report = Report(data, chinese)
        for filename in ('index.html', 'details.html'):
            html = report.html(inputs, native, include_archive=archive is not None, detailed=filename == 'details.html')
            (output/file).with_name(filename).write_text(html, encoding='utf-8')
    if archive is not None:
        (output/'archive').mkdir()
        (output/'archive/index.html').write_bytes(previous)
    (output/'style.css').write_bytes((ROOT/'style.css').read_bytes())
    (output/'data/apk.json').write_text(json.dumps(data, sort_keys=True, indent=2)+'\n',encoding='utf-8')
    csv_report(data,output/'comparison.csv')
    matrix.write_csv(output/'matrix.csv', inputs[0])
    matrix.write_csv(output/'native.csv', native)
    (output/'data/native.json').write_text(json.dumps(native, indent=2, allow_nan=False)+'\n',encoding='utf-8')
    for name in ('sources.json','matrix.json','probes.json'):
        (output/'data'/name).write_bytes((matrix_dir/name).read_bytes())


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--data', type=Path, default=ROOT/'data/apk.json')
    parser.add_argument('--matrix-dir', type=Path, default=ROOT/'data')
    parser.add_argument('--archive', type=Path, help='Include the pinned historical Pages report')
    args = parser.parse_args()
    build(args.output,args.data,args.archive,args.matrix_dir)
