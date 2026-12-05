package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.FieldNode
import io.johnsonlee.graphite.core.LegacyNodeTags
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.ParameterNode
import io.johnsonlee.graphite.core.ReturnNode
import io.johnsonlee.graphite.core.checkThreadInterrupted
import io.johnsonlee.graphite.graph.DeclaredTypeTable
import io.johnsonlee.graphite.graph.GraphWorkConsumer
import io.johnsonlee.graphite.graph.StringMatchMode
import java.nio.ByteBuffer
import java.util.concurrent.CancellationException

/** Reads only possible string references. The caller must evaluate the exact predicate on survivors. */
internal class MappedPropertyTextCandidates(
    private val data: ByteBuffer,
    private val offsets: NodeOffsetIndex,
    private val types: NodeTypeIndex,
    private val strings: StringTable,
    private val declaredTypes: DeclaredTypeTable = DeclaredTypeTable.EMPTY
) {
    fun ids(type: Class<out Node>, fragments: List<String>, work: GraphWorkConsumer?): Sequence<Int> = sequence {
        val declaredKinds = declaredKinds(type, fragments)
        val matchers =
            fragments
                .map { fragment ->
                    val predicate = StringPredicateKey(null, StringMatchMode.CONTAINS, fragment)
                    // A byte per string avoids repeated decompression while capping each cache at 1 MiB.
                    // Larger dictionaries retain the existing small collision cache.
                    if (strings.size() <= DENSE_MATCHER_LIMIT) {
                        BoundedStringMatcher(strings, predicate, DENSE_MATCHER_LIMIT)
                    } else {
                        BoundedStringMatcher(strings, predicate)
                    }
                }
                .toTypedArray()
        var inspected = 0
        for (id in types.ids(type)) {
            if ((inspected++ and CANCELLATION_MASK) == 0) {
                checkThreadInterrupted { CancellationException("Property text scan interrupted") }
            }
            work?.consume()
            val offset = offsets.offset(id).toInt()
            if (declaredKind(data.get(offset + Int.SIZE_BYTES).toInt()) and declaredKinds != 0 ||
                matchers.all { matcher -> mightMatch(offset, matcher) })
                yield(id)
        }
    }

    private fun declaredKinds(type: Class<out Node>, fragments: List<String>): Int {
        var kinds = 0
        if (type.isAssignableFrom(FieldNode::class.java) && declaredTypes.fields.isNotEmpty()) kinds = kinds or FIELD
        if (declaredTypes.methods.isNotEmpty()) {
            if (type.isAssignableFrom(ParameterNode::class.java)) kinds = kinds or PARAMETER
            if (type.isAssignableFrom(ReturnNode::class.java)) kinds = kinds or RETURN
        }
        return if (kinds != 0 && declaredTextMayMatch(declaredTypes, fragments)) kinds else 0
    }

    private fun declaredKind(tag: Int): Int =
        when (tag) {
            LegacyNodeTags.TAG_FIELD_NODE -> FIELD
            LegacyNodeTags.TAG_PARAMETER_NODE -> PARAMETER
            LegacyNodeTags.TAG_RETURN_NODE -> RETURN
            else -> 0
        }

    private fun mightMatch(offset: Int, matcher: BoundedStringMatcher): Boolean {
        val fields = offset + NODE_HEADER_BYTES
        val tag = data.get(offset + Int.SIZE_BYTES).toInt()
        if (isNonStringConstant(tag)) return false
        return when (tag) {
            LegacyNodeTags.TAG_STRING_CONSTANT,
            LegacyNodeTags.TAG_CLASS_CONSTANT -> matches(fields, matcher)
            LegacyNodeTags.TAG_LOCAL_VARIABLE,
            LegacyNodeTags.TAG_PARAMETER_NODE -> matchesRange(fields, methodEnd(fields + 2 * Int.SIZE_BYTES), matcher)
            LegacyNodeTags.TAG_FIELD_NODE -> matchesRange(fields, fields + FIELD_STRING_BYTES, matcher)
            LegacyNodeTags.TAG_CALL_SITE_NODE -> matchesRange(fields, methodEnd(methodEnd(fields)), matcher)
            LegacyNodeTags.TAG_RETURN_NODE -> {
                val end = methodEnd(fields)
                matchesRange(fields, end, matcher) || optionalStringMatches(end, matcher)
            }
            LegacyNodeTags.TAG_RESOURCE_FILE_NODE ->
                matchesRange(fields, fields + RESOURCE_FILE_STRING_BYTES, matcher) ||
                    optionalStringMatches(fields + RESOURCE_FILE_STRING_BYTES, matcher)
            // Heterogeneous values and dynamic annotation accessors need their complete semantics.
            else -> true
        }
    }

    private fun isNonStringConstant(tag: Int): Boolean =
        tag in LegacyNodeTags.TAG_INT_CONSTANT..LegacyNodeTags.TAG_NULL_CONSTANT && tag != LegacyNodeTags.TAG_STRING_CONSTANT

    private fun optionalStringMatches(position: Int, matcher: BoundedStringMatcher): Boolean =
        data.get(position).toInt() != 0 && matches(position + 1, matcher)

    private fun methodEnd(position: Int): Int = position + (METHOD_FIXED_INTS + data.getInt(position + 2 * Int.SIZE_BYTES)) * Int.SIZE_BYTES

    private fun matchesRange(start: Int, end: Int, matcher: BoundedStringMatcher): Boolean {
        var position = start
        while (position < end) {
            // Counts and indexes inside this range may be mistaken for string IDs. That
            // creates only false positives, removed by the authoritative predicate.
            if (matches(position, matcher)) return true
            position += Int.SIZE_BYTES
        }
        return false
    }

    private fun matches(position: Int, matcher: BoundedStringMatcher): Boolean {
        val stringId = data.getInt(position)
        return stringId >= 0 && stringId < strings.size() && matcher.matches(stringId)
    }

    private companion object {
        const val FIELD = 1
        const val PARAMETER = 2
        const val RETURN = 4
        const val DENSE_MATCHER_LIMIT = 1 shl 20
        const val NODE_HEADER_BYTES = Int.SIZE_BYTES + 1
        const val METHOD_FIXED_INTS = 4
        const val FIELD_STRING_BYTES = 3 * Int.SIZE_BYTES
        const val RESOURCE_FILE_STRING_BYTES = 3 * Int.SIZE_BYTES
        const val CANCELLATION_MASK = 255
    }
}
