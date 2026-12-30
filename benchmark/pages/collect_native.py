"""Collect the separate direct AAR and DEX diagnostics. Only native.json is public."""
import argparse
import hashlib
import json
import os
import subprocess
import zipfile
from datetime import datetime, timezone
from io import BytesIO
from pathlib import Path
from struct import unpack_from

from audit_matrix import canonical, check_run, directories, oracle, read
from collect_matrix import CLIENTS, ORDERS, QUERIES, REPEATS, check, run, seal, sha, write
from matrix import load_matrix
from model import ARMS, unique
from native import METADATA, NATIVE_SOURCES, UNSUPPORTED_V4, digest, validate_native

REJECTION = 'Error: unsupported format version 4 in graph.nodedata'
TWO_READERS = [('head', 'main'), ('main', 'head')]
SIGNATURES = ('MATCH (m:Method) RETURN m.class AS owner, m.signature AS signature, '
              'm.return_type AS erased, m.generic_return_type AS returns, m.generic_parameter_types AS params')


def dex_classes(data):
    """Class definitions, excluding types merely referenced by this DEX."""
    check(data[:4] == b'dex\n', 'expected a DEX payload')

    def word(offset):
        return unpack_from('<I', data, offset)[0]

    strings, types, count, classes = map(word, (60, 68, 96, 100))
    for index in range(count):
        type_id = word(classes + index * 32)
        descriptor_id = word(types + 4 * type_id)
        start = word(strings + 4 * descriptor_id)
        while data[start] & 128:  # Skip the variable-length UTF-16 unit count.
            start += 1
        start += 1
        desc = data[start:data.index(b'\0', start)].decode('utf-8')
        check(desc.startswith('L') and desc.endswith(';'), 'invalid class descriptor')
        yield desc[1:-1].replace('/', '.')


def signatures(reader, graph, owners=None):
    raw = subprocess.check_output([reader, 'query', '-f', 'json', graph, SIGNATURES])
    result = json.loads(raw, object_pairs_hook=unique)
    rows = result['rows']
    check(result['rowCount'] == len(rows) > 0 and 'nextOffset' not in result, 'incomplete signatures')
    check(all(row.get('owner') and row.get('signature') and {'erased', 'returns', 'params'} <= row.keys()
              for row in rows), 'missing method details')
    return [row for row in rows if owners is None or row['owner'] in owners]


def signature_proof(reader, graph, control, owners, input_hash):
    actual = signatures(reader, graph)
    expected = signatures(reader, control, owners)

    def encode(rows):
        return ('\n'.join(sorted(json.dumps(row, sort_keys=True, allow_nan=False) for row in rows)) + '\n').encode()

    native, reference = encode(actual), encode(expected)
    check(native == reference, 'native methods differ from the control')
    return dict(inputSha256=input_hash, owners=len({r['owner'] for r in actual}), methods=len(actual),
                native=hashlib.sha256(native).hexdigest(), control=hashlib.sha256(reference).hexdigest())


def prepare(args, family, sample, graph):
    """Build one correctness fixture without timing. Keep the source package unchanged."""
    key = sample['id']
    is_aar = family == 'aar'
    kind = 'aar' if is_aar else 'apk'
    package = args.packages / f'{key}.{kind}'
    check(sha(package) == sample['sha256'], 'wrong source package')
    control = args.corpus / kind / key / 'graph'
    built = read(control.with_suffix('.built.json'))
    check(built['tool'] == 'main.jar' and {k: built['source'][k] for k in sample} == dict(sample, family=kind),
          'wrong control graph')
    with zipfile.ZipFile(package) as archive:
        if is_aar:
            source = package
            with zipfile.ZipFile(BytesIO(archive.read('classes.jar'))) as jar:
                owners = {n[:-6].replace('/', '.') for n in jar.namelist()
                          if n.endswith('.class') and not n.startswith('META-INF/') and not n.endswith('module-info.class')}
        else:
            source = args.out / (key + '.dex')
            dex = archive.read('classes.dex')
            source.write_bytes(dex)
            owners = set(dex_classes(dex))
    check(owners, 'no classes defined in input')
    input_hash = sha(source)
    command = ['java', '-Xmx4g' if is_aar else '-Xmx8g', '-XX:+UseG1GC', '-XX:+ExitOnOutOfMemoryError',
               '-jar', str(args.writer), 'build', str(source), '-o', str(graph)]
    if not is_aar:
        command.extend(['--android-sdk', str(args.android_sdk)])
    write(graph.with_suffix('.command.json'), command)
    env = {k: v for k, v in os.environ.items() if k not in ('_JAVA_OPTIONS', 'JAVA_TOOL_OPTIONS', 'JDK_JAVA_OPTIONS')}
    with graph.with_suffix('.log').open('xb') as log:
        subprocess.run(command, stdout=log, stderr=log, check=True, env=env)
    check(sha(source) == input_hash and sha(package) == sample['sha256'], 'source changed')
    return signature_proof(args.main, graph, control, owners, input_hash)


def compatibility(stable, paths, folder):
    """Only allow N/A when each graph in first position triggers the identical node rejection."""
    for first, graph in paths.items():
        target = folder / first
        try:
            run(stable, {first: graph, **paths}, target)
        except ValueError as error:
            if not str(error).startswith('server exited,') or (target / 'registry.json').exists():
                raise
            with (graph / 'graph.nodedata').open('rb') as stream:
                check(stream.read(4) == b'GRN\x04', 'unexpected node header')
            check((target / 'server.log').read_text().strip() == REJECTION, 'unclassified stable failure')
        else:
            check(first == next(iter(paths)), 'inconsistent stable support')
            return {}
    return {'stable': UNSUPPORTED_V4}


