package io.johnsonlee.graphite.cypher

import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.core.TypeDescriptor
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.ir.FactInventoryException
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNull
import kotlin.test.assertTrue

/**
 * `graphite:method-declaration@1` (`backend/storage/schema/fact-definitions.txt`) is defined once and read by a pattern.
 * The pattern enumerates every declaration the graph holds, called or not, each a row of its own with the definition's
 * projected properties in the stated order; and asking `facts()` for the definition says it is unavailable that way, which
 * is not the `ABSENT` an identity nothing defines gets. The Rust engine's test of the same name holds it to the same.
 */
class MethodDeclarationDefinitionTest {
    private val owner = TypeDescriptor("oracle.Declarations")
    private val unit = TypeDescriptor("void")

    /** The six declarations of the javac oracle: two array ranks, a bridge beside its override, one nothing calls. */
    private val declarations =
        listOf(
            MethodDescriptor(owner, "<init>", emptyList(), unit),
            MethodDescriptor(owner, "get", emptyList(), TypeDescriptor("java.lang.Object")),
            MethodDescriptor(owner, "get", emptyList(), TypeDescriptor("java.lang.String")),
            MethodDescriptor(owner, "radixSort", listOf(TypeDescriptor("byte[]")), unit),
            MethodDescriptor(owner, "radixSort", listOf(TypeDescriptor("byte[][]")), unit),
            MethodDescriptor(owner, "unused", emptyList(), unit))

    private fun graph(): Graph = DefaultGraph.Builder().also { builder -> declarations.forEach(builder::addMethod) }.build()

    private val own = listOf("signature", "class", "name", "parameter_types", "return_type")

    @Test
    fun `a pattern enumerates every declaration with the definition's projected properties in order`() {
        val executor = CypherExecutor(graph())
        // The graph holds no call site at all: a declaration is listed for itself.
        assertEquals(0L, (executor.execute("MATCH (c:CallSite) RETURN count(c) AS n").rows.single()["n"] as Number).toLong())
        val rows = executor.execute("MATCH (m:Method) RETURN elementId(m) AS id, keys(m) AS keys, m AS m ORDER BY id").rows
        assertEquals(
            listOf(
                "Method:oracle.Declarations.<init>()V",
                "Method:oracle.Declarations.get()Ljava/lang/Object;",
                "Method:oracle.Declarations.get()Ljava/lang/String;",
                "Method:oracle.Declarations.radixSort([B)V",
                "Method:oracle.Declarations.radixSort([[B)V",
                "Method:oracle.Declarations.unused()V"),
            rows.map { it["id"] })
        // Without a declared-type table a declaration lists its own five, as the generated names state them.
        assertEquals(own, METHOD_RECORD_PROPERTIES)
        for (row in rows) {
            assertEquals(own, row["keys"])
            assertEquals(own, (row["m"] as Map<*, *>).keys.toList())
        }
        val sorted = rows[4]["m"] as Map<*, *>
        assertEquals("oracle.Declarations.radixSort(byte[][])", sorted["signature"])
        assertEquals(listOf("byte[][]"), sorted["parameter_types"])
        assertEquals("void", sorted["return_type"])
        // A read by name answers the same values, and a name the declaration does not have is null.
        val read =
            executor
                .execute(
                    "MATCH (m:Method) WHERE m.name = 'get' " +
                        "RETURN m.class AS c, m.return_type AS r, m.descriptor AS d, m.generic_return_type AS g ORDER BY r")
                .rows
        assertEquals(listOf("java.lang.Object", "java.lang.String"), read.map { it["r"] })
        assertTrue(read.all { it["c"] == "oracle.Declarations" && it["d"] == null && it["g"] == null })
        // The two lists are the one statement of the projection, the declaration's own first.
        assertEquals(
            listOf("generic_return_type", "generic_parameter_types", "return_type_info", "parameter_type_info", "type_parameters"),
            METHOD_DECLARED_PROPERTIES)
        assertEquals(METHOD_DECLARED_PROPERTIES, DeclaredTypeProperties.methodPropertyNames)
        assertNull(methodRecordProperty(declarations[0], "descriptor"))
    }

    @Test
    fun `the definition is unavailable through facts and says so, in one graph and across graphs`() {
        val unavailable =
            "graphite:method-declaration@1 is not available through facts(): its records are read one at a time by a pattern " +
                "(MATCH (m:Method))"
        val call = "UNWIND facts('graphite', 'method-declaration', 1) AS g RETURN g"
        val one = CypherExecutor(graph())
        assertEquals(unavailable, assertFailsWith<FactInventoryException> { one.execute(call) }.message)
        val two = CrossGraphCypherExecutor(listOf(CypherGraph("a", graph()), CypherGraph("b", graph())))
        assertEquals(unavailable, assertFailsWith<FactInventoryException> { two.execute(call) }.message)
        // Another version, and a name nothing defines, are identities the graph does not hold.
        for (identity in listOf("'graphite', 'method-declaration', 2", "'graphite', 'method-declarations', 1")) {
            val state = one.execute("UNWIND facts($identity) AS g RETURN g.coverage AS coverage, size(g.records) AS n").rows.single()
            assertEquals("ABSENT", state["coverage"])
        }
    }
}
