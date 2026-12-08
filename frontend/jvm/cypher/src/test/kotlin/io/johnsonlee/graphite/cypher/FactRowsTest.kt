package io.johnsonlee.graphite.cypher

import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.TypeDescriptor
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.ir.FACT_CONTRACT_VERSION
import io.johnsonlee.graphite.ir.FactInventoryException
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
import io.johnsonlee.graphite.ir.v1.FactRole
import io.johnsonlee.graphite.ir.v1.FactType
import io.johnsonlee.graphite.ir.v1.FactValue
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertTrue

/**
 * `facts(namespace, name, version)` through the query entry points that exist: one map per selected graph says what the
 * graph holds of a definition this engine has no code for and what its producer claimed about it, and the records are
 * unwound, filtered and joined to nodes with the operators every query has. The enum declarations a graph's metadata holds
 * are read through the same call, and a query that does not name the function answers as it did.
 */
class FactRowsTest {
    private fun role(name: String, type: FactType, build: FactRole.Builder.() -> Unit = {}) =
        FactRole.newBuilder().setName(name).setType(type).apply(build).build()

    private fun value(build: FactValue.Builder.() -> Unit) = FactValue.newBuilder().apply(build).build()

    private fun record(vararg fields: Pair<Int, FactValue>): FactRecord {
        val filled = fields.map { (role, value) -> FactField.newBuilder().setRole(role).setValue(value).build() }
        return FactRecord.newBuilder().addAllFields(filled).build()
    }

    private val nullValue = value { nullValue = FactNull.FACT_NULL }

    private fun identity(namespace: String, name: String, version: Int = 1) =
        FactIdentity.newBuilder().setNamespace(namespace).setName(name).setVersion(version).build()

    private fun inventory(vararg families: FactFamily.Builder): ByteArray {
        val inventory = FactInventory.newBuilder().setContractVersion(FACT_CONTRACT_VERSION)
        families.forEach { inventory.addFamilies(it) }
        return inventory.build().toByteArray()
    }

    /** One record per verb, each referring to node 1; `status` is absent from the first and null in the others. */
    private fun requestFamily(vararg verbs: String): FactFamily.Builder {
        val family =
            FactFamily.newBuilder()
                .setIdentity(identity("acme.http", "request"))
                .addRoles(role("site", FactType.FACT_TYPE_NODE) { isRequired = true })
                .addRoles(role("verb", FactType.FACT_TYPE_STRING) { isRequired = true })
                .addRoles(role("status", FactType.FACT_TYPE_INT32))
        verbs.forEachIndexed { at, verb ->
            val site = value { nodeValue = 1 }
            val named = value { stringValue = verb }
            family.addRecords(if (at == 0) record(0 to site, 1 to named) else record(0 to site, 1 to named, 2 to nullValue))
        }
        return family
    }

    private fun requests(vararg verbs: String): ByteArray = inventory(requestFamily(*verbs))

    private fun graph(constant: Int, inventory: ByteArray? = null): Graph {
        val builder = DefaultGraph.Builder()
        builder.addNode(IntConstant(NodeId(1), constant))
        builder.addEnumValues("shop.Method", "card", emptyList())
        builder.addEnumValues("shop.Method", "applePay", listOf(1))
        if (inventory != null) builder.setFactInventory(inventory)
        return builder.build()
    }

    private val request = "facts('acme.http', 'request', 1)"

    /** What each selected graph says of a definition: its id, its coverage state and how many records it holds. */
    private fun states(call: String, vararg graphs: Pair<String, Graph>): List<List<Any?>> {
        val query = "UNWIND $call AS g RETURN g.graphId AS graph, g.coverage AS coverage, size(g.records) AS n"
        val rows =
            if (graphs.size == 1 && graphs[0].first.isEmpty()) {
                CypherExecutor(graphs[0].second).execute(query).rows
            } else {
                CrossGraphCypherExecutor(graphs.map { (id, graph) -> CypherGraph(id, graph) }).execute(query).rows
            }
        return rows.map { listOf(it["graph"], it["coverage"], (it["n"] as Number).toLong()) }
    }

