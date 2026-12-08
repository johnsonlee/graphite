package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.ir.v1.FactInventory
import java.util.concurrent.locks.ReentrantLock

/** Keeps the checked inventory without making a cancelled query wait for another reader. */
internal class CheckedFactInventoryCache(private val read: () -> FactInventory?) {
    private class Checked(val inventory: FactInventory?)

    private val lock = ReentrantLock()

    @Volatile
    private var checked: Checked? = null

    fun get(): FactInventory? {
        checked?.let { return it.inventory }
        lock.lockInterruptibly()
        try {
            // A cancelled or failed read publishes nothing, so another call can retry.
            return (checked ?: Checked(read()).also { checked = it }).inventory
        } finally {
            lock.unlock()
        }
    }
}
