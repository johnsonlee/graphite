package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.graph.ParallelGraphWorkBatchConsumer
import io.johnsonlee.graphite.ir.v1.FactInventory
import java.util.concurrent.CompletableFuture
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit.SECONDS
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.concurrent.thread
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertIs
import kotlin.test.assertNull
import kotlin.test.assertSame
import kotlin.test.assertTrue

class CheckedFactInventoryCacheTest {
    @Test
    fun `waiting reader can be interrupted while an inventory is being checked`() {
        val entered = CountDownLatch(1)
        val release = CountDownLatch(1)
        val inventory = FactInventory.getDefaultInstance()
        val cache = CheckedFactInventoryCache {
            entered.countDown()
            release.await()
            inventory
        }
        val first = CompletableFuture<FactInventory?>()
        val second = CompletableFuture<Throwable?>()
        val initializer = thread(isDaemon = true) {
            runCatching(cache::get).fold(first::complete, first::completeExceptionally)
        }
        val waiter = thread(start = false, isDaemon = true) {
            second.complete(runCatching(cache::get).exceptionOrNull())
        }
        try {
            assertTrue(entered.await(5, SECONDS))
            waiter.start()
            // Wait for the second reader to park at the lock rather than relying on a delay.
            val deadline = System.nanoTime() + SECONDS.toNanos(5)
            while (waiter.state != Thread.State.WAITING && System.nanoTime() < deadline) Thread.yield()
            assertEquals(Thread.State.WAITING, waiter.state)
            waiter.interrupt()
            assertIs<InterruptedException>(second.get(5, SECONDS))
        } finally {
            release.countDown()
            waiter.join(SECONDS.toMillis(5))
            initializer.join(SECONDS.toMillis(5))
        }
        assertSame(inventory, first.get(5, SECONDS))
        assertSame(inventory, cache.get())
    }

    @Test
    fun `a budgeted reader checks cancellation without charging while it waits`() {
        val entered = CountDownLatch(1)
        val release = CountDownLatch(1)
        val checked = CountDownLatch(1)
        val cancelled = AtomicBoolean()
        val cache = CheckedFactInventoryCache {
            entered.countDown()
            release.await()
            null
        }
        val first = thread(isDaemon = true) { cache.get() }
        val stopped = CompletableFuture<Throwable?>()
        val work = ParallelGraphWorkBatchConsumer { units ->
            assertEquals(0L, units)
            checked.countDown()
            if (cancelled.get()) throw InterruptedException()
        }
        val second = thread(start = false, isDaemon = true) {
            stopped.complete(runCatching { cache.get(work) }.exceptionOrNull())
        }
        try {
            assertTrue(entered.await(5, SECONDS))
            second.start()
            assertTrue(checked.await(5, SECONDS))
            cancelled.set(true)
            assertIs<InterruptedException>(stopped.get(5, SECONDS))
        } finally {
            release.countDown()
            first.join(SECONDS.toMillis(5))
            second.join(SECONDS.toMillis(5))
        }
    }

    @Test
    fun `an interrupted check can retry and cache an absent inventory`() {
        var attempts = 0
        val cache = CheckedFactInventoryCache {
            attempts++
            if (attempts == 1) throw InterruptedException()
            null
        }
        assertFailsWith<InterruptedException> { cache.get() }
        assertNull(cache.get())
        assertNull(cache.get())
        assertEquals(2, attempts)
    }
}
