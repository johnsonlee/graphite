package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.core.TypeDescriptor
import io.johnsonlee.graphite.core.TypeRelation
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.graph.TypeHierarchyEntrySource
import io.johnsonlee.graphite.graph.recordedSubtypes
import io.johnsonlee.graphite.graph.recordedSupertypes
import java.io.Closeable
import java.nio.file.Files
import java.nio.file.Path
import kotlin.test.AfterTest
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue

/**
 * The two hierarchy tables through a save, a load in each mode and a second save: a declared relation stays the entry it
 * was, an entry that lists nothing stays an entry, and a type without an entry gets none. Nothing is normalized between
 * them, and the graph a build produces, which holds no empty entry, is written byte for byte as it was before the
 * tables were read entry by entry.
 */
class TypeHierarchyEntryPersistenceTest {
    private val directories = mutableListOf<Path>()

    private fun directory(): Path = Files.createTempDirectory("hierarchy-entries").also(directories::add)

    @AfterTest
    fun cleanUp() = directories.forEach { it.toFile().deleteRecursively() }

    private val child = TypeDescriptor("app.Child")
    private val base = TypeDescriptor("app.Base")
    private val built: Graph = DefaultGraph.Builder().apply { addTypeRelation(child, base, TypeRelation.EXTENDS) }.build()

    /** The built graph with one more supertype entry, for `app.Alone`, that lists nothing: what an import can hold. */
    private val withEmptyEntry: Graph =
        object : Graph by built, TypeHierarchyEntrySource {
            override fun typeHierarchyTypes(): Set<String> = built.typeHierarchyTypes() + "app.Alone"

            override fun supertypeEntry(typeName: String) = if (typeName == "app.Alone") emptySet() else built.recordedSupertypes(typeName)

            override fun subtypeEntry(typeName: String) = built.recordedSubtypes(typeName)
        }

    private fun <T> loaded(dir: Path, read: (Graph) -> T): List<T> =
        listOf(GraphStore.load(dir, GraphStore.LoadMode.EAGER), GraphStore.loadMapped(dir)).map { graph ->
            try {
                read(graph)
            } finally {
                (graph as? Closeable)?.close()
            }
        }

    @Test
    fun `a declared relation and an entry that lists nothing both survive a save, a load and a second save`() {
        val first = directory().also { GraphStore.save(withEmptyEntry, it) }
        val second = directory()
        GraphStore.load(first, GraphStore.LoadMode.EAGER).let { graph ->
            try {
                GraphStore.save(graph, second)
            } finally {
                (graph as? Closeable)?.close()
            }
        }
        for (dir in listOf(first, second)) {
            loaded(dir) { graph ->
                assertTrue(graph is TypeHierarchyEntrySource)
                // The plain declaration, as recorded in each direction.
                assertEquals(setOf(base), graph.recordedSupertypes("app.Child"))
                assertEquals(setOf(child), graph.recordedSubtypes("app.Base"))
                // The entry that lists nothing is still an entry, in the table that held it and in no other.
                assertEquals(emptySet(), graph.recordedSupertypes("app.Alone"))
                assertNull(graph.recordedSubtypes("app.Alone"))
                // A type nobody named has no entry in either table.
                assertNull(graph.recordedSupertypes("app.Unnamed"))
                assertNull(graph.recordedSubtypes("app.Unnamed"))
                // The lookups and the type list every caller already has answer as they did.
                assertEquals(emptyList(), graph.supertypes(TypeDescriptor("app.Alone")).toList())
                assertEquals(setOf("app.Child", "app.Base", "app.Alone"), graph.typeHierarchyTypes())
            }
        }
    }

    @Test
    fun `a graph without a hierarchy index receives the original type descriptor on save`() {
        val parameterized = TypeDescriptor("app.Generic", listOf(TypeDescriptor("app.Argument")))
        val concrete = TypeDescriptor("app.Concrete")
        val method = MethodDescriptor(child, "get", emptyList(), parameterized)
        val delegates = DefaultGraph.Builder().apply { addMethod(method) }.build()
        val graph = object : Graph by delegates {
            override fun supertypes(type: TypeDescriptor) = if (type == parameterized) sequenceOf(base) else emptySequence()

            override fun subtypes(type: TypeDescriptor) = if (type == parameterized) sequenceOf(concrete) else emptySequence()
        }

        assertTrue(graph.typeHierarchyTypes().isEmpty())
        val dir = directory().also { GraphStore.save(graph, it) }
        loaded(dir) { reopened ->
            assertEquals(setOf(base), reopened.recordedSupertypes(parameterized.className))
            assertEquals(setOf(concrete), reopened.recordedSubtypes(parameterized.className))
        }
    }

    @Test
    fun `a built graph holds no empty entry and its metadata is the bytes a plain delegate of it writes`() {
        // The delegate has no capability, so it is written through `Graph.supertypes` and `Graph.subtypes`, as every
        // graph was before the tables were read entry by entry.
        val direct = directory().also { GraphStore.save(built, it) }
        val throughGraphAlone = directory().also { GraphStore.save(object : Graph by built {}, it) }
        assertContentEquals(
            Files.readAllBytes(throughGraphAlone.resolve("graph.metadata")),
            Files.readAllBytes(direct.resolve("graph.metadata")))
        loaded(direct) { graph ->
            assertNull(graph.recordedSubtypes("app.Child"))
            assertNull(graph.recordedSupertypes("app.Base"))
        }
    }
}
