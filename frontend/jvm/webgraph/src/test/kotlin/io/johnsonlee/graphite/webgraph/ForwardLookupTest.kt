package io.johnsonlee.graphite.webgraph

import it.unimi.dsi.webgraph.ImmutableGraph
import java.util.concurrent.CyclicBarrier
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import kotlin.test.Test
import kotlin.test.assertEquals

class ForwardLookupTest {
    private class Decoder(private val shift: Int = 0) : ImmutableGraph() {
        val requests = IntArray(6)
        private val degrees = intArrayOf(1024, 1023, 16384, 16385, 0, 1024)
        private val shared = IntArray(degrees.max())

        override fun numNodes() = 65536
        override fun copy() = Decoder(shift)
        override fun randomAccess() = true
        override fun outdegree(node: Int) = degrees[node]
        override fun successorArray(node: Int): IntArray {
            check(Thread.holdsLock(this))
            requests[node]++
            for (i in 0 until degrees[node]) shared[i] = 2 * i + (node + shift) % 2
            return shared
        }
    }

    @Test
    fun `reuse one large list without exposing decoder scratch or retaining extremes`() {
        val decoder = Decoder()
        val lookup = ForwardLookup(decoder)
        assertEquals(1023, lookup.position(0, 2046))
        assertEquals(-1025, lookup.position(0, 2048))
        assertEquals(-1, lookup.position(4, 0))
        repeat(2) {
            assertEquals(1022, lookup.position(1, 2045))
            assertEquals(16384, lookup.position(3, 32769))
        }
        assertEquals(1, lookup.position(0, 2))
        assertEquals(1, decoder.requests[0])
        assertEquals(2, decoder.requests[1])
        assertEquals(2, decoder.requests[3])
        assertEquals(16383, lookup.position(2, 32766))
        assertEquals(0, lookup.position(2, 0))
        assertEquals(1, decoder.requests[2])
        assertEquals(0, lookup.position(0, 0))
        assertEquals(2, decoder.requests[0])
        assertEquals(-1, ForwardLookup(Decoder(1)).position(0, 0))
    }

    @Test
    fun `parallel misses and eviction keep each source and its array together`() {
        val decoder = Decoder()
        val lookup = ForwardLookup(decoder)
        val pool = Executors.newFixedThreadPool(4)
        val barrier = CyclicBarrier(4)
        try {
            val tasks = List(4) { lane ->
                pool.submit {
                    barrier.await(10, TimeUnit.SECONDS)
                    assertEquals(lane, lookup.position(0, lane * 2))
                    barrier.await(10, TimeUnit.SECONDS)
                    assertEquals(1, decoder.requests[0])
                    barrier.await(10, TimeUnit.SECONDS)
                    repeat(256) { i ->
                        val source = if ((lane + i) % 2 == 0) 0 else 5
                        assertEquals(i, lookup.position(source, 2 * i + source % 2))
                    }
                }
            }
            tasks.forEach { it.get(30, TimeUnit.SECONDS) }
        } finally {
            pool.shutdownNow()
            pool.awaitTermination(30, TimeUnit.SECONDS)
        }
    }
}
