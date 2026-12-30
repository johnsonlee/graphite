"""Public APK data contract. A block is one matched run of all applicable revisions."""
import json
import math
import re
from datetime import date
from statistics import mean

ARMS = ('stable', 'head', 'main')
DISPLAY_THRESHOLD_MS = 0.1
QUERIES = {
    'fanout': ('Maximum fan-out', '最大扇出'),
    'skew': ('Top 20 called classes', '被调类 Top 20'),
    'generic-return': ('DEX generic returns', 'DEX 泛型返回'),
    'deep': ('HTTP data flow, 3–5 hops', 'HTTP 数据流 3–5 跳'),
    'count-all': ('Count all nodes', '全节点计数'),
    'callsite-count': ('Count call sites', '调用点计数'),
    'activity': ('Activity projection', 'Activity 投影'),
    'zero': ('No matches', '零匹配'),
}
STAGES = {
    'load': ('Load to ready', '加载至就绪'),
    'through-first': ('Start to first batch complete', '启动至首轮完成'),
    'first': ('First batch', '首轮请求'),
    'pressure': ('Load test phase', '压力阶段'),
    'total': ('Start to final response and checks', '启动至全部请求和校验完成'),
}
RESOURCES = {
    'load-ready-cpu': ('CPU to ready', '加载至就绪 CPU'),
    'load-cpu': ('Loader CPU', '加载进程 CPU'),
    'load-rss': ('Loader peak RSS', '加载进程峰值 RSS'),
    'first-cpu': ('First batch CPU', '首轮 CPU'),
    'warmup-cpu': ('Warm-up CPU', '预热 CPU'),
    'pressure-cpu': ('Load test CPU', '压力阶段 CPU'),
    'query-cpu': ('Query process CPU', '查询进程 CPU'),
    'query-rss': ('Query process peak RSS', '查询进程峰值 RSS'),
}
CONSTRUCTION = {
    'build-save': ('Build and save', '建图并保存'),
    'build-cpu': ('Build CPU', '建图 CPU'),
    'build-rss': ('Peak RSS', '峰值 RSS'),
}
METRICS = [f'{k}.{q}' for q in ('p95', 'p50', 'first') for k in QUERIES] + list(STAGES) + list(RESOURCES)


def unit(key):
    if key.endswith('-rss'):
        return 'MiB'
    return 's' if key.endswith('-cpu') or key == 'build-save' else 'ms'


def value(blocks, key, arm, block=None):
    """Use only the specified series. Keep unavailable values distinct from zero."""
    if arm not in blocks[key]:
        return None
    samples = blocks[key][arm]
    x = mean(samples) if block is None else samples[block]
    return x / 1000 if key == 'build-save' else x


def change(current, reference):
    if reference is None:
        return None, None
    return current - reference, 100 * (current / reference - 1) if reference else None


def timing_color(delta, main, reference):
    """Highlight a mean difference only when every block supports its direction."""
    if abs(delta) < DISPLAY_THRESHOLD_MS:
        return ''
    if max(main) < min(reference):
        return 'lower'
    if min(main) > max(reference):
        return 'higher'
    return ''


def unique(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError('Duplicate JSON key')
    return obj


def require(condition, message):
    if not condition:
        raise ValueError(message)


def load_data(path):
    data = json.loads(path.read_text(encoding='utf-8'), object_pairs_hook=unique)
    fields = {'schema', 'date', 'stableTag', 'revisions', 'graphs', 'nodes', 'edges', 'sizes',
              'concurrency', 'pressure', 'requests', 'buildInterference', 'series'}
    if 'comparisonSource' in data:
        fields.add('comparisonSource')
    require(set(data) == fields and type(data['schema']) is int and data['schema'] == 1, 'Unexpected APK schema')
    require(date.fromisoformat(data['date']).isoformat() == data['date'], 'Invalid date')
    require(re.fullmatch(r'v[0-9]+\.[0-9]+\.[0-9]+', data['stableTag']), 'Invalid stable tag')
    require(set(data['revisions']) == set(ARMS), 'Expected three revisions')
    for sha in data['revisions'].values():
        require(re.fullmatch('[0-9a-f]{40}', sha), 'Invalid revision')
    if 'comparisonSource' in data:
        source = data['comparisonSource']
        require(type(source) is dict and set(source) == {'measured', 'commit'}
                and source['measured'] == data['revisions']['head']
                and type(source['commit']) is str and re.fullmatch('[0-9a-f]{40}', source['commit']),
                'Invalid comparison source')
    require(type(data['buildInterference']) is bool, 'Missing background load observation')
    require(set(data['edges']) == {'v3', 'v4'}, 'Expected both graph formats')
    for x in [data[k] for k in ['graphs', 'nodes', 'concurrency', 'pressure', 'requests']] + list(data['edges'].values()):
        require(type(x) is int and x > 0, 'Invalid count')
    require(data['graphs'] >= 2 and data['pressure'] == 20, 'Expected multiple graphs and 20 requests per query')
    sizes = data['sizes']
    require(type(sizes) is list and len(sizes) == data['graphs']
            and all(type(row) is list and len(row) == 3 and all(type(n) is int and n > 0 for n in row)
                    for row in sizes), 'Only numeric graph sizes are public')
    require([sum(column) for column in zip(*sizes)] ==
            [data['nodes'], data['edges']['v3'], data['edges']['v4']], 'Mismatch in graph sizes')
    series = data['series']
    require(set(series) in ({'v3','v4','build'}, {'v3','v4','build','recheck'}), 'Missing or unknown series')
    requests = 0
    for scope, metrics in series.items():
        query_run = scope in ('v3', 'v4')
        require(set(metrics) == set(METRICS if query_run else CONSTRUCTION), f'Incomplete metrics in {scope}')
        arms = set(metrics['load']) if query_run else set(ARMS)
        # v4 may gain a third reader in a later release. Do not invent a stable comparison.
        require(arms == set(ARMS) or (scope == 'v4' and arms == {'head','main'}), 'Incomplete revision set')
        count = None
        for key, columns in metrics.items():
            require(set(columns) == arms, f'Missing or inconsistent revisions for {key}')
            for samples in columns.values():
                require(type(samples) is list and samples, f'No samples for {key}')
                if count is None:
                    count = len(samples)
                require(len(samples) == count, f'Unpaired blocks for {key}')
                for x in samples:
                    require(type(x) in (int, float) and math.isfinite(x) and x >= 0, f'Invalid value for {key}')
                    if unit(key) == 'MiB':
                        require(x > 0, f'Missing RSS for {key}')
        if query_run:
            for arm in arms:
                for case in QUERIES:
                    pairs = zip(metrics[case+'.p50'][arm], metrics[case+'.p95'][arm])
                    require(all(a <= b for a,b in pairs), f'Inverted quantiles for {case}')
            # Each arm also records one first request and two warm-ups per query.
            requests += count * len(arms) * len(QUERIES) * (data['pressure']+3)
    require(requests == data['requests'], 'Request count does not match the measured series')
    return data
