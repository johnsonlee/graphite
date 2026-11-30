package io.johnsonlee.graphite.graph

import kotlin.test.Test
import kotlin.test.assertEquals

class GraphReadExceptionTest {
    @Test
    fun `persisted integrity and unsupported format retain distinct public diagnoses`() {
        val failures: List<IllegalArgumentException> = listOf(
            GraphIntegrityException("Node 7 has a dangling receiver 12"),
            UnsupportedGraphEncodingException("Node 7 declares unknown tag 255")
        )
        assertEquals(listOf("invalid: Node 7 has a dangling receiver 12", "unsupported: Node 7 declares unknown tag 255"),
            failures.map {
                when (it) {
                    is GraphIntegrityException -> "invalid: ${it.message}"
                    is UnsupportedGraphEncodingException -> "unsupported: ${it.message}"
                    else -> throw it
                }
            })
    }
}
