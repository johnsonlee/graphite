package io.johnsonlee.graphite.webgraph

import java.lang.ref.Cleaner
import java.nio.file.Files
import java.nio.file.Path

/**
 * The file mappings of closed graphs that the collector has not released yet, held to a budget.
 *
 * A mapped buffer is unmapped when the collector finds it unreachable. The JDK this project targets has no supported way to unmap one,
 * and unmapping it by hand behind a reader that still holds it would read freed memory, so closing a graph cannot release its
 * mappings: they stay until a collection reaches the generation the buffers were promoted to. A process that opens and closes graphs
 * while allocating little runs young collections only, and every graph it has closed stays mapped: the 64-graph fixture build held
 * 0.83 GiB of them in its read-back phase, on top of the heap (Attempt327).
 *
 * So a closed graph is counted here until the collector releases it, and the collector is asked to run, as `java.nio` asks it when
 * direct buffers exceed their limit, when three things hold at a close:
 * - more than [budgetBytes] of graphs closed before this one are still counted (the graph being closed is held by its caller, so no
 *   collection now could release it: a process that opens one graph and closes it is never asked);
 * - more than [budgetBytes] have been closed since the last request, so a caller that keeps its closed graphs reachable is asked once
 *   per budget it closes, never once per close;
 * - no other mapped graph is open. A process with an open graph may be serving it, and a collection it did not need is a pause in
 *   every request: such a process is never asked, and releases mappings as it did before this class existed. The count is kept, and
 *   the request is made when its last graph closes.
 *
 * The decision and the request are one step under this object's monitor, and so is [opened]: a graph cannot become open between the
 * moment none was found open and the end of the request, so the third condition holds for as long as the collection runs, not only
 * when it was decided (review of #229: with the request made after the monitor was released, another thread's graph was open at a
 * third of the requests of a last-close/new-open race). A graph being loaded on another thread registers when the request returns.
 *
 * Under `-XX:+DisableExplicitGC` the request does nothing and mappings are released as they were before.
 */
internal class ClosedGraphMappings(private val budgetBytes: Long, private val collect: () -> Unit) {
    private val cleaner: Cleaner by lazy { Cleaner.create() }
    private var open = 0
    private var unreleased = 0L
    private var closedSinceRequest = 0L

    /** Counts a mapped graph as open, until [closed]. Waits for a request in progress: none is made while a graph is open. */
    @Synchronized
    fun opened() {
        open++
    }

    /**
     * Counts [bytes] of mappings of a graph that was [opened] and is now closed, until [owner], a buffer that maps one of its files,
     * is collected.
     */
    fun closed(owner: Any, bytes: Long) {
        if (bytes > 0L) cleaner.register(owner, Released(this, bytes))
        closeAndAsk(maxOf(bytes, 0L))
    }

    /** The mapped bytes of closed graphs the collector has not released. */
    @Synchronized fun unreleasedBytes(): Long = unreleased

    /** The mapped graphs opened and not yet closed. */
    @Synchronized fun openGraphs(): Int = open

    /** The monitor is held across the request, so [opened] cannot complete until the collection has run. */
    @Synchronized
    private fun closeAndAsk(bytes: Long) {
        open--
        val closedBefore = unreleased
        unreleased += bytes
        closedSinceRequest += bytes
        if (open > 0 || closedBefore <= budgetBytes || closedSinceRequest <= budgetBytes) return
        closedSinceRequest = 0L
        collect()
    }

    @Synchronized
    private fun released(bytes: Long) {
        unreleased -= bytes
    }

    /** Runs when the collector releases a closed graph; holds no reference to it. */
    internal class Released(private val mappings: ClosedGraphMappings, private val bytes: Long) : Runnable {
        override fun run() = mappings.released(bytes)
    }

    companion object {
        /** A quarter of a gibibyte: several large graphs, and a small share of any heap that maps them. */
        internal const val PROCESS_BUDGET_BYTES = 256L shl 20

        /** The mappings of every graph this process closes. */
        val process = ClosedGraphMappings(PROCESS_BUDGET_BYTES, System::gc)

        /** The size of the files in [dir], the bound of what a graph loaded from it maps. */
        fun mappableBytes(dir: Path): Long =
            Files.list(dir).use { files -> files.filter(Files::isRegularFile).mapToLong(Files::size).sum() }
    }
}
