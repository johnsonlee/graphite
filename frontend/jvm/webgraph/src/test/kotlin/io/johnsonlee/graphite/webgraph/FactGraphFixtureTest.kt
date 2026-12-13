package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.cypher.CypherException
import io.johnsonlee.graphite.cypher.CypherExecutionBudget
import io.johnsonlee.graphite.cypher.CypherExecutor
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.ir.CheckedFactInventorySource
import io.johnsonlee.graphite.ir.FACT_CONTRACT_VERSION
import io.johnsonlee.graphite.ir.FACT_REFERENCE_CONTRACT_VERSION
import io.johnsonlee.graphite.ir.IR_EXTENDED_SCHEMA_VERSION
import io.johnsonlee.graphite.ir.IrReader
import io.johnsonlee.graphite.ir.v1.Chunk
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
import io.johnsonlee.graphite.ir.v1.Header
import io.johnsonlee.graphite.ir.v1.Trailer
import java.io.ByteArrayOutputStream
import java.nio.file.Files
import java.nio.file.Path
import kotlin.io.path.listDirectoryEntries
import kotlin.io.path.name
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith

/**
 * The graphs under `backend/storage/fixtures/facts-graph*`, which this writer saved and the Rust reader's tests open
 * (`backend/cypher/src/engine/fact_rows_tests.rs`): one definition claimed complete with records, one of unknown coverage
 * without any, one claimed complete without any, and none of a fourth; `facts-graph-other` holds the same request definition
 * over another definition of what it depends on, and `facts-graph-references` an inventory of contract version 2 whose
 * records refer to one another. The checked-in directories must still be what this test describes, read by
 * both load modes; `GRAPHITE_REGENERATE_FACT_FIXTURES=<absolute backend/storage/fixtures>` saves them again.
 */
class FactGraphFixtureTest {
    private fun identity(namespace: String, name: String) =
        FactIdentity.newBuilder().setNamespace(namespace).setName(name).setVersion(1).build()

    private fun role(name: String, type: FactType, build: FactRole.Builder.() -> Unit = {}) =
        FactRole.newBuilder().setName(name).setType(type).apply(build).build()

    private fun value(build: FactValue.Builder.() -> Unit) = FactValue.newBuilder().apply(build).build()

    private fun record(vararg fields: Pair<Int, FactValue>): FactRecord =
        FactRecord.newBuilder()
            .addAllFields(fields.map { (role, value) -> FactField.newBuilder().setRole(role).setValue(value).build() })
            .build()

    private fun binding(slot: Int, node: Int): FactValue {
        val entries =
            listOf("slot" to value { int32Value = slot }, "value" to value { nodeValue = node })
                .map { (name, value) -> FactEntry.newBuilder().setName(name).setValue(value).build() }
        return value { mapValue = FactMap.newBuilder().addAllEntries(entries).build() }
    }

    private fun list(vararg values: FactValue) = value { listValue = FactList.newBuilder().addAllValues(values.toList()).build() }

