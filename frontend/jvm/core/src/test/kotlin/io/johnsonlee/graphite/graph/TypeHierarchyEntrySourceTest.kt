package io.johnsonlee.graphite.graph

import io.johnsonlee.graphite.core.TypeDescriptor
import io.johnsonlee.graphite.core.TypeRelation
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue

/**
 * What a graph records for a type in each hierarchy table, read through the capability where a graph has it and through
 * [Graph] alone where it does not: an implementation compiled before the capability existed, and a wrapper that
 * delegates [Graph] only, are never asked for a method they do not have.
 */
class TypeHierarchyEntrySourceTest {
    private val child = TypeDescriptor("app.Child")
    private val base = TypeDescriptor("app.Base")
    private val graph: Graph = DefaultGraph.Builder().apply { addTypeRelation(child, base, TypeRelation.EXTENDS) }.build()

    @Test
    fun `a built graph answers each table for itself, and no entry where it recorded none`() {
        assertTrue(graph is TypeHierarchyEntrySource)
        assertEquals(setOf(base), graph.recordedSupertypes("app.Child"))
        assertEquals(setOf(child), graph.recordedSubtypes("app.Base"))
        // The declaration is one relation: the child has no entry in the subtype table, the base none in the other.
        assertNull(graph.recordedSubtypes("app.Child"))
        assertNull(graph.recordedSupertypes("app.Base"))
        assertNull(graph.recordedSupertypes("app.Unnamed"))
    }

    @Test
    fun `a wrapper that delegates Graph alone is read through Graph and claims no empty entry`() {
        val wrapper = object : Graph by graph {}
        assertTrue(wrapper !is TypeHierarchyEntrySource)
        assertEquals(setOf(base), wrapper.recordedSupertypes("app.Child"))
        assertEquals(setOf(child), wrapper.recordedSubtypes("app.Base"))
        // It lists nothing for these, which is all it can say: an entry that lists nothing is not claimed for it.
        assertNull(wrapper.recordedSubtypes("app.Child"))
        assertNull(wrapper.recordedSupertypes("app.Unnamed"))
    }

    @Test
    fun `a graph with the capability can hold an entry that lists nothing, apart from no entry`() {
        val explicit =
            object : Graph by graph, TypeHierarchyEntrySource {
                override fun supertypeEntry(typeName: String) =
                    if (typeName == "app.Alone") emptySet() else graph.recordedSupertypes(typeName)

                override fun subtypeEntry(typeName: String) = graph.recordedSubtypes(typeName)
            }
        assertEquals(emptySet(), explicit.recordedSupertypes("app.Alone"))
        assertNull(explicit.recordedSubtypes("app.Alone"))
        // The lookup every caller already has answers both with nothing, as it did.
        assertEquals(emptyList(), explicit.supertypes(TypeDescriptor("app.Alone")).toList())
        assertEquals(emptyList(), explicit.supertypes(TypeDescriptor("app.Unnamed")).toList())
    }
}
