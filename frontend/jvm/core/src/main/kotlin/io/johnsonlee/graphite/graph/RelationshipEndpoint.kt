package io.johnsonlee.graphite.graph

import java.util.function.IntPredicate
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.core.NodeId

/** Identity of the current record in a retained graph. The original lookup slot can differ from its header ID. */
interface RelationshipEndpoint {
    val id: NodeId
    val type: Class<out Node>
    /** Validate the complete physical record framing without resolving payload properties. */
    fun checkFrame()
    /** Resolve and validate this record's payload, including the references required for materialization. */
    fun read(): Node
    /** Resolve only the requested property when the retained storage supports it. */
    fun property(name: String, fallback: () -> Any?): Any? = fallback()
    /** Extend schema-provided keys with contextual keys, consuming only evidence required for their presence. */
    fun propertyKeys(fixed: List<String>, declared: List<String>, fallback: () -> List<String>): List<String> = fallback()
    /** The complete callee identity, without requiring other CallSite properties. */
    fun callSiteCallee(): MethodDescriptor? = (read() as? CallSiteNode)?.callee
}

/** Mapped readers can traverse endpoint identities without decoding unused properties. */
interface RelationshipEndpointSource {
    fun endpoint(id: NodeId, check: () -> Unit): RelationshipEndpoint?
    fun endpoints(
        type: Class<out Node>, posting: IntPredicate?,
        inspected: GraphWorkConsumer?, check: () -> Unit
    ): Sequence<RelationshipEndpoint>
}