    @Test
    fun `an empty answer is one of three states, per selected graph`() {
        // The one definition throughout, with no record.
        fun empty(coverage: FactCoverage) = requestFamily().setCoverage(coverage)
        val complete = graph(7, inventory(empty(FactCoverage.FACT_COVERAGE_COMPLETE)))
        val unknown = graph(7, inventory(empty(FactCoverage.FACT_COVERAGE_UNKNOWN)))
        // A graph with another definition only, and a graph with no inventory at all.
        val other = graph(7, inventory(empty(FactCoverage.FACT_COVERAGE_COMPLETE).setIdentity(identity("acme.http", "other"))))
        val none = graph(7)
        // Each alone: the three answers hold no record and are not the same answer.
        assertEquals("COMPLETE", states(request, "" to complete).single()[1])
        assertEquals("UNKNOWN", states(request, "" to unknown).single()[1])
        assertEquals("ABSENT", states(request, "" to other).single()[1])
        assertEquals("ABSENT", states(request, "" to none).single()[1])
        // Together: one map per selected graph, in the order they were selected, whether or not it holds a record.
        assertEquals(
            listOf(
                listOf("complete", "COMPLETE", 0L),
                listOf("unknown", "UNKNOWN", 0L),
                listOf("other", "ABSENT", 0L),
                listOf("none", "ABSENT", 0L),
                listOf("held", "UNKNOWN", 2L)),
            states(
                request,
                "complete" to complete,
                "unknown" to unknown,
                "other" to other,
                "none" to none,
                "held" to graph(7, requests("POST", "GET"))))
        // The graphs that establish "none" are selected by the state, with the operators a query already has.
        val sources = listOf(CypherGraph("complete", complete), CypherGraph("unknown", unknown), CypherGraph("none", none))
        val established =
            CrossGraphCypherExecutor(sources)
                .execute("UNWIND $request AS g WITH g WHERE g.coverage = 'COMPLETE' AND size(g.records) = 0 RETURN g.graphId AS graph")
        assertEquals(listOf("complete"), established.rows.map { it["graph"] })
        // The enum declarations are a definition every graph holds, and no graph claims them complete.
        assertEquals(listOf(listOf("none", "UNKNOWN", 2L)), states("FACTS('graphite', 'enum-declaration', 1)", "none" to none))
    }

    @Test
    fun `an unseen definition is selected, filtered and joined to its node in one graph`() {
        val executor = CypherExecutor(graph(7, requests("POST", "GET")))
        val unwind = "UNWIND $request AS g UNWIND g.records AS r"
        val joined =
            executor.execute("$unwind MATCH (n:IntConstant) WHERE id(n) = id(r.site) RETURN r.verb AS verb, n.value AS value ORDER BY verb")
        assertEquals(listOf(mapOf("verb" to "GET", "value" to 7), mapOf("verb" to "POST", "value" to 7)), joined.rows)
        // A role a record lacks is not a key; a role that holds null is one.
        val presence = executor.execute("$unwind RETURN r.verb AS verb, keys(r) AS keys ORDER BY verb")
        assertEquals(
            listOf(
                mapOf("verb" to "GET", "keys" to listOf("site", "verb", "status")),
                mapOf("verb" to "POST", "keys" to listOf("site", "verb"))),
            presence.rows)
        val filtered = executor.execute("$unwind WITH r WHERE r.verb = 'POST' RETURN count(*) AS n")
        assertEquals(1L, (filtered.rows.single()["n"] as Number).toLong())
        // The enum declarations of the metadata, through the same call.
        val enums =
            executor
                .execute(
                    "UNWIND facts('graphite', 'enum-declaration', 1) AS g UNWIND g.records AS r " +
                        "RETURN r.class AS class, r.name AS name, size(r.values) AS arguments ORDER BY name")
                .rows
        assertEquals(listOf("applePay", "card"), enums.map { it["name"] })
        assertEquals(listOf("shop.Method", "shop.Method"), enums.map { it["class"] })
        assertEquals(listOf(1L, 0L), enums.map { (it["arguments"] as Number).toLong() })
    }

