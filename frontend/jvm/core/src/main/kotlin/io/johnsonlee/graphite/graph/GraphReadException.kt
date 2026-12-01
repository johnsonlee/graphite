package io.johnsonlee.graphite.graph

import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.NodeId
import java.util.function.IntPredicate

/** A persisted graph supplied bytes that cannot represent a valid record in its declared encoding. */
class GraphIntegrityException(message: String) : IllegalArgumentException(message)

/** A persisted graph declares a record or format this reader cannot interpret. */
class UnsupportedGraphEncodingException(message: String) : IllegalArgumentException(message)

/** Optional contract for a graph that defers decoding persisted nodes. A null scope covers every physical kind. */
interface PersistedNodeIntegrity {
    /** Validate the complete selected data and indicate whether typed column offsets fit every occurrence. */
    fun checkedColumnLayout(type: Class<out Node>, check: () -> Unit): Boolean {
        validateNodeRecords(setOf(type), check)
        return true
    }

    /** Missing lookup IDs return null. Present but unreadable records raise a typed error. */
    fun checkedNode(id: NodeId, check: () -> Unit): Node?

    /** Verify the posting multiset, without dereferencing unconsumed direct members. */
    fun validateNodeMembers(type: Class<out Node>, check: () -> Unit)

    /** Enumerate the stored posting sequence, checking members and each record requested by the caller. */
    fun checkedNodes(
        type: Class<out Node>, posting: IntPredicate? = null, inspected: GraphWorkConsumer? = null, check: () -> Unit
    ): Sequence<Node>

    /** Count occurrences, including duplicates, after verifying the complete lookup inventory. */
    fun checkedNodeCount(type: Class<out Node>, check: () -> Unit): Long

    /** A null result leaves the ordinary checked enumeration available when this graph has no string accelerator. */
    fun <T : Node> checkedStringNodes(
        type: Class<T>, predicate: StringPropertyPredicate, limit: Int, work: GraphWorkConsumer?, check: () -> Unit
    ): Sequence<T>? = null

    fun <T : Node> checkedStringNodes(
        type: Class<T>, predicates: List<StringPropertyPredicate>, limit: Int, work: GraphWorkConsumer?, check: () -> Unit
    ): Sequence<T>? = null

    /** Project through the same checked string search without allocating full nodes for returned rows. */
    fun checkedStringRows(
        type: Class<out Node>, predicates: List<StringPropertyPredicate>, properties: List<String>, limit: Int,
        work: GraphWorkConsumer?, check: () -> Unit
    ): List<StringPropertyProjectionRow>? = null

    fun validateNodeRecords(types: Set<Class<out Node>>?, check: () -> Unit)

    /** Check the opposite endpoint of every matching edge from the specified lookup domain, before row filtering. */
    fun validateRelationshipRecords(sourceType: Class<out Node>, edgeTypes: Set<String>, incoming: Boolean, check: () -> Unit)
}
