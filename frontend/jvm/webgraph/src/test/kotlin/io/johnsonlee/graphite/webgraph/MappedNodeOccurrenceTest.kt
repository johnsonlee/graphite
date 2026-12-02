package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.cypher.CrossGraphCypherExecutor
import io.johnsonlee.graphite.cypher.CypherGraph
import io.johnsonlee.graphite.cypher.RESULT_METADATA_KEY
import io.johnsonlee.graphite.cypher.RESULT_GRAPH_IDS_KEY
import io.johnsonlee.graphite.cypher.CypherExecutor
import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.StringConstant
import io.johnsonlee.graphite.core.TypeDescriptor
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.LegacyNodeTags
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.graph.SplitGraphWorkBatchConsumer
import io.johnsonlee.graphite.graph.StringMatchMode
import io.johnsonlee.graphite.graph.StringPropertyPredicate
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.graph.GraphIntegrityException
import java.io.RandomAccessFile
import java.nio.file.Files
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull
import kotlin.test.assertFailsWith

class MappedNodeOccurrenceTest {
    private fun aliases(
        owners: List<Int>, targets: Map<Int, Int>, postings: List<Int>, tag: Int = LegacyNodeTags.TAG_INT_CONSTANT,
        node: (Int) -> Node = { IntConstant(NodeId(it), it) }, verify: (MappedWebGraphBackedGraph) -> Unit
    ) {
        val dir = Files.createTempDirectory("node-occurrences")
        try {
            val nodes = DefaultGraph.Builder().apply {
                for (i in owners.indices) addNode(node(i))
            }
            GraphStore.save(nodes.build(), dir)
            // Historical alias layouts have no producer seal; their occurrence semantics are tested below.
            unsealGraph(dir)
            val starts = mutableListOf<Long>()
            RandomAccessFile(dir.graphFile(NODE_INDEX_FILE).toFile(), "rw").use { index ->
                index.seek(Int.SIZE_BYTES.toLong())
                assertEquals(owners.size, index.readInt())
                for (owner in owners) {
                    index.writeInt(owner)
                    assertEquals(tag, index.readUnsignedByte())
                    starts.add(index.readLong())
                }
            }
            RandomAccessFile(dir.graphFile(NODE_OFFSETS_FILE).toFile(), "rw").use { offsets ->
                offsets.seek(Int.SIZE_BYTES.toLong())
                val slots = targets.keys.max() + 1
                offsets.writeInt(slots)
                repeat(slots) { id -> offsets.writeLong(targets[id]?.let { starts[it] + 1 } ?: 0L) }
                offsets.setLength(offsets.filePointer)
            }
            RandomAccessFile(dir.graphFile(TYPE_INDEX_FILE).toFile(), "rw").use { index ->
                index.seek(Int.SIZE_BYTES.toLong())
                repeat(index.readInt()) {
                    val entryTag = index.readUnsignedByte()
                    val count = index.readInt()
                    val start = index.readLong()
                    if (entryTag == tag) {
                        val next = index.filePointer
                        assertEquals(postings.size, count)
                        index.seek(start)
                        postings.forEach(index::writeInt)
                        index.seek(next)
                    }
                }
            }
            (GraphStore.loadMapped(dir) as MappedWebGraphBackedGraph).use(verify)
        } finally {
            dir.toFile().deleteRecursively()
        }
    }

    @Test
    fun `direct reservations can move to their lookup target in either posting order`() {
        for (postings in listOf(listOf(3, 1), listOf(1, 3))) {
            val targets = mapOf(3 to 0, 1 to 1)
            aliases(listOf(1, 2), targets, postings) { graph ->
                graph.validateNodeRecords(setOf(IntConstant::class.java)) {}
                assertEquals(2L, graph.checkedNodeCount(IntConstant::class.java) {})
                val actual = graph.checkedNodes(IntConstant::class.java) {}.map { (it as IntConstant).value }.toList()
                assertEquals(postings.map(targets::getValue), actual)
            }
        }
    }

