package io.johnsonlee.graphite.cli

import com.google.gson.JsonParser
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.webgraph.GraphStore
import java.nio.file.Files
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNotNull

/** Original HTTP response bodies from the a65c8cb6-compatible JVM explorer, including its Gson number policy. */
class LegacyExploreProjectionTest {
    private fun fixture(name: String) =
        JsonParser.parseString(requireNotNull(javaClass.getResource("/legacy-explore-$name.json")).readText()).asJsonObject

    @Test
    fun `all supported nodes and edges keep their original serialized responses`() {
        val dir = Files.createTempDirectory("legacy-explore")
        try {
            fixture("graph").entrySet().forEach { (name, hex) ->
                Files.write(dir.resolve(name), hex.asString.chunked(2).map { it.toInt(16).toByte() }.toByteArray())
            }
            val graph = GraphStore.load(dir, GraphStore.LoadMode.MAPPED)
            val expected = fixture("jvm")
            expected["nodes"].asJsonArray.forEachIndexed { id, json ->
                val map = nodeToMap(assertNotNull(graph.node(NodeId(id))), graph)
                if (json.asJsonObject.has("errorStatus")) {
                    assertFailsWith<IllegalArgumentException> { GRAPHITE_GSON.toJson(map) }
                } else {
                    assertEquals(json, JsonParser.parseString(GRAPHITE_GSON.toJson(map)), "node $id")
                }
            }
            val edges = graph.outgoing(NodeId(0)).map(::edgeToMap).toList()
            assertEquals(expected["edges"], JsonParser.parseString(GRAPHITE_GSON.toJson(edges)))
        } finally {
            dir.toFile().deleteRecursively()
        }
    }
}
