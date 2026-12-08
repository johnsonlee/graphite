package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.graph.GraphWorkBatchConsumer
import io.johnsonlee.graphite.ir.v1.FactInventory
import java.util.concurrent.TimeUnit.MILLISECONDS
import java.util.concurrent.locks.ReentrantLock

/** Keeps the checked inventory without making a cancelled query wait for another reader. */
internal class CheckedFactInventoryCache(private val read: (GraphWorkBatchConsumer?) -> FactInventory?) {
    private class Checked(val inventory: FactInventory?)

    private val lock = ReentrantLock()

    @Volatile
    private var checked: Checked? = null

    fun get(): FactInventory? = get(null)

    fun get(work: GraphWorkBatchConsumer?): FactInventory? {
        checked?.let { return it.inventory }
        lockForRead(work)
        try {
            // A cancelled or failed read publishes nothing, so another call can retry.
            return (checked ?: Checked(read(work)).also { checked = it }).inventory
        } finally {
            lock.unlock()
        }
    }

    private fun lockForRead(work: GraphWorkBatchConsumer?) {
        if (work == null) {
            lock.lockInterruptibly()
            return
        }
        do {
            // Waiting is not graph work. Still check a library caller's cancellation signal between attempts.
            work.consume(0)
        } while (!lock.tryLock(LOCK_WAIT_MILLIS, MILLISECONDS))
    }
}

private const val LOCK_WAIT_MILLIS = 10L