    @Test
    fun `a call site joins the origin its graph recorded for its class, and no other graph's`() {
        fun shop(origin: String?): Graph {
            val builder = DefaultGraph.Builder()
            val unit = TypeDescriptor("void")
            val caller = MethodDescriptor(TypeDescriptor("shop.Cart"), "pay", emptyList(), unit)
            val callee = MethodDescriptor(TypeDescriptor("lib.Gateway"), "send", emptyList(), unit)
            builder.addNode(CallSiteNode(NodeId(1), caller, callee, 1, null, emptyList()))
            if (origin != null) builder.addClassOrigin("shop.Cart", origin)
            return builder.build()
        }
        val origins = "facts('graphite', 'class-origin', 1)"
        val sites = "UNWIND $origins AS g UNWIND g.records AS r MATCH (c:CallSite)"
        // The origin is the producer's string as stored; the callee's class has none, and stays without one.
        val one = CypherExecutor(shop("BOOT-INF/classes"))
        val joined = one.execute("$sites WHERE c.caller_class = r.class RETURN r.origin AS origin")
        assertEquals(listOf("BOOT-INF/classes"), joined.rows.map { it["origin"] })
        val callee = one.execute("$sites WHERE c.callee_class = r.class RETURN r.origin AS origin")
        assertEquals(emptyList(), callee.rows)
        // The same class in three graphs: joined by graph and class, each call site meets its own graph's origin, and the
        // graph that recorded none says so by its state and joins nothing.
        val graphs = arrayOf("a" to shop("app-1.jar"), "b" to shop("app-2.jar"), "c" to shop(null))
        assertEquals(
            listOf(listOf("a", "UNKNOWN", 1L), listOf("b", "UNKNOWN", 1L), listOf("c", "UNKNOWN", 0L)),
            states(origins, *graphs))
        val across =
            CrossGraphCypherExecutor(graphs.map { (id, graph) -> CypherGraph(id, graph) })
                .execute(
                    "$sites WHERE c.graphId = g.graphId AND c.caller_class = r.class " +
                        "RETURN c.graphId AS graph, r.origin AS origin ORDER BY graph")
        assertEquals(listOf("a" to "app-1.jar", "b" to "app-2.jar"), across.rows.map { it["graph"] to it["origin"] })
        // The artifact dependencies of the metadata, through the same call, field for field: the producer's keys and weight.
        val counted = DefaultGraph.Builder().addArtifactDependency("app-1", "lib", 3).build()
        val dependencies =
            CypherExecutor(counted)
                .execute(
                    "UNWIND facts('graphite', 'artifact-dependency', 1) AS g UNWIND g.records AS r " +
                        "RETURN r.from_artifact AS f, r.to_artifact AS t, r.weight AS w")
                .rows
        assertEquals(listOf(listOf("app-1", "lib", 3L)), dependencies.map { listOf(it["f"], it["t"], (it["w"] as Number).toLong()) })
    }

    @Test
    fun `a derived family is charged for its source before it is built, and is kept nowhere`() {
        val base =
            DefaultGraph.Builder()
                .addClassOrigin("shop.A", "x.jar")
                .addClassOrigin("shop.B", "x.jar")
                .addClassOrigin("shop.C", "y.jar")
                .build()
        // How often the metadata's origins are read: once for their number, once more to build the family.
        var reads = 0
        val counting =
            object : Graph by base {
                override fun classOrigins(): Map<String, String> {
                    reads++
                    return base.classOrigins()
                }
            }
        val rows = FactRows(listOf(CypherGraph("g", counting)), qualified = false)
        val origins = listOf("graphite", "class-origin", 1)
        class OutOfBudget : RuntimeException()
        var checks = 0
        // Room for the graph and two of its three origins: the call ends while the source is being charged, and the family
        // was never built.
        assertFailsWith<OutOfBudget> { rows.select(origins, { if (++checks > 3) throw OutOfBudget() }) }
        assertEquals(1, reads)
        // Unbounded: the graph, three origins charged ahead, then three records of two values each.
        checks = 0
        reads = 0
        assertEquals(3, (rows.select(origins, { checks++ }).single()["records"] as List<*>).size)
        assertEquals(1 + 3 + 3 + 6, checks)
        assertEquals(2, reads)
        // Without a check there is nothing to charge, and a second call builds the family again: none is retained.
        assertEquals(3, (rows.select(origins, null).single()["records"] as List<*>).size)
        assertEquals(4, reads)
    }