    @Test
    fun `duplicate occurrences are reassigned once and an unsatisfied alias cycle is rejected`() {
        aliases(listOf(1, 1, 2, 2), mapOf(3 to 1, 1 to 3), listOf(3, 1, 3, 1)) { graph ->
            assertEquals(4L, graph.checkedNodeCount(IntConstant::class.java) {})
        }
        aliases(listOf(1, 2, 4), mapOf(3 to 0, 1 to 1, 2 to 0, 4 to 2), listOf(1, 2, 3)) { graph ->
            assertFailsWith<GraphIntegrityException> { graph.validateNodeMembers(IntConstant::class.java) {} }
        }
    }
    @Test
    fun `raw and built string indexes preserve the same historical alias occurrences`() {
        val targets = mapOf(3 to 0, 1 to 1)
        aliases(listOf(1, 2), targets, listOf(1, 3), LegacyNodeTags.TAG_STRING_CONSTANT, { StringConstant(NodeId(it), "v$it") }) { graph ->
            val predicate = StringPropertyPredicate("value", null, StringMatchMode.STARTS_WITH, "v")
            fun values(limit: Int) = graph.checkedStringNodes(StringConstant::class.java, predicate, limit, null) {}
                ?.map { it.value }?.sorted()?.toList()
            assertEquals(listOf("v0", "v1"), values(2))
            assertNull(values(Int.MAX_VALUE))
            assertEquals(listOf("v0", "v1"), values(Int.MAX_VALUE))
        }
    }

    @Test
    fun `checked split workers deliver a prefix before a later range error`() {
        val count = MIN_PARALLEL_CALL_SITE_SCAN_NODES.toInt()
        val dir = Files.createTempDirectory("checked-node-workers")
        try {
            val method = MethodDescriptor(TypeDescriptor("sample.Caller"), "call", emptyList(), TypeDescriptor("void"))
            val nodes = DefaultGraph.Builder().apply {
                repeat(count) { id -> addNode(CallSiteNode(NodeId(id), method, method, id, null, emptyList())) }
            }.build()
            val ordered = object : Graph by nodes {
                override fun <T : Node> nodes(type: Class<T>): Sequence<T> = nodes.nodes(type).sortedBy { it.id.value }
            }
            GraphStore.save(ordered, dir)
            // The second half starts with an absent current lookup but retains all its historical postings.
            RandomAccessFile(dir.graphFile(NODE_OFFSETS_FILE).toFile(), "rw").use { offsets ->
                offsets.seek(NODE_OFFSET_DATA_START + count.toLong() / 2 * Long.SIZE_BYTES)
                offsets.writeLong(0)
            }
            (GraphStore.loadMapped(dir) as MappedWebGraphBackedGraph).use { graph ->
                val work = object : SplitGraphWorkBatchConsumer {
                    override val segmentWorkerCount = 1
                    override fun consume(workUnits: Long) = Unit
                }
                val predicate = StringPropertyPredicate(CALLER_NAME_PROPERTY, null, StringMatchMode.EQUALS, "call")
                val executor = CrossGraphCypherExecutor(List(40) { CypherGraph("graph-$it", graph) })
                val query = "MATCH (n:CallSiteNode) WHERE n.caller_name CONTAINS 'cal' RETURN n.caller_name AS caller LIMIT 1"
                assertEquals(0, graph.rawProjectionMatchCount())
                repeat(2) {
                    val row = executor.execute(query).rows.single()
                    assertEquals("call", row["caller"])
                    assertEquals(listOf("graph-0"), (row[RESULT_METADATA_KEY] as Map<*, *>)[RESULT_GRAPH_IDS_KEY])
                    assertEquals(1, graph.rawProjectionMatchCount())
                }
                val select = { limit: Int ->
                    checkNotNull(graph.checkedStringNodes(CallSiteNode::class.java, listOf(predicate), limit, work) {}).toList()
                }
                val before = graph.context.callSiteParallelScanCount.get()
                assertEquals(listOf(0), select(1).map { it.id.value })
                assertFailsWith<GraphIntegrityException> { select(count / 2 + 1) }
                assertEquals(before + 2, graph.context.callSiteParallelScanCount.get())
            }
        } finally {
            dir.toFile().deleteRecursively()
        }
    }

