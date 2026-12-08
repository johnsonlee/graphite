package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.cypher.CypherBudgetExceededException
import io.johnsonlee.graphite.cypher.CypherExecutionBudget
import io.johnsonlee.graphite.cypher.CypherExecutor
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.graph.FactInventorySource
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.graph.MmapGraphBuilder
import io.johnsonlee.graphite.ir.CheckedFactInventorySource
import io.johnsonlee.graphite.ir.FACT_CONTRACT_VERSION
import io.johnsonlee.graphite.ir.FactInventories
import io.johnsonlee.graphite.ir.FactInventoryException
import io.johnsonlee.graphite.ir.v1.FactFamily
import io.johnsonlee.graphite.ir.v1.FactField
import io.johnsonlee.graphite.ir.v1.FactIdentity
import io.johnsonlee.graphite.ir.v1.FactInventory
import io.johnsonlee.graphite.ir.v1.FactRecord
import io.johnsonlee.graphite.ir.v1.FactRole
import io.johnsonlee.graphite.ir.v1.FactType
import io.johnsonlee.graphite.ir.v1.FactValue
import java.io.ByteArrayOutputStream
import java.io.DataOutputStream
import java.io.RandomAccessFile
import java.nio.file.Files
import java.nio.file.Path
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue

/**
 * A graph's fact inventory through save and load: a `graph.metadata` of format 4 holds it, checked before anything is
 * written and read back as it was written by every load mode and every resave; a graph without one is format 3 as before; and
 * a format-4 file whose inventory is missing, empty or cut short is an integrity failure, never a graph without facts.
 */
class FactInventoryPersistenceTest {
    /** One family of a definition nothing here knows, whose one record refers to node [node]. */
    private fun inventory(node: Int): ByteArray =
        FactInventory.newBuilder()
            .setContractVersion(FACT_CONTRACT_VERSION)
            .addFamilies(
                FactFamily.newBuilder()
                    .setIdentity(FactIdentity.newBuilder().setNamespace("acme.http").setName("request").setVersion(1))
                    .addRoles(FactRole.newBuilder().setName("site").setType(FactType.FACT_TYPE_NODE).setIsRequired(true))
                    .addRecords(
                        FactRecord.newBuilder()
                            .addFields(FactField.newBuilder().setRole(0).setValue(FactValue.newBuilder().setNodeValue(node)))))
            .build()
            .toByteArray()

    private fun graph(inventory: ByteArray?, mapped: Boolean = false, dir: Path? = null): Graph {
        val builder = if (mapped) MmapGraphBuilder(dir!!.also(Files::createDirectories)) else DefaultGraph.Builder()
        builder.addNode(IntConstant(NodeId(1), 7))
        if (inventory != null) (builder as io.johnsonlee.graphite.graph.FactInventorySink).setFactInventory(inventory)
        return builder.build()
    }

    private fun inDirectory(block: (Path) -> Unit) {
        val dir = Files.createTempDirectory("webgraph-fact-inventory")
        try {
            block(dir)
        } finally {
            dir.toFile().deleteRecursively()
        }
    }

    private fun metadataVersion(dir: Path): Int = Files.readAllBytes(dir.resolve(GraphStore.METADATA_FILE))[3].toInt()

    private fun stored(graph: Graph): ByteArray? = (graph as FactInventorySource).factInventory()

    /** Where [needle] starts in [bytes]. */
    private fun indexOf(bytes: ByteArray, needle: ByteArray): Int =
        (0..bytes.size - needle.size).first { at -> needle.indices.all { bytes[at + it] == needle[it] } }

