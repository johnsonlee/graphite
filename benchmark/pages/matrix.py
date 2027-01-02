"""A fixed public input inventory and independent three-version load-test results."""
import csv
import hashlib
import json
import math
import re
from datetime import date
from html import escape
from statistics import mean
from urllib.parse import urlsplit

from model import subjects, differences, revision
from model import ARMS, DISPLAY_THRESHOLD_MS, require, timing_color, unique


FAMILIES = {
    'jar': ('JAR', 'JAR'),
    'fatjar': ('Nested JAR', '嵌套 JAR'),
    'war': ('WAR', 'WAR'),
    'classes': ('Class directory', '类目录'),
    'apk': ('APK', 'APK'),
    'aar-classes': ('AAR → classes.jar', 'AAR → classes.jar'),
    'js': ('.js', '.js'),
    'mjs': ('.mjs', '.mjs'),
    'cjs': ('.cjs', '.cjs'),
    'jsdir': ('JS artifact directory', 'JS 产物目录'),
    'swiftpm': ('SwiftPM', 'SwiftPM'),
    'xcodeproj': ('.xcodeproj', '.xcodeproj'),
    'xcworkspace': ('.xcworkspace', '.xcworkspace'),
    'indexstore': ('Compiler index', '编译器索引'),
    'ir': ('Graph IR', 'Graph IR'),
}
CASES = {
    'edges': ('Count directed relationships', '遍历并统计有向关系'),
    'nodes': ('Count nodes', '统计节点'),
    'methods': ('Count methods', '统计方法'),
}
RESOURCES = {
    'ready': ('Ready · ms', '加载就绪 · 毫秒'),
    'elapsed': ('End to end · ms', '全程 · 毫秒'),
    'cpu': ('CPU · s', 'CPU · 秒'),
    'rss': ('Peak RSS · MiB', '峰值 RSS · MiB'),
}
LICENSES = {'MIT', 'Apache-2.0', 'GPL-3.0-only', 'GPL-3.0-or-later'}
HOSTS = {'www.npmjs.com', 'github.com', 'codeload.github.com', 'repo.maven.apache.org'}


def read(path):
    return json.loads(path.read_text(encoding='utf-8'), object_pairs_hook=unique)


def load_sources(path):
    rows = read(path)
    present, digests = set(), set()
    for row in rows:
        require(set(row) == {'family', 'id', 'name', 'version', 'license', 'url', 'sha256'}
                and all(type(v) is str for v in row.values()), 'Unexpected source field')
        require(row['family'] in FAMILIES and re.fullmatch('[a-z][a-z0-9-]{0,62}', row['id'])
                and row['id'] not in present, 'Invalid or duplicate sample')
        require(re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9 .()_-]{0,100}', row['name'])
                and re.fullmatch(r'[0-9][A-Za-z0-9.-]{0,40}', row['version'])
                and row['license'] in LICENSES, 'Unverified sample metadata')
        url = urlsplit(row['url'])
        require(url.scheme == 'https' and url.netloc in HOSTS and not url.query and not url.fragment
                and re.fullmatch(r'/[A-Za-z0-9_./-]+', url.path)
                and '..' not in url.path.split('/'), 'Invalid public source')
        require(re.fullmatch('[a-f0-9]{64}', row['sha256']) and row['sha256'] not in digests,
                'Invalid or duplicate source digest')
        present.add(row['id'])
        digests.add(row['sha256'])
    for family in FAMILIES:
        require(sum(row['family'] == family for row in rows) >= 2, 'Incomplete public corpus: ' + family)
    return rows


def load_probes(path, sources):
    probes = read(path)
    require(set(probes) == {'revision', 'tests'} and re.fullmatch('[a-f0-9]{40}', probes['revision']),
            'Invalid reader probe')
    tested = set()
    for test in probes['tests']:
        require(set(test) == {'family', 'id', 'classesInPayload', 'exitCode', 'nodes'}
                and type(test['classesInPayload']) is int and test['classesInPayload'] > 0
                and type(test['exitCode']) is int, 'Invalid probe')
        family = test['family']
        require((family == 'dex' and test['exitCode'] == 1 and test['nodes'] is None)
                or (family == 'aar' and test['exitCode'] == 0
                    and type(test['nodes']) is int and test['nodes'] == 0), 'Unexpected probe outcome')
        source = sources[test['id']]
        require(test['id'] not in tested and source['family'] == {'dex':'apk','aar':'aar-classes'}[family],
                'Unexpected probe source')
        tested.add(test['id'])
    require(tested == {x['id'] for x in sources.values() if x['family'] in ('aar-classes', 'apk')},
            'Missing native Android probes')
    return probes


