"""Build static English and Chinese multi-graph reports without a network or JavaScript."""
import argparse
import csv
import hashlib
import json
from html import escape
from pathlib import Path

import matrix
from native import load_native
from model import (ARMS, CONSTRUCTION, DISPLAY_THRESHOLD_MS, METRICS, QUERIES, RESOURCES, STAGES,
                   change, load_data, timing_color, unit, value)

ROOT = Path(__file__).resolve().parent
REPO = 'https://github.com/johnsonlee/graphite'
ARCHIVE_SHA256 = '07d4ac3202168fef9173fb1c0db014a2c22f512cbfb0be43349b3e3018f55d71'


def number(x, digits=3, signed=False):
    return format(x, ('+' if signed and x else '') + f',.{digits}f').replace('-', '−')


def csv_report(data, path):
    comparison = data['revisions']['head'][:8]
    with path.open('w', newline='', encoding='utf-8-sig') as stream:
        writer = csv.writer(stream)
        writer.writerow(['series','metric','unit',data['stableTag'],f'Comparison {comparison}','main',
                         'main-stable',f'main-{comparison}','main vs stable (%)',f'main vs {comparison} (%)','blocks'])
        for scope in ('v3','v4','build','recheck'):
            if scope not in data['series']:
                continue
            metrics = data['series'][scope]
            for key in METRICS if scope in ('v3','v4') else CONSTRUCTION:
                stable, head, main = (value(metrics, key, a) for a in ARMS)
                ds, ps = change(main, stable)
                dh, ph = change(main, head)
                cells = [stable,head,main,ds,dh,ps,ph]
                writer.writerow([scope,key,unit(key),*['N/A' if x is None else round(x,6) for x in cells],
                                 len(metrics[key]['main'])])


