package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.FieldDescriptor
import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.TypeDescriptor
import java.io.DataInput
import java.io.DataOutputStream

internal fun collectGraphNodeStrings(nodes: Iterable<Node>, dest: MutableSet<String>) {
    for (node in nodes) collectNodeStrings(node, dest)
}

internal fun writeOptionalString(dos: DataOutputStream, value: String?, strings: StringTable) {
    dos.writeBoolean(value != null)
    if (value != null) dos.writeInt(strings.indexOf(value))
}

internal fun writeFieldDescriptor(dos: DataOutputStream, field: FieldDescriptor, strings: StringTable) {
    dos.writeInt(strings.indexOf(field.declaringClass.className))
    dos.writeInt(strings.indexOf(field.name))
    dos.writeInt(strings.indexOf(field.type.className))
}

internal fun readFieldDescriptor(dis: DataInput, strings: StringTable): FieldDescriptor =
    FieldDescriptor(
        TypeDescriptor(strings.get(dis.readInt())),
        strings.get(dis.readInt()),
        TypeDescriptor(strings.get(dis.readInt()))
    )

internal fun writeAnnotationValues(dos: DataOutputStream, values: Map<String, Any?>, strings: StringTable) {
    dos.writeInt(values.size)
    for ((key, value) in values) {
        dos.writeInt(strings.indexOf(key))
        writeGraphValue(dos, value, strings)
    }
}

internal fun readAnnotationValues(dis: DataInput, strings: StringTable, formatVersion: Int): Map<String, Any?> {
    val count = dis.readInt()
    val values = mutableMapOf<String, Any?>()
    repeat(count) {
        val key = strings.get(dis.readInt())
        values[key] = readGraphAnnotationValue(dis, strings, formatVersion)
    }
    return values
}

/** Ordinal and origin are bound sidecar data and occupy no bytes in the node record. */
internal fun callSiteWithOrdinals(
    id: NodeId,
    caller: MethodDescriptor,
    callee: MethodDescriptor,
    lineNumber: Int?,
    receiver: NodeId?,
    arguments: List<NodeId>,
    ordinals: CallSiteOrdinals
): CallSiteNode {
    val ordinal = ordinals[id.value]
    val origin = if (ordinal != null && ordinal < 0) ordinals.origin(id.value) else null
    return CallSiteNode(id, caller, callee, lineNumber, receiver, arguments, ordinal, origin)
}