def positive(x):
    return type(x) in (float, int) and math.isfinite(x) and x > 0


def load_matrix(directory):
    source = directory/'sources.json'
    samples = {x['id']: x for x in load_sources(source)}
    probes = load_probes(directory/'probes.json', samples)
    data = read(directory/'matrix.json')
    require(set(data) == {'date', 'stableTag', 'revisions', 'binaryHashes', 'sources', 'groups'}
            and data['sources'] == hashlib.sha256(source.read_bytes()).hexdigest(), 'Wrong source inventory')
    require(date.fromisoformat(data['date']).isoformat() == data['date']
            and re.fullmatch(r'v[0-9]+\.[0-9]+\.[0-9]+', data['stableTag']), 'Invalid matrix version')
    for key, length in [('revisions', 40), ('binaryHashes', 64)]:
        values = data[key]
        require(set(values) == set(ARMS) and len(set(values.values())) == 3
                and all(re.fullmatch('[0-9a-f]{%d}' % length, x) for x in values.values()),
                'Missing or duplicate build')
    require(data['groups'].keys() == FAMILIES.keys(), 'Missing or unknown input group')
    for family, group in data['groups'].items():
        expected = {k for k, v in samples.items() if v['family'] == family}
        require(set(group) == {'counts', 'blocks'} and set(group['counts']) == expected, 'Incorrect group')
        counts = group['counts'].values()
        for row in counts:
            require(row.keys() == CASES.keys() and all(type(n) is int and n >= 0 for n in row.values())
                    and row['nodes'] > 0, 'Invalid graph size')
        require(all(sum(row[k] > 0 for row in counts) >= 2 for k in CASES), 'Single-graph contributions')
        require(type(group['blocks']) is list and len(group['blocks']) == 3, 'Expected three blocks')
        for block in group['blocks']:
            require(set(block) == set(ARMS), 'Incomplete block')
            for arm in block.values():
                require(set(arm) == CASES.keys() | RESOURCES.keys()
                        and all(positive(arm[k]) for k in RESOURCES), 'Invalid resources')
                for key in CASES:
                    require(type(arm[key]) is list and len(arm[key]) == 20 and all(map(positive, arm[key])),
                            'Incomplete pressure sample')
    return data, samples, probes


def readings(group, key, percentile=None):
    def value(arm):
        return sorted(arm[key])[{50: 9, 95: 18}[percentile]] if percentile else arm[key]
    # Only the separately validated native series can omit a reader.
    return [[value(block[arm]) if arm in block else None for arm in ARMS] for block in group['blocks']]


def averages(values):
    return [None if column[0] is None else mean(column) for column in zip(*values)]


def metrics():
    for key in CASES:
        for percentile in (95, 50):
            yield key, percentile
    for key in RESOURCES:
        yield key, None


def write_csv(path, data):
    with path.open('w', newline='', encoding='utf-8-sig') as stream:
        writer = csv.writer(stream)
        names = subjects(data)
        writer.writerow(['input','metric','unit','block',*names,*differences(names),'graph writer','date'])
        producer = revision(data['writer']) if 'writer' in data else names[0]
        for family, group in data['groups'].items():
            for key, p in metrics():
                rows = readings(group, key, p)
                for n, (s, h, m) in enumerate([*rows, averages(rows)], 1):
                    writer.writerow([family, key+(f'.p{p}' if p else ''), {'cpu':'s','rss':'MiB'}.get(key,'ms'),
                                     n if n <= len(rows) else 'mean', 'N/A' if s is None else s,
                                     h, m, h-m, 'N/A' if s is None else h-s, producer, data['date']])


def timing_note(t):
    return '<p class="note">' + t(
        f'We highlight a difference only when the means differ by at least {DISPLAY_THRESHOLD_MS} ms and the two ranges of block values do not overlap or touch. All differences remain visible.',
        f'仅当均值相差至少 {DISPLAY_THRESHOLD_MS} 毫秒，且两个版本的各轮取值区间既不重叠也不相接时，才用颜色标出差值。其余差值照常显示。') + '</p>'