    /** The inventory of a fixture; [dependencyRole] is the one role of `probe:dependency@1`. */
    private fun inventory(dependencyRole: String): FactInventory {
        val dependency = identity("probe", "dependency")
        val method = FactEnumRef.newBuilder().setEnumClass("shop.Method").setEnumName("applePay").build()
        val request =
            FactFamily.newBuilder()
                .setIdentity(identity("acme.http", "request"))
                .setCoverage(FactCoverage.FACT_COVERAGE_COMPLETE)
                .addDependencies(dependency)
                .addRoles(role("site", FactType.FACT_TYPE_NODE) { isRequired = true; isKey = true })
                .addRoles(role("verb", FactType.FACT_TYPE_STRING) { isRequired = true })
                .addRoles(role("status", FactType.FACT_TYPE_INT32))
                .addRoles(role("bytes", FactType.FACT_TYPE_INT64))
                .addRoles(role("method", FactType.FACT_TYPE_ENUM_REF))
                .addRoles(role("bindings", FactType.FACT_TYPE_VALUE) { isRepeated = true; isOrdered = true })
                .addRecords(
                    record(
                        0 to value { nodeValue = 1 },
                        1 to value { stringValue = "POST" },
                        2 to value { int32Value = 201 },
                        // One past the largest integer a double holds exactly.
                        3 to value { int64Value = 9007199254740993L },
                        4 to value { enumRefValue = method },
                        // Two slots naming one value.
                        5 to list(binding(0, 2), binding(1, 2))))
                // status is present and null, bytes and method are missing, bindings is present and empty.
                .addRecords(
                    record(
                        0 to value { nodeValue = 2 },
                        1 to value { stringValue = "GET" },
                        2 to value { nullValue = FactNull.FACT_NULL },
                        5 to list()))
        val unknownEmpty =
            FactFamily.newBuilder().setIdentity(dependency).addRoles(role(dependencyRole, FactType.FACT_TYPE_STRING))
        val completeEmpty =
            FactFamily.newBuilder()
                .setIdentity(identity("probe", "complete-empty"))
                .setCoverage(FactCoverage.FACT_COVERAGE_COMPLETE)
                .addRoles(role("key", FactType.FACT_TYPE_STRING))
        return FactInventory.newBuilder()
            .setContractVersion(FACT_CONTRACT_VERSION)
            .addFamilies(request)
            .addFamilies(unknownEmpty)
            .addFamilies(completeEmpty)
            .build()
    }

    private fun reference(region: String, site: Int): FactValue {
        val key = FactRecordRef.newBuilder().addKey(value { stringValue = region }).addKey(value { nodeValue = site })
        return value { recordRefValue = key.build() }
    }