    @Test
    fun `short current integer preserves old call posting and declines call column reads`() {
        val dir = Files.createTempDirectory("short-replacement")
        try {
            val method = MethodDescriptor(TypeDescriptor("sample.Caller"), "call", emptyList(), TypeDescriptor("void"))
            val graph = DefaultGraph.Builder().apply {
                addNode(CallSiteNode(NodeId(0), method, method, 0, null, emptyList()))
                addNode(IntConstant(NodeId(1), 42))
            }.build()
            val ordered = object : Graph by graph {
                override fun <T : Node> nodes(type: Class<T>): Sequence<T> = graph.nodes(type).sortedBy { it.id.value }
            }
            GraphStore.save(ordered, dir)
            RandomAccessFile(dir.graphFile(NODE_INDEX_FILE).toFile(), "rw").use { index ->
                index.seek(NODE_OFFSET_DATA_START.toLong() + Int.SIZE_BYTES + 1 + Long.SIZE_BYTES)
                assertEquals(1, index.readInt())
                assertEquals(LegacyNodeTags.TAG_INT_CONSTANT, index.readUnsignedByte())
                index.seek(index.filePointer - Int.SIZE_BYTES - 1)
                index.writeInt(0)
            }
            RandomAccessFile(dir.graphFile(NODE_OFFSETS_FILE).toFile(), "rw").use { offsets ->
                offsets.seek(NODE_OFFSET_DATA_START.toLong() + Long.SIZE_BYTES)
                val current = offsets.readLong()
                offsets.seek(NODE_OFFSET_DATA_START.toLong())
                offsets.writeLong(current)
                offsets.writeLong(0)
            }
            RandomAccessFile(dir.graphFile(TYPE_INDEX_FILE).toFile(), "rw").use { index ->
                index.seek(Int.SIZE_BYTES.toLong())
                repeat(index.readInt()) {
                    val tag = index.readUnsignedByte()
                    val count = index.readInt()
                    val start = index.readLong()
                    if (tag == LegacyNodeTags.TAG_INT_CONSTANT) {
                        val next = index.filePointer
                        assertEquals(1, count)
                        index.seek(start)
                        index.writeInt(0)
                        index.seek(next)
                    }
                }
            }
            (GraphStore.loadMapped(dir) as MappedWebGraphBackedGraph).use { reader ->
                val type = CallSiteNode::class.java
                val predicate = StringPropertyPredicate(CALLER_NAME_PROPERTY, null, StringMatchMode.EQUALS, "call")
                val cypher = CypherExecutor(reader)
                assertEquals(42, cypher.execute("MATCH (n:CallSiteNode) RETURN n.value AS v").rows.single()["v"])
                assertEquals(emptyList(), cypher.execute(
                    "MATCH (n:CallSiteNode) WHERE n.caller_name STARTS WITH 'call' RETURN n.caller_name AS caller LIMIT 1").rows)
                assertEquals(IntConstant(NodeId(1), 42), reader.checkedNodes(type) {}.single())
                assertEquals(false, reader.checkedColumnLayout(type) {})
                assertNull(reader.checkedStringNodes(type, predicate, 1, null) {})
                assertNull(reader.checkedStringNodes(type, listOf(predicate), 1, null) {})
                assertNull(reader.checkedStringRows(type, listOf(predicate), listOf(CALLER_NAME_PROPERTY), 1, null) {})
            }
        } finally {
            dir.toFile().deleteRecursively()
        }
    }
}