def comparison_table(data, title, entries, t, attribute):
    names = subjects(data, t)
    deltas = differences(names)
    rows = ['<div class="scroll"><table class="by-input"><thead><tr>',
            f'<th scope="col">{title}</th>',
            *[f'<th scope="col" class="{arm}">{label}</th>' for arm, label in zip(ARMS, names)],
            *[f'<th scope="col" class="dcol">{delta}</th>' for delta in deltas],
            '</tr></thead><tbody>']
    for family, key, p, label in entries:
        values = readings(data['groups'][family], key, p)
        means = averages(values)
        columns = list(zip(*values))
        marker = f'{family}/{key}' + (f'/p{p}' if p else '')
        rows.append(f'<tr data-{attribute}="{marker}"><th scope="row">{label}</th>')
        for arm, x, name in zip(ARMS, means, names):
            value = 'N/A' if x is None else f'{x:,.3f}'
            rows.append(f'<td data-label="{name}" class="{arm}">{value}</td>')
        for i, delta_name in zip((2, 0), deltas):
            if means[i] is None:
                rows.append(f'<td data-label="{delta_name}" class="dcol">N/A</td>')
                continue
            delta = means[1] - means[i]
            extra = ''
            if key in ('cpu','rss'):
                violations = sum(row[1] > row[i]*1.05 for row in values)
                if violations:
                    extra = (f'<small class="warning"> {t("over 5%", "超过 5%")} '
                             f'{violations}/{len(values)}</small>')
            style = timing_color(delta, columns[1], columns[i]) if p else ''
            rows.append(f'<td data-label="{delta_name}" class="dcol {style}">{delta:+,.3f}{extra}</td>')
        rows.append('</tr>')
    return ''.join(rows) + '</tbody></table></div>'


def overview(data, t):
    stable, candidate, main = subjects(data, t)
    groups = data['groups'].values()
    def count(key, ref, higher):
        rows = (averages(readings(group, key, 95)) for group in groups)
        return sum((row[1] > row[ref]) if higher else (row[1] < row[ref]) for row in rows)

    total = len(groups)
    observations = []
    for ref, name in [(2, main), (0, stable)]:
        higher = f'<strong>{count("edges", ref, True)}/{total}</strong>'
        lower = f'<strong>{count("methods", ref, False)}/{total}</strong>'
        observations.append(t(
            f'Compared with {name}, {candidate} had higher mean P95 for counting directed relationships in '
            f'{higher} groups and lower mean P95 for counting methods in {lower}.',
            f'与 {name} 相比，{candidate} 的有向关系计数 P95 均值在 {higher} 组更高，方法计数在 {lower} 组更低。'))
    return t('Public inputs · ', '公开样本 · ') + '<br>'.join(observations) + t(
        ' Counts include small differences and overlapping ranges.', '统计包含微小差距和区间重叠的情况。')


