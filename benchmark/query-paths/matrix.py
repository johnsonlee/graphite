"""Render case membership, text equivalence, dispatch and measurement independently."""
import csv
import json
import re
import sys
from pathlib import Path

from evidence import CAT, ROOT, digest, require, table

BASE = '395868605d2d5d9fe3866a53ec9cc8dd71cfcbfe'
REPORT = '9564dbc30375bccdb3f2f80bc3218f1e88617dc6c8125893dc984398b562414e'


def hosted(path):
    raw = path.read_bytes()
    require(digest(raw) == REPORT, 'unexpected #271 artifact')
    report = json.loads(raw)
    require(report['baseSha'] == BASE and report['passed'], 'wrong base')
    suite, = [s for s in report['suites'] if 'semanticTransitions' in s]
    observations = [c['observation'] for c in suite['semanticTransitions']['cases']]
    rows = []
    for obs in observations:
        case = obs['caseId']
        require(obs['baseQuerySha256'] == CAT['cases'][case]['sha256'], case)
        row = dict(case=case, sha256=obs['baseQuerySha256'])
        for rank in ('p50', 'p95'):
            t, = [t for t in suite['timings'] if t['case'] == case and t['stage'] == 'pressure'
                  and t['method'].startswith('nearest-rank ' + rank)]
            require(t['samplesBase'] == 20 and t['baseMs'] >= 0, case)
            row[rank] = t['baseMs']
        rows.append(row)
    require([r['case'] for r in rows] == CAT['suites']['regression'], 'case order changed')
    return rows


def read(path):
    with (ROOT / path).open() as stream:
        return list(csv.DictReader(stream, delimiter='\t'))


def operators(query):
    # Display shorthand for these fixed templates only. Never used to infer dispatch.
    text = re.sub(r"'(?:\\.|[^'])*'", "''", query)
    return ' '.join(re.findall(r'\b(?:OPTIONAL MATCH|MATCH|WITH|UNWIND|WHERE|RETURN|DISTINCT|'
                               r'ORDER BY|SKIP|LIMIT|UNION|CONTAINS|count|collect|sum|max)\b', text))


def render():
    traces = read('dispatch.tsv')
    hosted_rows = read('hosted.tsv')
    paths = {t['case']: t for t in traces}
    times = {t['case']: t for t in hosted_rows}
    require(len(traces) == len(paths) and paths.keys() == CAT['cases'].keys(), 'dispatch inventory')
    require(len(hosted_rows) == len(times) and list(times) == CAT['suites']['regression'], 'hosted inventory')
    lines = ['# Query path matrix v1', '',
             'All queries target real64. See [trigger conditions and limits](README.md), '
             '[exact texts and fingerprints](catalog.json) and [dispatch receipts](dispatch.tsv). '
             'Equal text keys identify the same UTF-8 query on this fixture. '
             'Dispatch sets describe successful executor-thread probes. They do not encode execution order.',
             '', 'R = regular, C = complex, W = wide distinct, D = dense distinct, M = mixed. '
             'Hosted values are [base observations](hosted.tsv) in milliseconds (20 pressure samples each). '
             'M identifies [local load evidence](pilot/results.md). A dash means no hosted result in this snapshot.',
             '', '| Case | Suites | Text key | Operators | Observed dispatch | Rows | Hosted p50 / p95 |',
             '|---|---|---|---|---|---:|---:|']
    codes = dict(zip(('regression','complex','complex-wide-distinct','complex-dense-distinct','mixed'), 'RCWDM'))
    require(codes.keys() == CAT['suites'].keys(), 'unknown workload')
    for case in dict.fromkeys(c for s in codes for c in CAT['suites'][s]):
        entry = CAT['cases'][case]
        trace = paths[case]
        key = digest(entry['query'].encode())
        require(key == entry['sha256'] == trace['query_sha256'], case)
        require(trace['dispatches'] and trace['rows'].isdigit(), case)
        memberships = ''.join(code for s, code in codes.items() if case in CAT['suites'][s])
        timing = '—'
        if case in times:
            t = times[case]
            require(t['sha256'] == key, case)
            timing = f"{float(t['p50']):.3f} / {float(t['p95']):.3f}"
        lines.append(f"| {case} | {memberships} | `{key[:10]}` | {operators(entry['query'])} | "
                     f"{trace['dispatches'].replace(',', ', ')} | {trace['rows']} | {timing} |")
    return '\n'.join(lines) + '\n'


if __name__ == '__main__':
    if len(sys.argv) == 3:
        table(Path(sys.argv[2]), hosted(Path(sys.argv[1])))
    else:
        print(render(), end='')
