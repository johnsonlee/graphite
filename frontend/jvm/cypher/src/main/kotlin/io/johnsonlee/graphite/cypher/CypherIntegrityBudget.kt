package io.johnsonlee.graphite.cypher

import java.util.concurrent.atomic.AtomicLong

/** Independent cap on persisted-reader checkpoints for one logical request, shared across graphs and UNION branches. */
data class CypherIntegrityBudget(val maxChecks: Long = DEFAULT_MAX_CHECKS) {
    init {
        require(maxChecks > 0) { "maxChecks must be positive" }
    }

    companion object {
        const val DEFAULT_MAX_CHECKS = 100_000_000L
    }
}

class CypherIntegrityBudgetExceededException(val maxChecks: Long) :
    RuntimeException("Cypher integrity budget exceeded after $maxChecks reader checkpoints")

internal class IntegrityMeter(
    private val budget: CypherIntegrityBudget = CypherIntegrityBudget(),
    private val signal: CypherCancellationSignal? = null
) {
    private val used = AtomicLong()
    val checksConsumed: Long get() = used.get()

    fun check() {
        signal?.throwIfCancelled()
        while (true) {
            val current = used.get()
            if (current >= budget.maxChecks) throw CypherIntegrityBudgetExceededException(budget.maxChecks)
            if (used.compareAndSet(current, current + 1)) return
        }
    }
}