def render(matrix, t, base):
    data, sources, probes = matrix
    parts = []
    release = subjects(data, t)[0]
    probe = subjects(data, t)[2]

    def table(key, p=None):
        entries = [(family, key, p, t(*label)) for family, label in FAMILIES.items()]
        metric = t(*CASES[key]) + f' · P{p} · ' + t('ms','毫秒') if p else t(*RESOURCES[key])
        return comparison_table(data, metric, entries, t, 'input')

    def fold(label, content):
        return f'<details><summary>{label}</summary>{content}</details>'

    n = len(sources)
    k = len(FAMILIES)
    requests = k * 3 * 3 * len(CASES) * (1 + 2 + 20)
    parts.append('<section id="inputs"><h2>' + t('Open-source inputs', '开源样本') + '</h2>')
    parts.append('<p class="explain">' + t(
        f'{n} projects · {k} multi-graph groups · {requests:,} complete responses · 4 concurrent clients',
        f'{n} 个项目 · {k} 组多图负载 · {requests:,} 次完整响应 · 4 个并发客户端') + '</p>')
    parts.append('<p>' + t(
        f'Each row compares readers on the same v3 graphs prepared with {release}. Lower times are faster. Open a row in the sample list to see the exact projects, licenses and graph sizes.',
        f'每行用三个版本读取同一批由 {release} 生成的 v3 图，耗时越小越快。展开样本清单可查看项目、许可和图规模。') + '</p>')
    parts.append('<h3>' + t('Sample list', '样本清单') + '</h3><div class="inventory">')
    for family in FAMILIES:
        counts = data['groups'][family]['counts']
        cards = []
        for name, count in sorted(counts.items()):
            s = sources[name]
            label = escape(s['name']) + ' ' + escape(s['version'])
            cards.append(f'<li><a rel="noreferrer" href="{escape(s["url"])}">{label}</a> · {escape(s["license"])}'
                         + '<br>' + t(f'{count["nodes"]:,} nodes · {count["edges"]:,} edges · {count["methods"]:,} methods',
                                      f'{count["nodes"]:,} 节点 · {count["edges"]:,} 关系 · {count["methods"]:,} 方法') + '</li>')
        total = sum(x['nodes'] for x in counts.values())
        parts.append(fold(f'{t(*FAMILIES[family])} · {len(counts)} ' + t('graphs', '张图') +
                          t(f' · {total:,} nodes', f' · {total:,} 节点'), '<ul>'+''.join(cards)+'</ul>'))
    parts.append('</div>')
    parts.append('<aside class="native"><h3>'+t('Direct Android build failures', 'Android 原包建图失败记录')+'</h3>')
    parts.append('<p>' + t(
        f'{probe} failed these direct builds. The AAR row above measures the extracted classes.jar only. Standalone DEX is tested separately from its APK. Failed inputs contribute no timings.',
        f'{probe} 未能用以下原包建图。上方 AAR 组单独测量提取出的 classes.jar，裸 DEX 与所在 APK 分开验证。失败项没有计入耗时。')
        + f' <a href="#native-android">'
        + t('See the independent direct Android experiment', '查看原包建图后的独立读图测试') + '</a></p><ul>')
    for test in probes['tests']:
        sample = sources[test['id']]
        msg = t('0 nodes despite a successful exit', '退出码为 0，但没有生成节点') if test['family']=='aar' else t(
            'Process exited with code 1', '进程退出码为 1')
        name = sample['name'].removesuffix(' (classes.jar)')
        parts.append(f'<li>{test["family"].upper()} · {escape(name)} · {test["classesInPayload"]:,} '
                     + t('classes','个类') + f' · {msg}</li>')
    parts.append('</ul></aside></section>')
    inventory, parts = parts, []
    parts.append('<section id="matrix"><h2>' + t('Query latency by input', '按输入格式对比查询延迟') + '</h2>')
    parts.append('<p class="explain">' + t(
        'Four clients read complete responses on the same saved v3 graphs. Differences use the left reader minus the right reader.',
        '四个客户端查询同一组 v3 图，按图分组并读取完整响应。差值为左侧版本减去右侧版本。')+'</p>')
    parts.append(timing_note(t))
    for key, label in CASES.items():
        for p in (95,50):
            caption = t(*label) + f' · P{p} · ' + t('ms','毫秒')
            content = table(key, p)
            parts.append(f'<h3 class="compact-caption">{caption}</h3>'+content if (key,p)==('edges',95) else fold(caption,content))
    parts.append('<h3>'+t('Startup and resources', '启动与资源')+'</h3>')
    parts.append('<p class="note">'+t(
        'Each process starts fresh after a file pre-read. CPU and peak RSS cover the whole server lifetime. Counts beside a delta show how many blocks exceeded the 5% resource limit. These observations cannot establish separate loading and query resource acceptance.',
        '每轮预读文件后启动新服务。CPU 和峰值 RSS 覆盖服务进程全程。差值旁标出超过 5% 限额的轮数，不能据此单独判定加载或查询的资源门禁通过。')+'</p>')
    for key, label in RESOURCES.items():
        parts.append('<h3 class="compact-caption">'+t(*label)+'</h3>'+table(key) if key == 'ready' else fold(t(*label),table(key)))
    parts.append('<p class="note">'+t(
        'Three blocks rotate the start position of each revision. Per query and block, exclude the first request and two warm-ups, take ranks 10 and 19 of 20 mixed requests, then average the three blocks equally. The CSV includes each block. These diagnostics are separate from the 64-graph acceptance run.',
        '三轮交错，每版各排首位一次。每条查询每轮剔除首个请求和两次预热，对 20 次混合请求取第 10、19 个顺序统计量，三轮等权平均。CSV 包含每轮明细。这些诊断与 64 图正式验收分开。')+'</p>')
    parts.append('<div class="links">' + ''.join(
        f'<a href="{base}{url}">{text}</a>' for url,text in [
            ('matrix.csv',t('Per-block CSV','逐轮明细 CSV')),
            ('data/sources.json',t('Public sources and checksums','公开来源与校验值')),
            ('data/matrix.json',t('Request times','请求耗时')),
            ('data/probes.json',t('Direct build results','原包建图结果'))]) + '</div></section>')
    return ''.join(parts + inventory)


