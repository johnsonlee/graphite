package io.johnsonlee.graphite.core

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class LegacyEdgeVocabularyTest {
    @Test
    fun `public relationship labels and aliases preserve family and resource distinctions`() {
        val from = NodeId(1)
        val to = NodeId(2)
        val examples = listOf(
            Triple(DataFlowEdge(from, to, DataFlowKind.ASSIGN), "DATAFLOW", listOf("DATAFLOW", "DATA_FLOW")),
            Triple(CallEdge(from, to, false), "CALL", listOf("CALL")),
            Triple(TypeEdge(from, to, TypeRelation.EXTENDS), "TYPE", listOf("TYPE")),
            Triple(ControlFlowEdge(from, to, ControlFlowKind.BRANCH_TRUE), "CONTROL_FLOW", listOf("CONTROL_FLOW", "CONTROLFLOW")),
            Triple(ResourceEdge(from, to, ResourceRelation.OPENS), "RESOURCE_OPEN", listOf("RESOURCE", "RESOURCE_OPEN")),
            Triple(ResourceEdge(from, to, ResourceRelation.LOADS), "RESOURCE_LOAD", listOf("RESOURCE", "RESOURCE_LOAD")),
            Triple(ResourceEdge(from, to, ResourceRelation.BUNDLE_CANDIDATE), "RESOURCE_BUNDLE_CANDIDATE",
                listOf("RESOURCE", "RESOURCE_BUNDLE_CANDIDATE")),
            Triple(ResourceEdge(from, to, ResourceRelation.LOOKUP), "RESOURCE_LOOKUP", listOf("RESOURCE", "RESOURCE_LOOKUP")),
            Triple(ResourceEdge(from, to, ResourceRelation.ENUMERATES), "RESOURCE_KEYS", listOf("RESOURCE", "RESOURCE_KEYS")))
        val labels = examples.flatMap { it.third }.toSet()
        for ((edge, canonical, aliases) in examples) {
            assertEquals(canonical, LegacyEdgeVocabulary.relationshipType(edge))
            for (alias in aliases) {
                assertTrue(LegacyEdgeVocabulary.matches(edge, alias.lowercase()), "$canonical accepts $alias")
                assertEquals(edge.javaClass, LegacyEdgeVocabulary.resolve(alias.lowercase()))
            }
            for (other in labels - aliases.toSet()) {
                assertFalse(LegacyEdgeVocabulary.matches(edge, other), "$canonical must not match $other")
            }
            assertFalse(LegacyEdgeVocabulary.matches(edge, "unknown"))
        }
        assertEquals(null, LegacyEdgeVocabulary.resolve("unknown"))
    }
}
