package io.johnsonlee.graphite.cypher

import io.johnsonlee.graphite.graph.AnalysisCompleteness
import io.johnsonlee.graphite.graph.ArtifactEvidence
import io.johnsonlee.graphite.graph.ArtifactRole
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.input.AnalysisIdentity
import kotlin.test.Test
import kotlin.test.assertEquals

/**
 * `facts('graphite', 'analysis-artifact', 1)`: the artifacts a graph's completeness evidence lists, each with its role and
 * its multi-release observation as recorded. A record belongs to its graph: two graphs that record the same name hold two
 * observations, and nothing here says they are the same archive. A graph whose evidence lists none answers no record
 * under unknown coverage, which is not "no artifact"; a graph without evidence does not hold the definition (`ABSENT`).
 */
class AnalysisArtifactRowsTest {
    private fun graph(vararg artifacts: Pair<String, ArtifactEvidence>): Graph =
        DefaultGraph.Builder()
            .setAnalysisCompleteness(AnalysisCompleteness(AnalysisIdentity(), artifacts.toMap(), emptyMap(), emptyMap()))
            .build()

    private val query =
        "UNWIND facts('graphite', 'analysis-artifact', 1) AS g UNWIND g.records AS r " +
            "RETURN g.graphId AS graph, g.coverage AS coverage, r.artifact AS artifact, r.role AS role, " +
            "r.multi_release AS multi_release ORDER BY graph, artifact"

    private val state =
        "UNWIND facts('graphite', 'analysis-artifact', 1) AS g " +
            "RETURN g.graphId AS graph, g.coverage AS coverage, size(g.records) AS n"

    @Test
    fun `the same recorded name in two graphs is two observations, each of its own graph`() {
        // As two real corpora record it: one shard's archive carries versioned class entries, the other's does not.
        val tika = graph("shard-00.jar" to ArtifactEvidence(ArtifactRole.APPLICATION, multiRelease = true))
        val hive = graph("shard-00.jar" to ArtifactEvidence(ArtifactRole.APPLICATION))
        val boot =
            graph(
                "BOOT-INF/classes/" to ArtifactEvidence(ArtifactRole.APPLICATION),
                "slf4j-api-2.0.16.jar" to ArtifactEvidence(ArtifactRole.LIBRARY, multiRelease = true))
        val graphs = listOf(CypherGraph("tika", tika), CypherGraph("hive", hive), CypherGraph("boot", boot))
        val rows = CrossGraphCypherExecutor(graphs).execute(query).rows
        assertEquals(
            listOf(
                listOf("boot", "UNKNOWN", "BOOT-INF/classes/", "APPLICATION", false),
                listOf("boot", "UNKNOWN", "slf4j-api-2.0.16.jar", "LIBRARY", true),
                listOf("hive", "UNKNOWN", "shard-00.jar", "APPLICATION", false),
                listOf("tika", "UNKNOWN", "shard-00.jar", "APPLICATION", true)),
            rows.map { listOf(it["graph"], it["coverage"], it["artifact"], it["role"], it["multi_release"]) })
        // One graph alone answers its own record.
        val single = CypherExecutor(tika).execute(query).rows.single()
        assertEquals(listOf("shard-00.jar", "APPLICATION", true), listOf(single["artifact"], single["role"], single["multi_release"]))
    }

    @Test
    fun `evidence that lists no artifact is an unclaimed empty list, and no evidence at all is absent`() {
        val graphs = listOf(CypherGraph("listless", graph()), CypherGraph("bare", DefaultGraph.Builder().build()))
        val states = CrossGraphCypherExecutor(graphs).execute(state).rows
        assertEquals(
            listOf(listOf("listless", "UNKNOWN", 0L), listOf("bare", "ABSENT", 0L)),
            states.map { listOf(it["graph"], it["coverage"], (it["n"] as Number).toLong()) })
    }
}