def audit_native(folder, plan, data, groups, binaries):
    """Re-read every private response, server receipt and measured sample before export."""
    check(canonical(read(folder / 'plan.json')) == canonical(plan), 'changed plan')
    check(plan['clients'] == CLIENTS == 4 and plan['repeats'] == REPEATS == 20
          and plan['cases'] == QUERIES and tuple(plan['cases']) == ('nodes', 'methods', 'edges'), 'protocol drift')
    check(all(canonical(plan[k]) == canonical(v) for k, v in data.items() if k != 'groups'), 'metadata drift')
    check(directories(folder) == set(groups) | {'check'} and directories(folder/'check') == set(groups), 'groups')
    executables = {}
    for family, paths in groups.items():
        group = data['groups'][family]
        orders = TWO_READERS if data['unsupported'][family] else ORDERS
        check(canonical(plan['orders'][family]) == canonical(orders), 'wrong schedule')
        counts = group['counts']
        check(set(paths) == set(counts) and len(orders) == len(group['blocks'])
              and directories(folder/family) == {str(i) for i in range(len(orders))}, 'missing block or graph')
        answers = {k: oracle(counts, k) for k in QUERIES}
        commands = {'graphs': [arg for k, v in paths.items() for arg in ('--graph', f'{k}:{v}')]}
        preflight = folder/'check'/family
        check(directories(preflight) == set(orders[0]), 'preflight coverage')
        for arm in orders[0]:
            check_run(preflight/arm, arm, counts, answers, commands, executables)
        for index, (order, block) in enumerate(zip(orders, group['blocks'])):
            target = folder/family/str(index)
            check(tuple(block) == order and directories(target) == set(order), 'reader order or coverage')
            for arm in order:
                check_run(target/arm, arm, counts, answers, commands, executables, block[arm])
        check(all(executables[arm] == str(binaries[arm]) for arm in orders[0]), 'reader identity')


def collect(args):
    matrix, samples, _ = load_matrix(args.data)
    writer = read(args.writer_receipt)
    digest(writer['revision'], 40)
    binaries = {a: getattr(args, a).resolve(strict=True) for a in ARMS}

    def check_tools():
        check(writer['sha256'] == sha(args.writer)
              and all(sha(b) == matrix['binaryHashes'][a] for a, b in binaries.items()), 'mismatched build')

    check_tools()
    args.out.mkdir(parents=True)
    root = args.out.resolve()
    (root/'graphs').mkdir()
    evidence = root/'evidence'
    evidence.mkdir()
    metadata = dict(writer=writer['revision'], writerHash=writer['sha256'], signatures={}, unsupported={},
                    **{k: matrix[k] for k in METADATA})
    groups, identities, orders, oracles = {}, {}, {}, {}
    for family, kind in NATIVE_SOURCES.items():
        paths = groups[family] = {k: root/'graphs'/f'{k}-{family}' for k, row in sorted(samples.items())
                                  if row['family'] == kind}
        for key, path in paths.items():
            metadata['signatures'][key] = prepare(args, family, samples[key], path)
        identity = identities[family] = seal(paths)
        check(len(set(map(canonical, identity.values()))) == len(paths) >= 2, 'duplicate graphs')
        write(evidence/(family+'.json'), identity)
        reason = compatibility(binaries['stable'], paths, root/'compatibility'/family)
        metadata['unsupported'][family] = reason
        orders[family] = TWO_READERS if reason else ORDERS

    check_tools()
    metadata['date'] = datetime.now(timezone.utc).date().isoformat()
    plan = dict(**metadata, orders=orders, cases=QUERIES, clients=CLIENTS, repeats=REPEATS,
                scripts={n: sha(Path(__file__).with_name(n)) for n in
                         ('collect_matrix.py', 'audit_matrix.py', 'collect_native.py', 'native.py', 'matrix.py', 'model.py')},
                policy='Pre-read files, fresh MAPPED server, full responses. Exclude first and two warm-ups. '
                       'Average per-block ranks 10 and 19 of 20. Wall to registry and last validation, '
                       'lifetime CPU and peak process RSS. Diagnostic only.')
    write(evidence/'plan.json', plan)
    for family, paths in groups.items():
        for arm in orders[family][0]:
            result = run(binaries[arm], paths, evidence/'check'/family/arm, oracles.get(family))
            oracles.setdefault(family, result)
        for key, counts in result['counts'].items():
            check(all(n > 0 for n in counts.values()) and counts['methods'] == metadata['signatures'][key]['methods'],
                  'empty contribution or method count mismatch')
        check(seal(paths) == identities[family], 'preflight drift')
    if args.check:
        return

    data = dict(**metadata, groups={})
    for family, paths in groups.items():
        expected = oracles[family]
        group = data['groups'][family] = dict(counts=expected['counts'], blocks=[])
        for index, order in enumerate(orders[family]):
            block = {}
            for arm in order:
                check(sha(binaries[arm]) == matrix['binaryHashes'][arm] and seal(paths) == identities[family],
                      'reader or graph changed')
                target = evidence/family/str(index)/arm
                block[arm] = run(binaries[arm], paths, target, expected, True)
                write(target/'data.json', block[arm])
            group['blocks'].append(block)
        check(seal(paths) == identities[family] == read(evidence/(family+'.json')), 'graph drift')
    check_tools()
    validate_native(data, samples)
    audit_native(evidence, plan, data, groups, binaries)
    write(root/'native.json', data)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--data', type=Path, default=Path(__file__).parent/'data')
    for name in ('corpus', 'packages', 'writer', 'writer-receipt', 'android-sdk', *ARMS, 'out'):
        parser.add_argument('--'+name, type=Path, required=True)
    parser.add_argument('--check', action='store_true', help='Prepare inputs and verify answers without pressure runs')
    collect(parser.parse_args())
