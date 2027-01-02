"""Validate the separately collected native Android groups before publishing any data."""
import hashlib
import json
import math
import re
from datetime import date

from model import ARMS, require, unique

NATIVE_SOURCES = {'aar': 'aar-classes', 'dex': 'apk'}
UNSUPPORTED_V4 = 'unsupported-node-format-4'
CASES = ('nodes', 'methods', 'edges')
RESOURCES = ('ready', 'elapsed', 'cpu', 'rss')
METADATA = ('stableTag', 'revisions', 'binaryHashes', 'sources')


def fields(obj, names):
    require(type(obj) is dict and obj.keys() == set(names), 'Unexpected or missing native field')


def digest(value, size=64):
    require(type(value) is str and re.fullmatch('[0-9a-f]{%d}' % size, value), 'Invalid native identity')


def positive(value):
    return (type(value) is int and 0 < value < 2**63 or
            type(value) is float and math.isfinite(value) and value > 0)


def validate_native(native, sources_by_id):
    """Return only a fully validated record. The caller must supply the verified public source inventory."""
    fields(native, (*METADATA, 'date', 'writer', 'writerHash', 'groups', 'signatures', 'unsupported'))
    day = native['date']
    require(type(day) is str and date.fromisoformat(day).isoformat() == day, 'Invalid native date')
    tag = native['stableTag']
    require(type(tag) is str and re.fullmatch(r'v[0-9]+\.[0-9]+\.[0-9]+', tag), 'Invalid release tag')
    digest(native['writer'], 40)
    digest(native['writerHash'])
    digest(native['sources'])
    for name, size in [('revisions', 40), ('binaryHashes', 64)]:
        values = native[name]
        fields(values, ARMS)
        for item in values.values():
            digest(item, size)
        require(len(set(values.values())) == len(ARMS), 'Duplicate reader identity')

    fields(native['groups'], NATIVE_SOURCES)
    fields(native['unsupported'], NATIVE_SOURCES)
    families = {name: {k for k, row in sources_by_id.items() if row['family'] == family}
                for name, family in NATIVE_SOURCES.items()}
    fields(native['signatures'], set.union(*families.values()))
    inputs = set()
    for name, ids in families.items():
        require(len(ids) >= 2, 'Native inputs require at least two graphs')
        group = native['groups'][name]
        fields(group, ('counts', 'blocks'))
        fields(group['counts'], ids)
        for key in ids:
            require(type(key) is str and re.fullmatch('[a-z][a-z0-9-]{0,62}', key)
                    and sources_by_id[key]['id'] == key, 'Invalid native graph id')
            counts = group['counts'][key]
            fields(counts, CASES)
            require(all(type(n) is int and n > 0 for n in counts.values()), 'Empty native graph contribution')
            proof = native['signatures'][key]
            fields(proof, ('inputSha256', 'owners', 'methods', 'native', 'control'))
            for column in ('inputSha256', 'native', 'control'):
                digest(proof[column])
            require(proof['native'] == proof['control'] and type(proof['owners']) is int
                    and type(proof['methods']) is int and 0 < proof['owners'] <= proof['methods'] == counts['methods'],
                    'Native signatures disagree with the control or graph')
            same = proof['inputSha256'] == sources_by_id[key]['sha256']
            require(same == (name == 'aar') and proof['inputSha256'] not in inputs,
                    'Expected distinct direct AAR and extracted DEX inputs')
            inputs.add(proof['inputSha256'])

        # The only permitted omission is a stable reader that demonstrably rejects node format 4.
        reason = native['unsupported'][name]
        require(reason in ({}, {'stable': UNSUPPORTED_V4}), 'Unknown incompatibility')
        orders = [('head', 'main'), ('main', 'head')] if reason else [
            ARMS[i:] + ARMS[:i] for i in range(len(ARMS))]
        blocks = group['blocks']
        require(type(blocks) is list and len(blocks) == len(orders), 'Incomplete native series')
        for block, order in zip(blocks, orders):
            fields(block, order)
            require(tuple(block) == order, 'Wrong native reader order')
            for sample in block.values():
                fields(sample, (*CASES, *RESOURCES))
                require(all(positive(sample[k]) for k in RESOURCES) and sample['elapsed'] > sample['ready'],
                        'Invalid native resource measurements')
                for case in CASES:
                    times = sample[case]
                    require(type(times) is list and len(times) == 20 and all(map(positive, times)),
                            'Invalid native pressure sample')
    return native


def load_native(directory, matrix, sources_by_id):
    """Bind the independent native run to the same reader builds and source inventory."""
    native = json.loads((directory/'native.json').read_bytes(), object_pairs_hook=unique)
    validate_native(native, sources_by_id)
    require(all(native[k] == matrix[k] for k in METADATA)
            and native['sources'] == hashlib.sha256((directory/'sources.json').read_bytes()).hexdigest(),
            'Native readers or source inventory differ from the comparison matrix')
    return native