    /**
     * An inventory of the contract that has the record reference: `shop:order@1`, keyed by a string and a node, and
     * `shop:shipment@1`, which refers to an order once (`order`, missing in the second record) and to several in order
     * (`earlier`).
     */
    private fun references(): FactInventory {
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
                    record(
                        0 to value { stringValue = "s-1" },
                        1 to reference("eu", 1),
                        2 to list(reference("us", 2), reference("eu", 1))))
                .addRecords(record(0 to value { stringValue = "s-2" }, 2 to list()))
                // Null where a reference would be.
                .addRecords(record(0 to value { stringValue = "s-3" }, 1 to value { nullValue = FactNull.FACT_NULL }))
        return FactInventory.newBuilder()
            .setContractVersion(FACT_REFERENCE_CONTRACT_VERSION)
            .addFamilies(orders)
            .addFamilies(shipments)
            .addAllFamilies(keyFamilies())
            .build()
    }

    // Each reference must find just its own tag, including when Cypher displays the same value for several keys.
    private fun keyFamilies(): List<FactFamily> {
        val target = identity("probe", "target")
        val targets = FactFamily.newBuilder().setIdentity(target)
            .addRoles(role("key", FactType.FACT_TYPE_VALUE) { isRequired = true; isKey = true })
            .addRoles(role("tag", FactType.FACT_TYPE_STRING) { isRequired = true })
        val sources = FactFamily.newBuilder().setIdentity(identity("probe", "source")).addDependencies(target)
            .addRoles(role("link", FactType.FACT_TYPE_RECORD_REF) { this.target = target; isRequired = true })
            .addRoles(role("tag", FactType.FACT_TYPE_STRING) { isRequired = true })
        val map = FactMap.newBuilder()
            .addEntries(FactEntry.newBuilder().setName("a").setValue(value { int32Value = 1 }))
            .addEntries(FactEntry.newBuilder().setName("b").setValue(value { int64Value = 1 })).build()
        val enumeration = FactEnumRef.newBuilder().setEnumClass("shop.Method").setEnumName("applePay").build()
        val shaped = FactMap.newBuilder()
            .addEntries(FactEntry.newBuilder().setName("enumClass").setValue(value { stringValue = enumeration.enumClass }))
            .addEntries(FactEntry.newBuilder().setName("enumName").setValue(value { stringValue = enumeration.enumName })).build()
        val missing = value { nullValue = FactNull.FACT_NULL }
        val flag = value { boolValue = true }
        val keys = listOf(
            value { int32Value = 1 }, value { int64Value = 1 },
            value { float32Value = 1f }, value { float64Value = 1.0 },
            value { float64Value = 0.0 }, value { float64Value = -0.0 },
            value { float32Value = Float.fromBits(0x7fc00001) }, value { float32Value = Float.fromBits(0x7fc00002) },
            list(value { mapValue = map }),
            list(value { mapValue = FactMap.newBuilder().addAllEntries(map.entriesList.reversed()).build() }),
            list(missing, flag), list(flag, missing),
            value { enumRefValue = enumeration }, value { mapValue = shaped })
        keys.forEachIndexed { index, key ->
            val tag = value { stringValue = "k$index" }
            targets.addRecords(record(0 to key, 1 to tag))
            sources.addRecords(record(0 to value { recordRefValue = FactRecordRef.newBuilder().addKey(key).build() }, 1 to tag))
        }
        return listOf(targets.build(), sources.build())
    }

    @Test
    fun `imported references join exactly one wire key after save and reopen`() {
        val stream = ByteArrayOutputStream()
        val header = Header.newBuilder().setSchemaVersion(IR_EXTENDED_SCHEMA_VERSION).setLanguage("probe")
        Chunk.newBuilder().setHeader(header).build().writeDelimitedTo(stream)
        val facts = FactInventory.newBuilder().setContractVersion(FACT_REFERENCE_CONTRACT_VERSION).addAllFamilies(keyFamilies())
        Chunk.newBuilder().setFacts(facts).build().writeDelimitedTo(stream)
        Chunk.newBuilder().setTrailer(Trailer.getDefaultInstance()).build().writeDelimitedTo(stream)
        val graph = IrReader(DefaultGraph.Builder()).read(stream.toByteArray().inputStream()).first
        val scratch = Files.createTempDirectory("wire-key")
        try {
            val dir = scratch.resolve("graph")
            GraphStore.save(graph, dir)
            val loaded = GraphStore.load(dir, GraphStore.LoadMode.EAGER)
            try {
                assertKeyJoins(CypherExecutor(loaded))
                assertKeyJoins(CypherExecutor(loaded, CypherExecutionBudget(100_000)))
            } finally {
                (loaded as? AutoCloseable)?.close()
            }
        } finally {
            scratch.toFile().deleteRecursively()
        }
    }

    private fun assertKeyJoins(executor: CypherExecutor) {
        val prefix = "UNWIND facts('probe','source',1) AS sg UNWIND sg.records AS s " +
            "UNWIND facts('probe','target',1) AS tg UNWIND tg.records AS t " +
            "WITH sg,tg,s,t WHERE sg.graphId = tg.graphId AND "
        val expected = (0..13).map { "k$it" }.sorted().map { mapOf("src" to it, "dst" to it) }
        val direct = prefix + "factKey(t) = factKey(s.link.key) RETURN s.tag AS src,t.tag AS dst ORDER BY src"
        assertEquals(expected, executor.execute(direct).rows)
        val inputs = prefix.substringBefore("WITH")
        val keys = "sg.graphId AS g,tg.graphId AS h,factKey(t) AS tk,factKey(s.link.key) AS rk"
        val aliases = "${inputs}WITH $keys,s.tag AS src,t.tag AS dst WHERE g=h AND tk=rk RETURN src,dst ORDER BY src"
        assertEquals(expected, executor.execute(aliases).rows)
        for (order in listOf("ASC", "DESC")) {
            val ordered = "${inputs}WITH sg,tg,s,t ORDER BY t.tag $order"
            for (projection in listOf("DISTINCT $keys", "$keys,count(*) AS n")) {
                val pairs = "$ordered WITH $projection"
                assertEquals(196L, executor.execute("$pairs RETURN count(*) AS total").rows.single()["total"])
                val joined = "$pairs WITH g,h,rk,tk WHERE g=h AND tk=rk RETURN count(*) AS total"
                assertEquals(14L, executor.execute(joined).rows.single()["total"])
            }
        }
        val source = "UNWIND facts('probe','source',1) AS g UNWIND g.records AS s"
        val first = "$source WITH s WHERE s.tag='k0' RETURN factKey(s.link.key) AS k,factKey(s) AS u,factKey(null) AS n"
        val key = listOf("fk1", "probe", "target", "1", "key", "i32", "1")
        assertEquals(mapOf("k" to key, "u" to null, "n" to null), executor.execute(first).rows.single())
        for (arg in listOf("{}", "1", "", "null,null")) {
            assertFailsWith<CypherException> { executor.execute("RETURN factKey($arg) AS k") }
        }
        val scalar = prefix + "s.tag='k0' AND t.key = s.link.key.key RETURN count(*) AS n"
        assertEquals(4L, executor.execute(scalar).rows.single()["n"])
        assertEquals(listOf(mapOf("n" to 4L)), executor.execute(prefix + "s.tag = 'k0' AND t.key = 1 RETURN count(*) AS n").rows)
        val projection = prefix + "s.tag = 'k0' AND t.tag = 'k1' " +
            "RETURN keys(t) AS names, s.link.key AS refKey, t.key + 1 AS incremented"
        assertEquals(
            listOf(mapOf("names" to listOf("key", "tag"), "refKey" to mapOf("key" to 1L), "incremented" to 2L)),
            executor.execute(projection).rows)
    }

    private val fixtures =
        mapOf(
            "facts-graph" to inventory("key"),
            "facts-graph-other" to inventory("other"),
            "facts-graph-references" to references())

    /** A lambda and an anonymous class, the two kinds of member a producer fingerprints. */
    private val syntheticIdentities =
        mapOf(
            "shop.Cart.lambda\$run\$0(int)" to "000102030405060708090a0b0c0d0e0f",
            "shop.Cart\$1" to "abababababababababababababababab")

    private fun graph(inventory: FactInventory): Graph {
        val builder = DefaultGraph.Builder()
        builder.addNode(IntConstant(NodeId(1), 7))
        builder.addNode(IntConstant(NodeId(2), 8))
        builder.addEnumValues("shop.Method", "card", emptyList())
        builder.addEnumValues("shop.Method", "applePay", listOf(1))
        for ((member, identity) in syntheticIdentities) builder.addSyntheticIdentity(member, identity)
        builder.setFactInventory(inventory.toByteArray())
        return builder.build()
    }

    @Test
    fun `the checked-in fact graphs are what this writer saves, read by both load modes`() {
        System.getenv("GRAPHITE_REGENERATE_FACT_FIXTURES")?.let { root ->
            for ((name, inventory) in fixtures) GraphStore.save(graph(inventory), Path.of(root).resolve(name))
        }
        val scratch = Files.createTempDirectory("fact-graph-fixture")
        try {
            for ((name, inventory) in fixtures) {
                // A private copy: the reader writes derived files beside a graph it reads.
                val source = Path.of(javaClass.getResource("/$name/graph.manifest")!!.toURI()).parent
                val copy = Files.createDirectory(scratch.resolve(name))
                source.listDirectoryEntries().forEach { Files.copy(it, copy.resolve(it.name)) }
                assertEquals(emptyList(), GraphStore.verify(copy), name)
                val metadataFormat = Files.readAllBytes(copy.resolve(GraphStore.METADATA_FILE))[3].toInt()
                assertEquals(NodeSerializer.FACT_INVENTORY_METADATA_VERSION, metadataFormat, name)
                for (mode in listOf(GraphStore.LoadMode.EAGER, GraphStore.LoadMode.MAPPED)) holds(copy, mode, inventory)
            }
        } finally {
            scratch.toFile().deleteRecursively()
        }
    }

    private fun holds(dir: Path, mode: GraphStore.LoadMode, inventory: FactInventory) {
        val loaded = GraphStore.load(dir, mode)
        try {
            assertEquals(inventory, (loaded as CheckedFactInventorySource).checkedFactInventory(), "$dir $mode")
            assertEquals(listOf(7, 8), listOf(1, 2).map { (loaded.node(NodeId(it)) as IntConstant).value }, "$dir $mode")
            assertEquals(listOf(1), loaded.enumValues("shop.Method", "applePay"), "$dir $mode")
            assertEquals(syntheticIdentities, loaded.syntheticIdentities().toMap(), "$dir $mode")
        } finally {
            (loaded as? AutoCloseable)?.close()
        }
    }
}