    @Test
    fun `the public work budget applies to fact sources and records`() {
        val first = graph(7, requests("GET", "POST"))
        val second = graph(8, requests("PATCH"))
        val sources = listOf(CypherGraph("first", first), CypherGraph("second", second))
        val limited = CrossGraphCypherExecutor(sources, CypherExecutionBudget(1))
        assertFailsWith<CypherBudgetExceededException> {
            limited.execute("RETURN facts('acme.http', 'absent', 1) AS held")
        }

        assertFailsWith<CypherBudgetExceededException> {
            limited.execute("RETURN $request AS held")
        }

        val funded = CypherExecutionContext(CypherExecutionBudget(100))
        val result = CrossGraphCypherExecutor(sources, funded)
            .execute("UNWIND $request AS g RETURN size(g.records) AS records ORDER BY g.graphId")
        assertEquals(listOf(2L, 1L), result.rows.map { (it["records"] as Number).toLong() })
        assertTrue(funded.diagnostics.workUnitsConsumed >= 5)

        val ordinary = CypherExecutionContext(CypherExecutionBudget(1))
        CrossGraphCypherExecutor(sources, ordinary).execute("RETURN 1 AS held")
        assertEquals(0L, ordinary.diagnostics.workUnitsConsumed)
    }

    @Test
    fun `a query that does not name the function answers as it did, with or without an inventory`() {
        val queries =
            listOf(
                "MATCH (n) RETURN n",
                "MATCH (n) RETURN count(n) AS n",
                "MATCH (n) RETURN labels(n) AS labels, keys(n) AS keys, properties(n) AS properties",
                "MATCH (n:IntConstant) WHERE n.value = 7 RETURN id(n) AS id, n.value AS value",
                "MATCH (n)-[r]->(m) RETURN count(r) AS edges",
                "UNWIND [1, 2] AS x RETURN x")
        val plain = graph(7)
        val held = graph(7, requests("POST", "GET"))
        for (query in queries) {
            assertEquals(CypherExecutor(plain).execute(query), CypherExecutor(held).execute(query), query)
            fun across(graph: Graph) =
                CrossGraphCypherExecutor(listOf(CypherGraph("a", graph), CypherGraph("b", graph))).execute(query)
            assertEquals(across(plain), across(held), query)
        }
        // The graph holds the one node it held: no record became a node, a label or a property.
        assertEquals(1L, (CypherExecutor(held).execute("MATCH (n) RETURN count(n) AS n").rows.single()["n"] as Number).toLong())
    }

    @Test
    fun `across graphs a record belongs to its graph and its node reference joins that graph's node only`() {
        // The same node id in both graphs, with another value each.
        val graphs = listOf(CypherGraph("a", graph(7, requests("POST"))), CypherGraph("b", graph(8, requests("POST"))))
        val joined =
            CrossGraphCypherExecutor(graphs)
                .execute(
                    "UNWIND $request AS g UNWIND g.records AS r MATCH (n:IntConstant) WHERE n = r.site " +
                        "RETURN g.graphId AS graph, n.graphId AS owner, n.value AS value ORDER BY graph")
        // Two records and two nodes of one id make two joins, not four; each row is attributed to its one graph, as every
        // cross-graph row is.
        assertEquals(
            listOf(
                mapOf("graph" to "a", "owner" to "a", "value" to 7, "\$metadata" to mapOf(RESULT_GRAPH_IDS_KEY to listOf("a"))),
                mapOf("graph" to "b", "owner" to "b", "value" to 8, "\$metadata" to mapOf(RESULT_GRAPH_IDS_KEY to listOf("b")))),
            joined.rows)
    }

    @Test
    fun `two definitions under one identity are refused when read together, and each is read alone`() {
        val a = graph(7, requests("POST"))
        val b = graph(8, inventory(requestFamily("POST").addRoles(role("region", FactType.FACT_TYPE_STRING))))
        val conflict = assertFailsWith<CypherException> { states(request, "a" to a, "b" to b) }
        assertTrue("Conflicting fact definitions for acme.http:request@1" in conflict.message!!, conflict.message)
        assertEquals(listOf(listOf("b", "UNKNOWN", 1L)), states(request, "b" to b))
        // A graph that does not hold the definition has no definition to conflict with.
        assertEquals(listOf(listOf("b", "UNKNOWN", 1L), listOf("c", "ABSENT", 0L)), states(request, "b" to b, "c" to graph(9)))
        // Another definition read across the same graphs is not affected by the conflict.
        val enums = states("facts('graphite', 'enum-declaration', 1)", "a" to a, "b" to b)
        assertEquals(listOf(listOf("a", "UNKNOWN", 2L), listOf("b", "UNKNOWN", 2L)), enums)
    }