    @Test
    fun `an inventory is saved in a format-4 metadata and read back by every load mode and every resave`() = inDirectory { root ->
        val inventory = inventory(1)
        for (mapped in listOf(false, true)) {
            val saved = root.resolve("saved-$mapped")
            GraphStore.save(graph(inventory, mapped, root.resolve("build-$mapped")), saved)
            assertEquals(4, metadataVersion(saved))
            assertEquals(emptyList(), GraphStore.verify(saved))
            for (mode in listOf(GraphStore.LoadMode.EAGER, GraphStore.LoadMode.MAPPED)) {
                val loaded = GraphStore.load(saved, mode)
                try {
                    assertContentEquals(inventory, stored(loaded), "$mapped $mode")
                    // The loaded graph's bytes cannot be changed through what it hands out.
                    stored(loaded)!!.fill(0)
                    assertContentEquals(inventory, stored(loaded))
                    // The definitions the metadata provides, then the stored one.
                    assertEquals("acme.http", FactInventories.families(loaded).last().identity.namespace)
                    assertEquals(1, FactInventories.storedFamilies(loaded).size)
                    // The families are the ones the load checked: asking twice hands out the same parsed inventory.
                    val checked = (loaded as CheckedFactInventorySource).checkedFactInventory()!!
                    assertTrue(checked === loaded.checkedFactInventory())
                    assertTrue(FactInventories.storedFamilies(loaded).single() === checked.getFamilies(0))
                    val resaved = root.resolve("resaved-$mapped-$mode")
                    GraphStore.save(loaded, resaved)
                    assertContentEquals(
                        Files.readAllBytes(saved.resolve(GraphStore.METADATA_FILE)),
                        Files.readAllBytes(resaved.resolve(GraphStore.METADATA_FILE)),
                        "$mapped $mode")
                } finally {
                    (loaded as? AutoCloseable)?.close()
                }
            }
        }
    }

    @Test
    fun `a graph without an inventory is saved as format 3 and holds none`() = inDirectory { root ->
        val saved = root.resolve("saved")
        GraphStore.save(graph(null), saved)
        assertEquals(3, metadataVersion(saved))
        for (mode in listOf(GraphStore.LoadMode.EAGER, GraphStore.LoadMode.MAPPED)) {
            val loaded = GraphStore.load(saved, mode)
            try {
                // Opening a graph without an inventory reads no metadata on its account: a mapped load leaves it unread.
                if (loaded is MappedWebGraphBackedGraph) assertFalse(loaded.context.metadata.isInitialized())
                assertNull((loaded as CheckedFactInventorySource).checkedFactInventory(), "$mode")
                assertNull(stored(loaded), "$mode")
                assertEquals(emptyList(), FactInventories.storedFamilies(loaded), "$mode")
                assertEquals(FactInventories.ENUM_DECLARATION, FactInventories.families(loaded).first().identity)
            } finally {
                (loaded as? AutoCloseable)?.close()
            }
        }
    }

    @Test
    fun `an inventory is checked before anything is written, and the builder keeps its own copy of the bytes`() = inDirectory { root ->
        // A node the graph does not hold, and bytes that are no inventory: nothing is published.
        for (invalid in listOf(inventory(2), byteArrayOf(1, 2, 3))) {
            val target = root.resolve("refused")
            assertFailsWith<FactInventoryException> { GraphStore.save(graph(invalid), target) }
            assertFalse(Files.exists(target))
        }
        val given = inventory(1)
        val built = graph(given)
        given.fill(0)
        assertContentEquals(inventory(1), stored(built))
        // The writer holds the block to the same rule the reader does: a metadata of format 4 has an inventory.
        val metadata = GraphStore.collectMetadata(built).also { it.factInventory = ByteArray(0) }
        val strings = StringTable.build(listOf("x"), root.resolve("strings").also(Files::createDirectories))
        assertFailsWith<IllegalArgumentException> { writeGraphMetadata(metadata, DataOutputStream(ByteArrayOutputStream()), strings) }
    }

    @Test
    fun `mapped facts read the pinned metadata after the graph directory is replaced`() = inDirectory { root ->
        val saved = root.resolve("saved")
        val old = inventory(1)
        GraphStore.save(graph(old), saved)
        val mapped = GraphStore.loadMapped(saved)
        try {
            GraphStore.save(graph(null), saved)
            assertContentEquals(old, stored(mapped))
            val replacement = GraphStore.load(saved, GraphStore.LoadMode.EAGER)
            assertNull(stored(replacement))
        } finally {
            (mapped as java.io.Closeable).close()
        }
    }

