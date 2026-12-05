package io.johnsonlee.graphite.schema.qualification

import io.johnsonlee.graphite.schema.checkText

/** Count the compact UTF-8 JSON emitted by the shared contract, including quoting and escaped controls. */
internal fun validateFrame(item: Any?): Int = FrameBudget().apply { visit(item, 1) }.size

private class FrameBudget {
    private var remaining = MAX_BYTES
    val size: Int get() = MAX_BYTES - remaining

    private fun charge(n: Int) {
        require(n <= remaining) { "Schema frame too large" }
        remaining -= n
    }

    private fun string(text: String) {
        checkText(text)
        charge(2)
        var i = 0
        while (i < text.length) {
            val c = text[i++]
            charge(when {
                c in ESCAPED -> 2
                c.code < SPACE -> UNICODE_ESCAPE_BYTES
                c.code < ASCII_END -> 1
                c.code < TWO_BYTES_END -> 2
                c.isHighSurrogate() -> { i++; SUPPLEMENTARY_BYTES }
                else -> THREE_BYTES
            })
        }
    }

    fun visit(value: Any?, depth: Int) {
        when (value) {
            null -> charge(NULL_BYTES)
            is String -> string(value)
            is Number, is Boolean -> charge(value.toString().length)
            is Map<*, *> -> {
                container(depth, value.size)
                for ((k, v) in value) { string(k as String); charge(1); visit(v, depth + 1) }
            }
            is List<*> -> {
                container(depth, value.size)
                value.forEach { visit(it, depth + 1) }
            }
            else -> error("Unexpected schema wire value")
        }
    }
    private fun container(depth: Int, size: Int) {
        require(depth <= MAX_WIRE_DEPTH) { "Wire nesting depth exceeded" }
        charge(2)
        charge((size - 1).coerceAtLeast(0))
    }
    companion object {
        private const val MAX_BYTES = 4 * 1024 * 1024
        private const val MAX_WIRE_DEPTH = 96
        private const val NULL_BYTES = 4
        private const val SUPPLEMENTARY_BYTES = 4
        private const val THREE_BYTES = 3
        private const val SPACE = 32
        private const val ASCII_END = 128
        private const val TWO_BYTES_END = 2048
        private const val UNICODE_ESCAPE_BYTES = 6
        private val ESCAPED = setOf('"', '\\', '\b', '\u000C', '\n', '\r', '\t')
    }
}
