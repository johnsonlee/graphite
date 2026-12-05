package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.LegacyNodeTags
import it.unimi.dsi.fastutil.longs.LongOpenHashSet
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReferenceArray

/** Positive proofs belong to one pinned graph generation. A historical posting may resolve to a different physical kind. */
internal class MappedNodeProofs {
    private val actualKinds = AtomicInteger()
    private val replacements = AtomicReferenceArray<LongOpenHashSet?>(LegacyNodeTags.COUNT)

    fun includes(mask: Int): Boolean = actualKinds.get() and mask == mask

    fun compatible(selected: BooleanArray): Boolean = selected.indices.none { selected[it] && replacements.get(it) != null }

    fun record(tag: Int, offset: Long): Boolean {
        val mask = actualKinds.get()
        val knownTag = tag in 0 until LegacyNodeTags.COUNT && mask and (1 shl tag) != 0
        return knownTag || (mask != 0 && (0 until replacements.length()).any { replacements.get(it)?.contains(offset) == true })
    }

    fun publish(mask: Int, replacedByKind: Array<LongOpenHashSet?>) {
        for (i in replacedByKind.indices) replacedByKind[i]?.let { replacements.compareAndSet(i, null, it) }
        actualKinds.getAndUpdate { it or mask }
    }
}