    @Test
    fun `the call takes an identity, an inventory that does not hold is an error, and no graph means no such function`() {
        val executor = CypherExecutor(graph(7))
        // A float is no version, whole or not: 1.5 is not read as 1, and 1.0 is not an integer.
        val shapes = listOf("facts('a', 'b')", "facts('a', 1, 1)", "facts(1, 'b', 1)", "facts('a', 'b', 'c')", "facts('a', 'b', 1.5)")
        for (call in shapes + "facts('a', 'b', 1.0)" + "facts('a', 'b', 1, 2)") {
            val error = assertFailsWith<CypherException>(call) { executor.execute("RETURN $call AS f") }
            assertTrue("facts() expects namespace, name and a positive integer version" in error.message!!, error.message)
        }
        for (version in listOf("0", "-1", "4294967296")) {
            val error = assertFailsWith<CypherException>(version) { executor.execute("RETURN facts('a', 'b', $version) AS f") }
            assertTrue("facts() expects a positive 32-bit version" in error.message!!, error.message)
        }
        // A record that refers to a node the graph does not hold: an error, never an empty answer.
        val elsewhere = record(0 to value { nodeValue = 9 }, 1 to value { stringValue = "x" })
        val broken = inventory(requestFamily("POST").setRecords(0, elsewhere))
        assertFailsWith<FactInventoryException> { CypherExecutor(graph(7, broken)).execute("RETURN $request AS f") }
        assertFailsWith<CypherException> {
            ExpressionEvaluator().evaluate(CypherExpr.FunctionCall("facts", emptyList()), emptyMap())
        }
    }

    @Test
    fun `the version is the contract's unsigned 32-bit number, up to its largest value`() {
        fun versioned(version: Int) = requestFamily("POST").setIdentity(identity("acme.http", "request", version))
        // 4294967295 and 2147483648 are versions; the binding holds them as -1 and Int.MIN_VALUE.
        for ((text, bits) in listOf("4294967295" to -1, "2147483648" to Int.MIN_VALUE, "2147483647" to Int.MAX_VALUE)) {
            val held = graph(7, inventory(versioned(bits)))
            assertEquals(listOf(listOf("g", "UNKNOWN", 1L)), states("facts('acme.http', 'request', $text)", "g" to held), text)
            // Another version of the same name is another definition.
            assertEquals(listOf(listOf("g", "ABSENT", 0L)), states(request, "g" to held), text)
        }
        // A conflict names the version as the number it is.
        val a = graph(7, inventory(versioned(-1)))
        val b = graph(8, inventory(versioned(-1).addRoles(role("region", FactType.FACT_TYPE_STRING))))
        val conflict =
            assertFailsWith<CypherException> { states("facts('acme.http', 'request', 4294967295)", "a" to a, "b" to b) }
        assertTrue("acme.http:request@4294967295" in conflict.message!!, conflict.message)
        // Small integers of any width the engine holds are integers.
        val rows = FactRows(listOf(CypherGraph("a", a)), qualified = false)
        for (version in listOf<Number>(1, 1.toShort(), 1.toByte())) {
            assertEquals("ABSENT", rows.select(listOf("x", "y", version), null).single()["coverage"])
        }
    }

    /**
     * `acme.http:request@1` depending on `probe:link@1`, which depends on `probe:dependency@1` and, with [cycle], back on
     * the request; [dependencyRole] names the one role of `probe:dependency@1`.
     */
    private fun chained(dependencyRole: String, cycle: Boolean = false, reversed: Boolean = false): ByteArray {
        val request = identity("acme.http", "request")
        val link = identity("probe", "link")
        val dependency = identity("probe", "dependency")
        fun family(id: FactIdentity, roleName: String, vararg dependencies: FactIdentity) =
            FactFamily.newBuilder()
                .setIdentity(id)
                .addRoles(role(roleName, FactType.FACT_TYPE_STRING))
                .addAllDependencies(dependencies.toList())
        val linkDependencies = listOfNotNull(dependency, request.takeIf { cycle }, identity("graphite", "enum-declaration"))
        return inventory(
            family(request, "verb", link).addRecords(record(0 to value { stringValue = "POST" })),
            family(link, "to", *(if (reversed) linkDependencies.reversed() else linkDependencies).toTypedArray()),
            family(dependency, dependencyRole))
    }

