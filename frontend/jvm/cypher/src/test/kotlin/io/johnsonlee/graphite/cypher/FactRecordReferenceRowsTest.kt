package io.johnsonlee.graphite.cypher

import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.graph.AnalysisCompleteness
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.input.AnalysisIdentity
import io.johnsonlee.graphite.ir.FACT_REFERENCE_CONTRACT_VERSION
import io.johnsonlee.graphite.ir.v1.FactCoverage
import io.johnsonlee.graphite.ir.v1.FactEntry
import io.johnsonlee.graphite.ir.v1.FactEnumRef
import io.johnsonlee.graphite.ir.v1.FactFamily
import io.johnsonlee.graphite.ir.v1.FactField
import io.johnsonlee.graphite.ir.v1.FactIdentity
import io.johnsonlee.graphite.ir.v1.FactInventory
import io.johnsonlee.graphite.ir.v1.FactList
import io.johnsonlee.graphite.ir.v1.FactMap
import io.johnsonlee.graphite.ir.v1.FactNull
import io.johnsonlee.graphite.ir.v1.FactRecord
import io.johnsonlee.graphite.ir.v1.FactRecordRef
import io.johnsonlee.graphite.ir.v1.FactRole
import io.johnsonlee.graphite.ir.v1.FactType
import io.johnsonlee.graphite.ir.v1.FactValue
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith

/**
 * A record reference through `facts()`: the role reads as the definition it refers to and the key of the record, by the
 * target's key role names, and a query joins the two families on it with the operators every query has. The stored
 * inventory is the one of `backend/storage/fixtures/facts-graph-references`, which the Rust engine's test reads
 * (`a_record_reference_is_read_with_its_target_and_named_key_and_joins_that_record`): the expectations are the same.
 */
class FactRecordReferenceRowsTest {
    private fun identity(namespace: String, name: String) =
        FactIdentity.newBuilder().setNamespace(namespace).setName(name).setVersion(1).build()

    private fun role(name: String, type: FactType, build: FactRole.Builder.() -> Unit = {}) =
        FactRole.newBuilder().setName(name).setType(type).apply(build).build()

    private fun value(build: FactValue.Builder.() -> Unit) = FactValue.newBuilder().apply(build).build()

    private fun record(vararg fields: Pair<Int, FactValue>): FactRecord =
        FactRecord.newBuilder()
            .addAllFields(fields.map { (role, value) -> FactField.newBuilder().setRole(role).setValue(value).build() })
            .build()

    private fun reference(region: String, site: Int): FactValue {
        val key = FactRecordRef.newBuilder().addKey(value { stringValue = region }).addKey(value { nodeValue = site })
        return value { recordRefValue = key.build() }
    }

    private fun list(vararg values: FactValue) = value { listValue = FactList.newBuilder().addAllValues(values.toList()).build() }

    /**
     * Orders (`eu`, node 1) and (`us`, node 2); `s-1` refers to the first and, in order, to both; `s-2` to none; `s-3`
     * holds null where a reference would be.
     */
    private fun shop(first: Int): Graph {
        val order = identity("shop", "order")
        val orders =
            FactFamily.newBuilder()
                .setIdentity(order)
                .setCoverage(FactCoverage.FACT_COVERAGE_COMPLETE)
                .addRoles(role("region", FactType.FACT_TYPE_STRING) { isRequired = true; isKey = true })
                .addRoles(role("site", FactType.FACT_TYPE_NODE) { isRequired = true; isKey = true })
                .addRecords(record(0 to value { stringValue = "eu" }, 1 to value { nodeValue = 1 }))
                .addRecords(record(0 to value { stringValue = "us" }, 1 to value { nodeValue = 2 }))
        val shipments =
            FactFamily.newBuilder()
                .setIdentity(identity("shop", "shipment"))
                .addDependencies(order)
                .addRoles(role("id", FactType.FACT_TYPE_STRING) { isRequired = true; isKey = true })
                .addRoles(role("order", FactType.FACT_TYPE_RECORD_REF) { target = order })
                .addRoles(role("earlier", FactType.FACT_TYPE_RECORD_REF) { target = order; isRepeated = true; isOrdered = true })
                .addRecords(
                    record(0 to value { stringValue = "s-1" }, 1 to reference("eu", 1), 2 to list(reference("us", 2), reference("eu", 1))))
                .addRecords(record(0 to value { stringValue = "s-2" }, 2 to list()))
                .addRecords(record(0 to value { stringValue = "s-3" }, 1 to value { nullValue = FactNull.FACT_NULL }))
        val inventory =
            FactInventory.newBuilder().setContractVersion(FACT_REFERENCE_CONTRACT_VERSION).addFamilies(orders).addFamilies(shipments)
        val builder = DefaultGraph.Builder()
        builder.addNode(IntConstant(NodeId(1), first))
        builder.addNode(IntConstant(NodeId(2), first + 1))
        builder.setFactInventory(inventory.build().toByteArray())
        return builder.build()
    }

