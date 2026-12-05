package io.johnsonlee.graphite.webgraph

import java.util.function.IntPredicate
import io.johnsonlee.graphite.graph.GraphWorkConsumer
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.graph.UnsupportedGraphEncodingException
import io.johnsonlee.graphite.graph.GraphIntegrityException
import io.johnsonlee.graphite.graph.RelationshipEndpoint

internal fun MappedGraphContext.endpoint(lookup: NodeId, check: () -> Unit): RelationshipEndpoint? {
    check()
    if (lookup.value !in 0 until nodeOffsets.size) return null
    val frames = physicalFrames(check)
    val offset = frames.offset(lookup.value)
    return if (offset == -1L) null else mappedEndpoint(frames, offset, check)
}

private fun MappedGraphContext.mappedEndpoint(frames: LegacyPhysicalFrames, offset: Long, check: () -> Unit): RelationshipEndpoint {
    integrity(offset >= 0 && offset <= mappedNodeData.limit() - Int.SIZE_BYTES - 1L) { "Invalid node header at $offset" }
    val headerId = mappedNodeData.getInt(offset.toInt())
    val tag = mappedNodeData.get(offset.toInt() + Int.SIZE_BYTES).toUByte().toInt()
    val kind = nodeClassForTag(tag) ?: throw UnsupportedGraphEncodingException("Unknown persisted node tag $tag")
    frames.checkTag(offset, tag)
    return object : RelationshipEndpoint {
        override val id = NodeId(headerId)
        override val type = kind
        override fun checkFrame() {
            frames.validate(offset, ByteBufferDataInput(mappedNodeData, offset.toInt()), nodeDataVersion, null, check, member = null)
        }
        override fun property(name: String, fallback: () -> Any?): Any? =
            readSelectedProperty(frames, offset, name, check, fallback)
        override fun propertyKeys(fixed: List<String>, declared: List<String>, fallback: () -> List<String>): List<String> =
            readSelectedKeys(frames, offset, fixed, declared, check)
        override fun callSiteCallee() = readSelectedCallee(frames, offset, check)
        override fun toString(): String = read().toString()
        override fun read(): Node = readNodeAt(offset, check)
    }
}

internal fun MappedGraphContext.endpoints(
    type: Class<out Node>, posting: IntPredicate?, inspected: GraphWorkConsumer?,
    check: () -> Unit
): Sequence<RelationshipEndpoint> = sequence {
    verifyOccurrenceMembers(type, check)
    for (id in nodeTypeIndex.ids(type)) {
        check()
        inspected?.consume()
        if (posting == null || posting.test(id)) {
            val endpoint = endpoint(NodeId(id), check) ?: throw GraphIntegrityException("Type posting refers to absent node $id")
            if (posting == null || type.isAssignableFrom(endpoint.type)) yield(endpoint)
        }
    }
}
