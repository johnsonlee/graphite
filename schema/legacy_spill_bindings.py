"""JVM private spill binding v1: inline UTF-8, interned types/methods, and appended call-site provenance."""


def spill_codec(nodes, symbol, header):
    reads = {
        'i32': 's.readInt()', 'i64': 's.readLong()', 'f32': 's.readFloat()',
        'f64': 's.readDouble()', 'bool': 's.readBoolean()',
        'string': 'readString(s)', 'type': 'readTypeDescriptor(s, nodeTypes)',
        'method': 'readMethodDescriptor(s, nodeMethods)',
        'field': 'FieldDescriptor(readTypeDescriptor(s, nodeTypes), readString(s), readTypeDescriptor(s, nodeTypes))',
        'optional-string': 'if (s.readBoolean()) readString(s) else null',
        'optional-type': 'if (s.readBoolean()) readTypeDescriptor(s, nodeTypes) else null',
        'sentinel-i32': 's.readInt().takeUnless { it == -1 }',
        'sentinel-id': 's.readInt().takeUnless { it == -1 }?.let(::NodeId)',
        'ids': '(0 until s.readInt()).map { NodeId(s.readInt()) }',
        'value': 'readAnyValue(s, nodeTypes)',
        'values': '(0 until s.readInt()).map { readAnyValue(s, nodeTypes) }',
        'annotation-values': 'readSpillAttributes(s, nodeTypes)',
    }
    writes = {
        'i32': 'dos.writeInt(@)', 'i64': 'dos.writeLong(@)', 'f32': 'dos.writeFloat(@)',
        'f64': 'dos.writeDouble(@)', 'bool': 'dos.writeBoolean(@)',
        'string': 'writeString(dos, @)', 'type': 'writeTypeDescriptor(dos, @)',
        'method': 'writeMethodDescriptor(dos, @)',
        'field': 'writeTypeDescriptor(dos, @.declaringClass)\nwriteString(dos, @.name)\nwriteTypeDescriptor(dos, @.type)',
        'optional-string': 'dos.writeBoolean(@ != null)\nif (@ != null) writeString(dos, @)',
        'optional-type': 'dos.writeBoolean(@ != null)\nif (@ != null) writeTypeDescriptor(dos, @)',
        'sentinel-i32': 'dos.writeInt(@ ?: -1)',
        'sentinel-id': 'dos.writeInt(@?.value ?: -1)',
        'ids': 'dos.writeInt(@.size)\nfor (id in @) dos.writeInt(id.value)',
        'value': 'writeAnyValue(dos, @)',
        'values': 'dos.writeInt(@.size)\nfor (value in @) writeAnyValue(dos, value)',
        'annotation-values': 'dos.writeInt(@.size)\nfor ((key, value) in @) {\n    writeString(dos, key)\n    writeAnyValue(dos, value)\n}',
    }
    # Unlike graph.nodedata, spill v1 appends these declared roles directly.
    extras = {
        'call-site-ordinal': ('ordinal', 's.readInt().takeUnless { it == Int.MIN_VALUE }', 'dos.writeInt(node.ordinal ?: Int.MIN_VALUE)'),
        'call-site-origin': ('origin', 's.readInt().takeUnless { it == -1 }?.let(::NodeId)', 'dos.writeInt(node.origin?.value ?: -1)'),
    }
    imports = {'Node', 'NodeId', 'TypeDescriptor', 'MethodDescriptor', 'FieldDescriptor', 'LegacyNodeTags'} | {n['name'] for n in nodes}
    lines = [header, '// Private spill binding v1; not the persisted graph.nodedata layout.',
             'package io.johnsonlee.graphite.graph', '']
    lines += [f'import io.johnsonlee.graphite.core.{name}' for name in sorted(imports)]
    lines += [f'import io.johnsonlee.graphite.graph.MmapGraphBuilder.Companion.{name}' for name in
              ['readAnyValue', 'readMethodDescriptor', 'readString', 'readTypeDescriptor', 'writeString']]
    lines += ['import java.io.DataInput', 'import java.io.DataOutput', '',
              '@Suppress("CyclomaticComplexMethod", "LongMethod") // One straight-line case per schema kind.',
              'internal fun readSpillNode(s: DataInput, nodeMethods: List<MethodDescriptor>, nodeTypes: List<TypeDescriptor>): Node {',
              '    val id = NodeId(s.readInt())', '    return when (val tag = s.readByte().toInt()) {']
    for n in nodes:
        args = ['id = id'] + [f'{f["name"]} = {reads[f["wire"]]}' for f in n['fields']]
        for role in n.get('additionalRoles', []):
            if role['source'] == 'null':
                continue
            name, read, _ = extras[role['source']]
            args.append(f'{name} = {read}')
        lines += [f'        LegacyNodeTags.{symbol(n)} -> {n["name"]}(',
                  '            ' + ',\n            '.join(args) + ')']
    lines += ['        else -> error("Unknown node type tag: $tag")', '    }', '}', '',
              'private fun readSpillAttributes(s: DataInput, nodeTypes: List<TypeDescriptor>): Map<String, Any?> {',
              '    val count = s.readInt()', '    val result = mutableMapOf<String, Any?>()',
              '    repeat(count) {', '        val key = readString(s)', '        result[key] = readAnyValue(s, nodeTypes)',
              '    }', '    return result', '}', '',
              '@Suppress("CyclomaticComplexMethod", "LongMethod") // One straight-line case per schema kind.',
              'internal fun MmapGraphBuilder.writeSpillNode(dos: DataOutput, node: Node) {',
              '    dos.writeInt(node.id.value)', '    when (node) {']
    for n in nodes:
        lines += [f'        is {n["name"]} -> {{', f'            dos.writeByte(LegacyNodeTags.{symbol(n)})']
        for f in n['fields']:
            lines += ['            ' + line for line in writes[f['wire']].replace('@', f'node.{f["name"]}').splitlines()]
        for role in n.get('additionalRoles', []):
            if role['source'] != 'null':
                lines.append('            ' + extras[role['source']][2])
        lines += ['        }']
    lines += ['    }', '}']
    return '\n'.join(lines) + '\n'