class Report:
    def __init__(self, data, chinese):
        self.data = data
        self.series = data['series']
        self.zh = chinese
        self.tag = data['stableTag']
        self.comparison = data['revisions']['head'][:8]
        self.labels = {'stable': self.tag, 'head': self.comparison, 'main': 'main'}
        self.base = '../' if chinese else './'

    def t(self, en, zh):
        return zh if self.zh else en

    def count(self, scope):
        return len(next(iter(self.series[scope].values()))['main'])

    def table(self, scope, keys, caption, *, block=None, bars=False):
        t = self.t
        header = [caption, self.tag, self.comparison, 'main', t('main − stable','main − 稳定版'),
                  f'main − {self.comparison}']
        columns = ['', *ARMS, 'dcol', 'dcol']
        parts = [f'<table class="{"bars" if bars else "compare"}"><thead><tr>']
        for name, col in zip(header, columns):
            parts.append(f'<th scope="col" class="{col}">{escape(name)}</th>')
        parts.append('</tr></thead><tbody>')
        for key, label in keys.items():
            values = [value(self.series[scope], key, a, block) for a in ARMS]
            maximum = max(x for x in values if x is not None)
            parts.append(f'<tr data-key="{scope}/{key}"><th scope="row">{escape(label)}</th>')
            for arm, x in zip(ARMS, values):
                cell = '<span class="na">N/A</span>' if x is None else number(x)
                if bars and x is not None and maximum:
                    cell += f'<i aria-hidden="true" style="width:{x/maximum*100:.3f}%"></i>'
                parts.append(f'<td class="{arm}">{cell}</td>')
            for arm, ref, name in zip(ARMS[:2], values[:2], (t('stable','稳定版'),self.comparison)):
                diff, pct = change(values[2], ref)
                color = ''
                cell = '<span class="na">N/A</span>'
                if diff is not None:
                    if unit(key) == 'ms' and block is None:
                        samples = self.series[scope][key]
                        color = timing_color(diff, samples['main'], samples[arm])
                    cell = number(diff, signed=True)
                    if pct is not None:
                        cell += f' <small>{number(pct, 2, True)}%</small>'
                prefix = t('vs ', '较') + name
                parts.append(f'<td class="dcol {color}"><span class="mobile">{prefix} </span>{cell}</td>')
            parts.append('</tr>')
        parts.append('</tbody></table>')
        return ''.join(parts)

    def queries(self, scope, stat):
        t = self.t
        labels = {f'{k}.{stat}': t(*name) for k,name in QUERIES.items()}
        return self.table(scope, labels, t('Query · ms','查询 · 毫秒'), bars=stat=='p95')

    def summary(self, scope):
        t = self.t
        metrics = self.series[scope]
        faster = within = overlap = 0
        increases = []
        for query, label in QUERIES.items():
            key = query + '.p95'
            diff = value(metrics, key, 'main') - value(metrics, key, 'stable')
            color = timing_color(diff, metrics[key]['main'], metrics[key]['stable'])
            if color == 'lower':
                faster += 1
            elif color == 'higher':
                increases.append((diff, label))
            elif abs(diff) < DISPLAY_THRESHOLD_MS:
                within += 1
            else:
                overlap += 1
        slower = len(increases)
        text = t(f'Compared with {self.tag}, main has lower P95 latency for {faster} of {len(QUERIES)} queries.',
                 f'与 {self.tag} 相比，main 的 {len(QUERIES)} 项查询中有 {faster} 项 P95 下降。')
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
                parts.append('<p class="note">'+t('Bars compare mean timings within each row. A negative difference means main has a lower mean.',
                                                  '横条对比同一行的均值。差值为负表示 main 的平均耗时更短。')+'</p>')
                parts.append(matrix.timing_note(t))
            parts.append(self.queries(scope, stat))
            parts.append('<details><summary>'+t(f'Show {q} by block', f'展开各轮 {q}')+'</summary>')
            labels = {f'{k}.{stat}':t(*name) for k,name in QUERIES.items()}
            for i in range(n):
                caption = t(f'Block {i+1}',f'第 {i+1} 轮')
                parts += [f'<details class="case"><summary>{caption}</summary>',
                          self.table(scope,labels,caption+' · ms',block=i),'</details>']
            parts.append('</details></section>')

        parts += [f'<section id="{scope}-load"><h2>'+t('Load and startup · means','加载与启动 · 阶段均值')+'</h2>',
                  '<p class="explain">'+t('Readiness and time through the first batch use separate processes. Total time includes warm-up and validation.',
                                          '加载就绪与启动至首轮完成分别使用新进程测量，不能相加。总耗时包含预热和校验间隙。')+'</p>',
                  self.table(scope,{k:t(*v) for k,v in STAGES.items()},t('Phase · ms','阶段 · 毫秒')),
                  '<details><summary>'+t('First request means','每种查询首次请求的均值')+'</summary>',
                  self.queries(scope,'first'),'</details></section>',
                  f'<section id="{scope}-usage"><h2>'+t('CPU time and peak memory','CPU 与峰值内存')+'</h2>',
                  self.usage(scope, RESOURCES), '</section>']
        return ''.join(parts)

    def usage(self, scope, labels):
        t = self.t
        metrics = self.series[scope]
        body = self.table(scope,{k:t(*name)+' · '+unit(k) for k,name in labels.items()},
                          t('Metric · unit','指标 · 单位'))
        # Report individual breaches even if paired means hide them.
        breaches = []
        for key, names in labels.items():
            if key == 'build-save':
                continue
            for arm, ref in (('main','stable'), ('main','head'), ('head','stable')):
                if ref not in metrics[key]:
                    continue
                pairs = zip(metrics[key][arm],metrics[key][ref])
                count = sum(x > 1.05*y for x,y in pairs)
                if count:
                    breaches.append(f'{t(*names)} · {self.labels[arm]} vs '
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
        if self.data['buildInterference']:
            parts.append('<p class="warning">'+t('Other build jobs overlapped these samples. Timing differences cannot be attributed to the code alone.',
                                                 '同期存在其他编译任务，无法根据这些时间差判定代码是否退化。')+'</p>')
        for scope in ('build','recheck'):
            if scope not in self.series:
                continue
            title = t('Original run','主测') if scope == 'build' else t('Independent repeat','独立补测')
            n = self.count(scope)
            parts.append(f'<h3>{title} · '+t(f'{n} block' if n == 1 else f'{n} blocks',f'{n} 轮')+'</h3>')
            parts.append(self.usage(scope,CONSTRUCTION))
            if n > 1:
                parts.append('<details><summary>'+t('See each block','逐轮结果')+'</summary>')
                for i in range(n):
                    parts.append(self.table(scope,{k:t(*v)+' · '+unit(k) for k,v in CONSTRUCTION.items()},
                                            t(f'Block {i+1}',f'第 {i+1} 轮'),block=i))
                parts.append('</details>')
        parts.append('<p class="note">'+t('One fresh JVM per APK. Time and CPU cover the full set. RSS is the highest process peak. Repeats stay separate.',
                                           '每个 APK 使用独立 JVM。耗时和 CPU 分别统计整组，RSS 取各进程峰值中的最大值。补测独立列出。')+'</p></section>')
        return ''.join(parts)

    def scales(self):
        t = self.t
        labels = [t('Nodes', '节点数'), t('v3 edges', 'v3 关系数'), t('v4 edges', 'v4 关系数')]
        columns = ''.join(f'<th scope="col">{label}</th>' for label in labels)
        sizes = ''.join('<tr>' + ''.join(f'<td>{n:,}</td>' for n in row) + '</tr>' for row in self.data['sizes'])
        return ('<details><summary>' + t('Graph sizes only · private inputs', '非公开样本 · 仅展示图规模')
                + '</summary><table class="sizes"><thead><tr>' + columns + '</tr></thead><tbody>'
                + sizes + '</tbody></table></details>')

    def html(self, inputs, native, include_archive=False):
        t, d = self.t, self.data
        lang = t('en','zh-Hans')
        switch = t('zh/index.html','../index.html')
        title = t('Multi-graph benchmarks across three revisions','多图压测 · 三版本对比')
        nav = [('inputs', t('Sample list','样本清单')),('matrix',t('Input comparison','格式对比')),
               ('native-android', t('AAR and DEX', 'AAR 与 DEX')),
               ('apk',t('Large APKs','大型 APK')),('v3-p95',t('Query P95','查询 P95')),('v3-p50',t('Query P50','查询 P50')),
               ('v3-load',t('Startup','加载与启动')),('v3-usage',t('CPU and RSS','CPU 与内存')),
               ('build',t('Build and save','建图保存')),('v4',t('v4 graphs','v4 图')),
               ('method',t('Method','测量方法'))]
        links = ''.join(f'<a href="#{key}">{label}</a>' for key,label in nav)
        refs = d['revisions']
        comparison = t('Comparison','对照版') + f' <code title="{refs["head"]}">{self.comparison}</code>'
        if 'comparisonSource' in d:
            source = d['comparisonSource']['commit']
            label = t('matching backend, CLI and frontend sources','相同的后端、CLI 和前端代码')
            comparison += f' (<a class="commit" href="{REPO}/commit/{source}">{label} {source[:8]}</a>)'
        revisions = ' · '.join([
            f'<a class="commit" href="{REPO}/commit/{refs["stable"]}">{self.tag} {refs["stable"][:8]}</a>',
            comparison,
            f'<a class="commit" href="{REPO}/commit/{refs["main"]}">main {refs["main"][:8]}</a>',
        ])
        archive_link = ''
        if include_archive:
            archive_link = f'<a href="{self.base}archive/index.html">{t("Previous report","历史报告")}</a>'
        description = t(
            f'{d["graphs"]} graphs · {d["nodes"]:,} nodes · {d["concurrency"]} clients · {d["requests"]:,} verified responses',
            f'{d["graphs"]} 张图 · {d["nodes"]:,} 个节点 · {d["concurrency"]} 客户端并发 · {d["requests"]:,} 次完整响应通过校验')
        v4 = self.series['v4']['load']
        note = ''
        if 'stable' not in v4:
            if self.tag == 'v2.19.0':
                note = t('v2.19.0 rejected the v4 node header. Its timings are unavailable.',
                         'v2.19.0 拒绝读取 v4 节点文件，无法在这批图上测量。')
            else:
                note = t('No stable release measurement is available for this graph set.',
                         '稳定版在这批图上没有可比数据。')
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
        return f'''<!doctype html>
<html lang="{lang}"><head>
<meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'self' 'unsafe-inline'; base-uri 'none'; form-action 'none'">
<title>Graphite · {title}</title>
<link rel="stylesheet" href="{self.base}style.css">
<link rel="alternate" hreflang="{t('zh-Hans','en')}" href="{switch}">
</head><body><main>
<header>
<div class="meta"><a class="brand" href="{REPO}">GRAPHITE</a>
<time datetime="{max(d['date'],inputs[0]['date'],native['date'])}">{max(d['date'],inputs[0]['date'],native['date'])}</time>
<a class="language" href="{switch}" lang="{t('zh-Hans','en')}">{t('简体中文','English')}</a>
<a href="{self.base}matrix.csv" download>{t('Inputs CSV','各格式 CSV')} ↓</a>
<a href="{self.base}native.csv" download>AAR / DEX CSV ↓</a>
<a href="{self.base}comparison.csv" download>{t('APK CSV','大型 APK CSV')} ↓</a></div>
<h1>{title}</h1>
<nav>{links}</nav></header>
{matrix.render(inputs,t,self.base)}
{matrix.render_native(native,inputs[1],t,self.base)}
<div id="apk" class="fine">
<h2>{t("Large Android graphs", "大型 Android 图")} · {d["date"]}</h2>
<p class="lead"><strong>{self.summary('v3')}</strong></p>
<p class="explain">{description}</p><p class="note">{revisions}</p>
{self.scales()}</div>
{self.measurements('v3')}
{self.build_results()}
<div id="v4" class="fine"><h2>{t('Graphs written with v4 headers','使用 v4 文件头的新图')}</h2>
<p class="explain">{note} {explain}</p>
<details><summary>{t('Why do file versions differ?', '为什么文件版本不同？')}</summary>
<p class="note">{format_note} <a href="{REPO}/blob/main/docs/webgraph-storage.md">{t('Storage format','存储格式')}</a> · <a href="{REPO}/pull/298">#298</a></p></details></div>
{self.measurements('v4')}
<section id="method" class="fine"><h2>{t('Measurement scope','测量范围')}</h2>
<ul>{''.join(f'<li>{item}</li>' for item in method)}</ul></section>
<footer><div class="links">
<a href="{self.base}data/apk.json">{t('Benchmark data','压测数据')} JSON</a>
<a href="{self.base}comparison.csv" download>{t('Comparison','三版对照表')} CSV</a>
{archive_link}
<a href="{REPO}/tree/main/benchmark/pages">{t('Reproduce this report','复现报告')}</a>
</div></footer></main></body></html>
'''


def build(output, source=ROOT/'data/apk.json', archive=None, matrix_dir=ROOT/'data'):
    data = load_data(source)
    inputs = matrix.load_matrix(matrix_dir)
    native = load_native(matrix_dir, inputs[0], inputs[1])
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
        (output/file).write_text(Report(data,chinese).html(inputs,native,include_archive=archive is not None),encoding='utf-8')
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
