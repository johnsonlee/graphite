package io.johnsonlee.graphite.ir

import io.johnsonlee.graphite.core.TypeDescriptor
import io.johnsonlee.graphite.core.TypeRelation
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.graph.TypeHierarchyEntrySource
import io.johnsonlee.graphite.graph.recordedSubtypes
import io.johnsonlee.graphite.graph.recordedSupertypes
import io.johnsonlee.graphite.ir.v1.FactCoverage
import io.johnsonlee.graphite.ir.v1.FactIdentity
import kotlin.test.Test
import kotlin.test.assertEquals

/**
 * `graphite:type-supertypes@1` and `graphite:type-subtypes@1`: each hierarchy table as the graph records it. A declared
 * relation is a record in each table it is recorded in; an entry that lists nothing is a record with an empty list; a
 * type without an entry has none. The two tables are read apart, and the coverage of both stays unknown.
 */
class TypeRelationFamiliesTest {
    private val built: Graph =
        DefaultGraph.Builder()
            .apply {
                addTypeRelation(TypeDescriptor("app.Child"), TypeDescriptor("app.Named"), TypeRelation.IMPLEMENTS)
                addTypeRelation(TypeDescriptor("app.Child"), TypeDescriptor("app.Base"), TypeRelation.EXTENDS)
            }
            .build()

    /** A table as (type, the types its record lists), in record order. */
    private fun table(graph: Graph, identity: FactIdentity): List<Pair<String, List<String>>> {
        val family = FactInventories.derivedFamily(graph, identity)!!
        assertEquals(FactCoverage.FACT_COVERAGE_UNKNOWN, family.coverage)
        return family.recordsList.map { record ->
            record.getFields(0).value.stringValue to record.getFields(1).value.listValue.valuesList.map { it.stringValue }
        }
    }

    @Test
    fun `a declared relation is a record of each table that records it, with its types in name order`() {
        assertEquals(listOf("app.Child" to listOf("app.Base", "app.Named")), table(built, TYPE_SUPERTYPES_IDENTITY))
        assertEquals(
            listOf("app.Base" to listOf("app.Child"), "app.Named" to listOf("app.Child")),
            table(built, TYPE_SUBTYPES_IDENTITY))
        // The count given before building is an upper bound read off the type list: the three types either table names.
        assertEquals(3, FactInventories.derivedRecordCount(built, TYPE_SUPERTYPES_IDENTITY))
        assertEquals(3, FactInventories.derivedRecordCount(built, TYPE_SUBTYPES_IDENTITY))
    }

    @Test
    fun `an entry that lists nothing is a record with an empty list, and is not made up for the other table`() {
        val graph =
            object : Graph by built, TypeHierarchyEntrySource {
                override fun typeHierarchyTypes(): Set<String> = built.typeHierarchyTypes() + "app.Alone"

                override fun supertypeEntry(typeName: String) =
                    if (typeName == "app.Alone") emptySet() else built.recordedSupertypes(typeName)

                override fun subtypeEntry(typeName: String) = built.recordedSubtypes(typeName)
            }
        assertEquals(
            listOf("app.Alone" to emptyList(), "app.Child" to listOf("app.Base", "app.Named")),
            table(graph, TYPE_SUPERTYPES_IDENTITY))
        // The subtype table has no entry for the type, and none is derived from the empty supertype entry.
        assertEquals(
            listOf("app.Base" to listOf("app.Child"), "app.Named" to listOf("app.Child")),
            table(graph, TYPE_SUBTYPES_IDENTITY))
        assertEquals(4, FactInventories.derivedRecordCount(graph, TYPE_SUPERTYPES_IDENTITY))
    }

    @Test
    fun `the one pass polls the caller for every type and every type an entry lists, and stops when the caller does`() {
        var polls = 0
        FactInventories.derivedFamily(built, TYPE_SUPERTYPES_IDENTITY) { polls++ }
        // Three types named by either table, and the two supertypes the one entry lists.
        assertEquals(3 + 2, polls)
        val wrapper = object : Graph by built {}
        polls = 0
        FactInventories.derivedFamily(wrapper, TYPE_SUBTYPES_IDENTITY) { polls++ }
        // Read through Graph alone: three types, and the one subtype each of the two entries lists.
        assertEquals(3 + 2, polls)
        val stopped =
            runCatching { FactInventories.derivedFamily(built, TYPE_SUPERTYPES_IDENTITY) { throw IllegalStateException("cancelled") } }
        assertEquals("cancelled", stopped.exceptionOrNull()?.message)
    }

    @Test
    fun `a graph without the capability lists what Graph answers and no empty entry, and a graph without a hierarchy none`() {
        val wrapper = object : Graph by built {}
        assertEquals(table(built, TYPE_SUPERTYPES_IDENTITY), table(wrapper, TYPE_SUPERTYPES_IDENTITY))
        assertEquals(table(built, TYPE_SUBTYPES_IDENTITY), table(wrapper, TYPE_SUBTYPES_IDENTITY))
        val bare = DefaultGraph.Builder().build()
        assertEquals(emptyList(), table(bare, TYPE_SUPERTYPES_IDENTITY))
        assertEquals(0, FactInventories.derivedRecordCount(bare, TYPE_SUBTYPES_IDENTITY))
    }
}
