package io.johnsonlee.graphite.cli

import com.google.gson.Gson
import com.google.gson.JsonParser
import java.nio.file.Files
import java.nio.file.Path
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

internal class OpenApiIntegrityContractTest {
    @Test
    fun `native captured integrity contract matches generated JVM operations`() {
        val root = generateSequence(Path.of("").toAbsolutePath()) { it.parent }
            .first { Files.exists(it.resolve("backend/explore/src/openapi.json")) }
        val captured = JsonParser.parseString(Files.readString(root.resolve("backend/explore/src/openapi.json"))).asJsonObject
        val generated = Gson().toJsonTree(OpenApiSpecBuilder().build()).asJsonObject
        for (path in listOf("/api/cypher", "/api/cypher/graphs", "/api/graphs/{graphId}/cypher")) {
            for (method in listOf("get", "post")) {
                val expected = generated.getAsJsonObject("paths").getAsJsonObject(path).getAsJsonObject(method)
                val actual = captured.getAsJsonObject("paths").getAsJsonObject(path).getAsJsonObject(method)
                val parameter = expected.getAsJsonArray("parameters").single {
                    it.asJsonObject.get("name").asString == "maxIntegrityChecks"
                }
                assertEquals(parameter, actual.getAsJsonArray("parameters").single {
                    it.asJsonObject.get("name").asString == "maxIntegrityChecks"
                })
                val schema = parameter.asJsonObject.getAsJsonObject("schema")
                assertEquals(1, schema.get("minimum").asInt)
                assertEquals(100_000_000, schema.get("maximum").asInt)
                assertEquals(100_000_000, schema.get("default").asInt)
                val response = expected.getAsJsonObject("responses").get("429")
                assertEquals(response, actual.getAsJsonObject("responses").get("429"))
                assertTrue(response.toString().contains("cypher_integrity_budget_exceeded"))
                if (method == "post") {
                    fun property(operation: com.google.gson.JsonObject) = operation.getAsJsonObject("requestBody")
                        .getAsJsonObject("content").getAsJsonObject("application/json")
                        .getAsJsonObject("schema").getAsJsonObject("properties").get("maxIntegrityChecks")
                    assertEquals(schema, property(expected))
                    assertEquals(property(expected), property(actual))
                }
            }
        }
    }
}