    private val shipments = "UNWIND facts('shop', 'shipment', 1) AS g UNWIND g.records AS s"

    private val join =
        "$shipments UNWIND facts('shop', 'order', 1) AS og UNWIND og.records AS o WITH g, og, s, o " +
            "WHERE og.graphId = g.graphId AND factKey(o) = factKey(s.order.key) " +
            "MATCH (n:IntConstant) WHERE n = o.site " +
            "RETURN g.graphId AS graph, s.id AS shipment, o.region AS region, n.value AS value ORDER BY graph"

    @Test
    fun `factKey preserves nested wire tags and raw bits and rejects an ordinary map`() {
        val fields = FactMap.newBuilder()
            .addEntries(FactEntry.newBuilder().setName("z").setValue(value { int32Value = 1 }))
            .addEntries(FactEntry.newBuilder().setName("a").setValue(value { int64Value = 1 }))
        val key = list(
            value { mapValue = fields.build() },
            value { float32Value = Float.fromBits(0x7fc00001) },
            value { float64Value = -0.0 },
            value { enumRefValue = FactEnumRef.newBuilder().setEnumClass("shop.Kind").setEnumName("A").build() },
            value { boolValue = false },
            value { nullValue = FactNull.FACT_NULL })
        val family = FactFamily.newBuilder()
            .setIdentity(identity("shop", "item"))
            .addRoles(role("id", FactType.FACT_TYPE_VALUE) { isRequired = true; isKey = true })
            .addRecords(record(0 to key))
        val inventory = FactInventory.newBuilder().setContractVersion(FACT_REFERENCE_CONTRACT_VERSION).addFamilies(family)
        val builder = DefaultGraph.Builder()
        builder.setFactInventory(inventory.build().toByteArray())
        val executor = CypherExecutor(builder.build())
        val query = "UNWIND facts('shop','item',1) AS g UNWIND g.records AS r RETURN factKey(r) AS k"
        assertEquals(
            listOf(
                "fk1", "shop", "item", "1", "id", "list", "6", "map", "2", "z", "i32", "1", "a", "i64", "1",
                "f32", "7fc00001", "f64", "8000000000000000", "enum", "shop.Kind", "A", "bool", "false", "null"),
            executor.execute(query).rows.single()["k"])
        assertFailsWith<CypherException> { executor.execute("RETURN factKey({id: 1}) AS k") }
    }

    @Test
    fun `a stored reference is read with its target and named key, and joins the record it names`() {
        val graph = shop(7)
        val one = CypherExecutor(graph)
        val target = mapOf("namespace" to "shop", "name" to "order", "version" to 1L)
        val read = one.execute("$shipments RETURN s.id AS id, keys(s) AS keys, s.order AS o, s.earlier AS earlier ORDER BY id").rows
        assertEquals(listOf("id", "order", "earlier"), read[0]["keys"])
        val first = read[0]["o"] as Map<*, *>
        assertEquals(target, first["target"])
        assertEquals("eu", (first["key"] as Map<*, *>)["region"])
        assertEquals(listOf("region", "site"), (first["key"] as Map<*, *>).keys.toList())
        assertEquals(listOf("us", "eu"), (read[0]["earlier"] as List<*>).map { ((it as Map<*, *>)["key"] as Map<*, *>)["region"] })
        // A missing optional reference is no key of the record; an empty list is one.
        assertEquals(listOf("id", "earlier"), read[1]["keys"])
        assertEquals(null, read[1]["o"])
        assertEquals(emptyList<Any?>(), read[1]["earlier"])
        // A reference role that holds null is a key of the record, and reads null.
        assertEquals(listOf("id", "order"), read[2]["keys"])
        assertEquals(null, read[2]["o"])
        val joined = one.execute(join).rows.single()
        assertEquals(listOf("s-1", "eu", 7), listOf(joined["shipment"], joined["region"], joined["value"]))
    }