    @Test
    fun `a mapped legacy graph never reads facts from its replacement`() = inDirectory { root ->
        val saved = root.resolve("saved")
        GraphStore.save(graph(null), saved)
        loadMappedGraph(saved, prepareCallSiteStringIndex = false, persistentCallSiteStringIndex = false).let { loaded ->
            val mapped = loaded as MappedWebGraphBackedGraph
            mapped.use {
                assertFalse(mapped.context.metadata.isInitialized())
                val replacementInventory = inventory(1)
                GraphStore.save(graph(replacementInventory), saved)

                assertNull(stored(mapped))
                assertNull(mapped.checkedFactInventory())
                val resaved = root.resolve("resaved")
                GraphStore.save(mapped, resaved)
                assertEquals(3, metadataVersion(resaved))
                assertContentEquals(replacementInventory, stored(GraphStore.load(saved, GraphStore.LoadMode.EAGER)))
            }
        }
    }

    @Test
    fun `the public work budget stops a cold lookup before caching an inventory`() = inDirectory { root ->
        val saved = root.resolve("saved")
        GraphStore.save(graph(inventory(1)), saved)
        val query = "RETURN facts('acme.http', 'unknown', 1) AS held"
        for (mode in listOf(GraphStore.LoadMode.EAGER, GraphStore.LoadMode.MAPPED)) {
            val loaded = GraphStore.load(saved, mode)
            try {
                val limited = CypherExecutor(loaded, CypherExecutionBudget(1))
                // The graph visit fits. A cold lookup cannot decode an inventory with no remaining work.
                repeat(2) { assertFailsWith<CypherBudgetExceededException> { limited.execute(query) } }
                val funded = CypherExecutor(loaded, CypherExecutionBudget(100)).execute(query)
                assertEquals(funded.rows, limited.execute(query).rows)
            } finally {
                (loaded as? java.io.Closeable)?.close()
            }
        }
    }

    @Test
    fun `a format-4 metadata with a malformed inventory refuses metadata access`() = inDirectory { root ->
        val inventory = inventory(1)
        val saved = root.resolve("saved")
        GraphStore.save(graph(inventory), saved)
        // Reach the metadata reader's own checks: the manifest would refuse a changed file by its size first.
        unsealGraph(saved)
        val file = saved.resolve(GraphStore.METADATA_FILE)
        val original = Files.readAllBytes(file)
        val lengthAt = indexOf(original, inventory) - Int.SIZE_BYTES
        fun withLength(length: Int): ByteArray =
            original.copyOf().also { java.nio.ByteBuffer.wrap(it).putInt(lengthAt, length) }
        val broken =
            mapOf(
                "an empty inventory" to withLength(0),
                "a negative length" to withLength(-1),
                "a length the file does not hold" to withLength(original.size),
                "a file that ends at the length" to original.copyOf(lengthAt),
                "a file that ends inside the length" to original.copyOf(lengthAt + 2))
        for ((what, bytes) in broken) {
            Files.write(file, bytes)
            assertFailsWith<GraphIntegrityException>("$what EAGER") { GraphStore.load(saved, GraphStore.LoadMode.EAGER) }
            val mapped = GraphStore.loadMapped(saved)
            try {
                assertTrue(mapped.node(NodeId(1)) != null)
                repeat(2) { assertFailsWith<GraphIntegrityException>("$what MAPPED") { stored(mapped) } }
            } finally {
                (mapped as java.io.Closeable).close()
            }
        }
        // Valid framing lets ordinary graph reads proceed. Selecting an unsupported contract still fails explicitly.
        // 3: this build reads contract versions 1 and 2, so 3 is the first it does not know.
        val refusedContract = original.copyOf().also { it[lengthAt + Int.SIZE_BYTES + 1] = 3 }
        Files.write(file, refusedContract)
        for (mode in listOf(GraphStore.LoadMode.EAGER, GraphStore.LoadMode.MAPPED)) {
            val loaded = GraphStore.load(saved, mode)
            try {
                assertTrue(loaded.node(NodeId(1)) != null, "$mode")
                val error = assertFailsWith<FactInventoryException>("$mode") {
                    (loaded as CheckedFactInventorySource).checkedFactInventory()
                }
                assertTrue("Fact contract version 3" in error.message!!, error.message)
            } finally {
                (loaded as? java.io.Closeable)?.close()
            }
        }
        // The inventory is read from a stream whose extent is known; another input is refused, not trusted with a length.
        Files.write(file, original)
        val strings = StringTable.load(saved)
        val refused =
            RandomAccessFile(file.toFile(), "r").use { input ->
                assertFailsWith<GraphIntegrityException> { NodeSerializer.loadMetadata(input, strings) }
            }
        assertTrue("known extent" in refused.message!!)
    }
}