def render_native(data, sources, t, base):
    writer = revision(data['writer'], t)
    count = sum(len(block) for group in data['groups'].values() for block in group['blocks']) * len(CASES) * 20
    parts = ['<section id="native-android"><h2>' + t('Direct AAR and DEX', '原生 AAR 与裸 DEX') + '</h2>',
             '<p class="explain">' + t(
                 f'Separate writer {writer} · {count:,} pressure requests · 4 concurrent clients',
                 f'独立建图版本 {writer} · {count:,} 次压力请求 · 4 个并发客户端') + '</p>',
             '<p>' + t(
                 'PR #303 built graphs directly from each AAR and each primary classes.dex. The columns compare readers of these saved graphs. They do not measure build speed or imply that the readers can build these inputs.',
                 '本组使用每个 AAR 原包和每个 APK 的首个 classes.dex 建图。表格只比较各版本读取这些图的表现，不衡量建图速度，也不代表各版本都能直接建图。') + '</p>']
    parts.append(timing_note(t))
    for family, group in data['groups'].items():
        parts.append('<h3>' + family.upper() + '</h3><ul>')
        for key, counts in sorted(group['counts'].items()):
            source = sources[key]
            name = escape(source['name'].removesuffix(' (classes.jar)'))
            owners = data['signatures'][key]['owners']
            parts.append(f'<li><a rel="noreferrer" href="{escape(source["url"])}">{name} {escape(source["version"])}</a>'
                         + f' · {escape(source["license"])} · ' + t(
                             f'{counts["nodes"]:,} nodes · {counts["edges"]:,} edges · {counts["methods"]:,} methods in {owners:,} classes',
                             f'{counts["nodes"]:,} 节点 · {counts["edges"]:,} 关系 · {owners:,} 个类中的 {counts["methods"]:,} 个方法')
                         + '</li>')
        parts.append('</ul>')
        if data['unsupported'][family]:
            tag = subjects(data, t)[0]
            parts.append('<p class="note">' + t(
                f'{tag} rejected the v4 node file in every graph (N/A). {subjects(data, t)[1]} and {subjects(data, t)[2]} swapped positions in the second block.',
                f'{tag} 拒绝读取每张图的 v4 节点文件，标为 N/A。{subjects(data, t)[1]} 和 {subjects(data, t)[2]} 分两轮交错，第二轮交换顺序。') + '</p>')
        else:
            parts.append('<p class="note">' + t(
                'Three blocks rotate the starting reader.', '三轮交错，每版各排首位一次。') + '</p>')
        entries = []
        for key, p in metrics():
            label = t(*CASES[key]) + f' · P{p} · ' + t('ms', '毫秒') if p else t(*RESOURCES[key])
            entries.append((family, key, p, label))
        parts.append(comparison_table(data, family.upper() + t(' · Metric and unit', ' · 指标与单位'), entries, t, 'native'))
    parts.append('<p class="note">' + t(
        'Method signatures matched the extracted classes.jar or the corresponding APK classes defined by its primary DEX. Every query reads the complete response for all graphs in its group. As above, P50 and P95 average ranks 10 and 19 of 20 requests across blocks after first use and two warm-ups. CPU and peak RSS include startup. Warnings count blocks above the 5% limit. This diagnostic cannot establish performance acceptance.',
        '方法签名已与提取的 classes.jar 或完整 APK 中由首个 DEX 定义的类逐一比对。每次查询覆盖组内全部图并读取完整响应。剔除首次请求和两次预热，每轮取 20 次请求中的第 10、19 位，等权平均得 P50、P95。CPU 和峰值 RSS 包含启动阶段，超出 5% 限额的轮次单独标出。本组诊断不能替代正式性能验收。') + '</p>')
    parts.append(f'<div class="links"><a href="{base}native.csv">' + t('AAR and DEX by block · CSV', 'AAR 与 DEX 逐轮明细 CSV')
                 + f'</a><a href="{base}data/native.json">' + t('Request times and signature checks', '请求耗时与签名校验')
                 + '</a></div></section>')
    return ''.join(parts)
