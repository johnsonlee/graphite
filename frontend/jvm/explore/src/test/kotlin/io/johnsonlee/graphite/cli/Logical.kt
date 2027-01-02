package io.johnsonlee.graphite.cli

import java.io.ByteArrayOutputStream
import java.io.DataOutputStream
import java.util.TreeMap

// Namespace is the DataFlow record. The only other attributes are source, destination and kind.
data class SemanticFlow(val source: Int, val target: Int, val kind: String) : Comparable<SemanticFlow> {
    override fun compareTo(other: SemanticFlow): Int {
        val bySource = source.compareTo(other.source)
        if (bySource != 0) return bySource
        val byTarget = target.compareTo(other.target)
        return if (byTarget != 0) byTarget else kind.compareTo(other.kind)
    }
}
class FlowBag {
    private val rows = TreeMap<SemanticFlow, Int>()
    fun add(flow: SemanticFlow) {
        check(flow.source >= 0 && flow.target >= 0)
        rows[flow] = Math.incrementExact(rows[flow] ?: 0)
    }
    fun encode(): ByteArray {
        val buffer = ByteArrayOutputStream()
        DataOutputStream(buffer).use { output ->
            output.writeInt(1)
            output.writeInt(rows.size)
            for ((flow, count) in rows) {
                output.writeInt(flow.source)
                output.writeInt(flow.target)
                val name = flow.kind.toByteArray(Charsets.US_ASCII)
                check(name.isNotEmpty() && name.size <= 255 && name.toString(Charsets.US_ASCII) == flow.kind)
                output.writeByte(name.size)
                output.write(name)
                output.writeInt(count)
            }
        }
        return buffer.toByteArray()
    }
}

fun proveOrdering() {
    val a = SemanticFlow(11, 17, "ASSIGN")
    val b = a.copy(kind = "PARAMETER_PASS")
    val c = SemanticFlow(17, 11, "ASSIGN")
    fun bag(vararg items: SemanticFlow) = FlowBag().also { items.forEach(it::add) }.encode()
    val truth = bag(a, b, c, a)
    check(truth.contentEquals(bag(c, a, a, b)))
    check(!truth.contentEquals(bag(a, b, c)))
    check(!truth.contentEquals(bag(a, a, c, a)))
    check(!truth.contentEquals(bag(a, b, a, a)))
    check(!truth.contentEquals(bag(a, b, c, c)))
}

// Fixture encoding only. No physical edge position or runtime enum ordinal participates.
internal val flowNames = listOf(
    "ASSIGN", "PARAMETER_PASS", "RETURN_VALUE", "FIELD_STORE", "FIELD_LOAD",
    "ARRAY_STORE", "ARRAY_LOAD", "CAST", "PHI"
)

internal fun flowKey(source: Int, target: Int, kind: String): Long {
    val tag = flowNames.indexOf(kind)
    require(source in 0 until (1 shl 29) && target in 0 until (1 shl 29) && tag in 0..15)
    return (source.toLong() shl 33) or (target.toLong() shl 4) or tag.toLong()
}
