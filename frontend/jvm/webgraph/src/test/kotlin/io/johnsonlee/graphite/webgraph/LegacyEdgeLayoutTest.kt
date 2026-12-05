package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.CallEdge
import io.johnsonlee.graphite.core.ControlFlowEdge
import io.johnsonlee.graphite.core.DataFlowEdge
import io.johnsonlee.graphite.core.Edge
import io.johnsonlee.graphite.core.LegacyEdgeVocabulary
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.ResourceEdge
import io.johnsonlee.graphite.core.TypeEdge
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class LegacyEdgeLayoutTest {
    @Test
    fun `all historical relationship labels preserve their meaning and public spellings`() {
        val rows = requireNotNull(javaClass.getResource("/legacy-edge-labels.txt")).readText()
        for (line in rows.lineSequence().filter { it.isNotBlank() && !it.startsWith("#") }) {
            val cells = line.split(" ")
            val (current, old, family) = cells
            val relationship = cells[3]
            val kind = cells[4]
            val edge = decode(current, 3)
            assertEquals(current.toInt(16), NodeSerializer.encodeEdge(edge))
            assertEquals(family + "Edge", edge.javaClass.simpleName)
            assertEquals(kind, semanticKind(edge))
            assertEquals(relationship, LegacyEdgeVocabulary.relationshipType(edge))
            assertTrue(LegacyEdgeVocabulary.matches(edge, relationship.lowercase()))
            assertEquals(edge.javaClass, LegacyEdgeVocabulary.resolve(relationship.lowercase()))
            if (old != "-") {
                assertEquals(edge, decode(old, 2))
                assertEquals(edge, decode(old, 1))
            }
        }
        assertTrue(LegacyEdgeVocabulary.matches(decode("00", 3), "data_flow"))
        assertTrue(LegacyEdgeVocabulary.matches(decode("03", 3), "controlflow"))
        assertTrue(LegacyEdgeVocabulary.matches(decode("04", 3), "RESOURCE"))
        assertFalse(LegacyEdgeVocabulary.matches(decode("04", 3), "RESOURCE_LOAD"))
        assertEquals(null, LegacyEdgeVocabulary.resolve("RESOURCE_CONTAINS"))
    }

    private fun decode(label: String, version: Int): Edge =
        NodeSerializer.decodeEdge(label.toInt(16), NodeId(5), NodeId(9), version = version)

    private fun semanticKind(edge: Edge): String = when (edge) {
        is DataFlowEdge -> edge.kind.name
        is TypeEdge -> edge.kind.name
        is ControlFlowEdge -> edge.kind.name
        is ResourceEdge -> edge.kind.name
        is CallEdge -> "${edge.isVirtual},${edge.isDynamic}"
    }
}