    @Test
    fun `a definition the request depends on at any distance must be one definition across the graphs read together`() {
        fun read(vararg inventories: ByteArray): Long {
            val graphs = inventories.mapIndexed { at, inventory -> "g$at" to graph(7, inventory) }
            return states(request, *graphs.toTypedArray()).sumOf { it[2] as Long }
        }
        // The same chain twice; the order in which a family lists its dependencies is not part of its definition, and a
        // dependency cycle through the request ends.
        assertEquals(2L, read(chained("key"), chained("key")))
        assertEquals(2L, read(chained("key"), chained("key", reversed = true)))
        assertEquals(2L, read(chained("key", cycle = true), chained("key", cycle = true)))
        // The requested definition is identical in both; the definition two steps away is not.
        val conflict = assertFailsWith<CypherException> { read(chained("key"), chained("other")) }
        assertTrue("Conflicting fact definitions for probe:dependency@1" in conflict.message!!, conflict.message)
        // Another set of dependencies is another definition of the family that names it.
        val widened = assertFailsWith<CypherException> { read(chained("key"), chained("key", cycle = true)) }
        assertTrue("Conflicting fact definitions for probe:link@1" in widened.message!!, widened.message)
        // Each graph is read alone, and a definition that depends on neither is read across both.
        assertEquals(1L, read(chained("other")))
        val enums = states("facts('graphite', 'enum-declaration', 1)", "a" to graph(7, chained("key")), "b" to graph(8, chained("other")))
        assertEquals(listOf(2L, 2L), enums.map { it[2] })
    }

    @Test
    fun `every value keeps its type, and the inventory of a graph is decoded once for a pipeline`() {
        val list = FactList.newBuilder().addValues(value { int32Value = 3 }).addValues(nullValue)
        val map = FactMap.newBuilder().addEntries(FactEntry.newBuilder().setName("slot").setValue(value { int64Value = 9007199254740993L }))
        val values =
            listOf(
                value { boolValue = true },
                value { float32Value = 1.5f },
                value { float64Value = 2.5 },
                value { enumRefValue = FactEnumRef.newBuilder().setEnumClass("shop.Kind").setEnumName("A").build() },
                value { nodeValue = 1 },
                value { listValue = list.build() },
                value { mapValue = map.build() })
        val family =
            FactFamily.newBuilder()
                .setIdentity(identity("acme", "values", 2))
                .setCoverage(FactCoverage.FACT_COVERAGE_COMPLETE)
                .addRoles(role("all", FactType.FACT_TYPE_VALUE) { isRepeated = true; isOrdered = true })
                .addRecords(record(0 to value { listValue = FactList.newBuilder().addAllValues(values).build() }))
        val source = CypherGraph("g", graph(7, inventory(family)))
        var checks = 0
        val rows = FactRows(listOf(source), qualified = true)
        val all = rows.select(listOf("acme", "values", 2L), { checks++ }).single()
        assertEquals(listOf("graphId", "coverage", "records"), all.keys.toList())
        assertEquals("g", all["graphId"])
        assertEquals("COMPLETE", all["coverage"])
        assertEquals(
            listOf(
                true,
                1.5f,
                2.5,
                mapOf("enumClass" to "shop.Kind", "enumName" to "A"),
                QualifiedNode("g", source.graph, source.graph.node(NodeId(1))!!),
                listOf(3L, null),
                mapOf("slot" to 9007199254740993L)),
            ((all["records"] as List<*>).single() as Map<*, *>)["all"])
        // The graph, the record and every value were charged to the caller's check.
        assertTrue(checks >= 11, "$checks")
        // In one graph a node reference is the node itself, as every node value of such a query is.
        val single = FactRows(listOf(source), qualified = false).select(listOf("acme", "values", 2), null).single()
        assertEquals(source.graph.node(NodeId(1)), (((single["records"] as List<*>).single() as Map<*, *>)["all"] as List<*>)[4])
        // The same pipeline answers a second call from what it decoded.
        assertEquals(all, rows.select(listOf("acme", "values", 2), null).single())
    }
}
