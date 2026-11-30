package io.johnsonlee.graphite.graph

import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.NodeId

/** A persisted graph supplied bytes that cannot represent a valid record in its declared encoding. */
class GraphIntegrityException(message: String) : IllegalArgumentException(message)

/** A persisted graph declares a record or format this reader cannot interpret. */
class UnsupportedGraphEncodingException(message: String) : IllegalArgumentException(message)

/** Optional contract for a graph that defers decoding persisted nodes. A null scope covers every physical kind. */
interface PersistedNodeIntegrity {
    /** Missing lookup IDs return null. Present but unreadable records raise a typed error. */
    fun checkedNode(id: NodeId, check: () -> Unit): Node?

    fun validateNodeRecords(types: Set<Class<out Node>>?, check: () -> Unit)

    /** Check the opposite endpoint of every matching edge from the specified lookup domain, before row filtering. */
    fun validateRelationshipRecords(sourceType: Class<out Node>, edgeTypes: Set<String>, incoming: Boolean, check: () -> Unit)
}