    @Test
    fun `across graphs a reference resolves in the graph that holds it and its node key is that graph's node`() {
        // The same ids in both graphs, with other values: two shipments and four orders make two joins.
        val graphs = listOf(CypherGraph("a", shop(7)), CypherGraph("b", shop(70)))
        val executor = CrossGraphCypherExecutor(graphs)
        val rows = executor.execute(join).rows
        val query = "$shipments WITH g,s WHERE s.id = 's-1' RETURN g.graphId AS graph, factKey(s.order.key) AS k ORDER BY graph"
        val keys = executor.execute(query).rows.map { it["k"] }
        assertEquals(
            listOf("a", "b").map { listOf("fk1", "shop", "order", "1", "region", "str", "eu", "site", "node", it, "1") },
            keys)
        assertEquals(
            listOf(listOf("a", "s-1", "eu", 7), listOf("b", "s-1", "eu", 70)),
            rows.map { listOf(it["graph"], it["shipment"], it["region"], it["value"]) })
    }

    @Test
    fun `a duplicate class joins the origin its graph recorded when that origin is one of its sources`() {
        fun duplicates(origins: Map<String, String>): Graph {
            val recorded =
                linkedMapOf(
                    "com.acme.App" to listOf("BOOT-INF/classes/", "lib/acme-old.jar"),
                    "org.slf4j.Logger" to listOf("lib/slf4j-api-2.jar", "lib/a-shaded.jar"))
            val builder = DefaultGraph.Builder()
            builder.setAnalysisCompleteness(AnalysisCompleteness(AnalysisIdentity(), emptyMap(), emptyMap(), emptyMap(), recorded))
            for ((className, origin) in origins) builder.addClassOrigin(className, origin)
            return builder.build()
        }
        // App's recorded origin is the second of its sources; Logger's is an archive its sources do not name.
        val linked = duplicates(mapOf("com.acme.App" to "lib/acme-old.jar", "org.slf4j.Logger" to "lib/logback.jar"))
        val query =
            "UNWIND facts('graphite', 'duplicate-class', 1) AS g UNWIND g.records AS d " +
                "UNWIND facts('graphite', 'class-origin', 1) AS og UNWIND og.records AS o WITH g, og, d, o " +
                "WHERE og.graphId = g.graphId AND factKey(o) = factKey(d.class_origin.key) " +
                "RETURN g.graphId AS graph, d.class AS class, d.class_origin.target.name AS target, o.origin AS origin ORDER BY graph"
        val one = CypherExecutor(linked).execute(query).rows.single()
        assertEquals(listOf("com.acme.App", "class-origin", "lib/acme-old.jar"), listOf(one["class"], one["target"], one["origin"]))
        // A graph that recorded no origin lists the same duplicates and joins nothing; the other graph's origin is not its.
        val graphs = listOf(CypherGraph("a", linked), CypherGraph("b", duplicates(emptyMap())))
        val across = CrossGraphCypherExecutor(graphs)
        assertEquals(listOf("a" to "lib/acme-old.jar"), across.execute(query).rows.map { it["graph"] to it["origin"] })
        val counted = across.execute("UNWIND facts('graphite', 'duplicate-class', 1) AS g RETURN g.graphId AS graph, size(g.records) AS n")
        assertEquals(listOf("a" to 2L, "b" to 2L), counted.rows.map { it["graph"] to (it["n"] as Number).toLong() })
    }
}
