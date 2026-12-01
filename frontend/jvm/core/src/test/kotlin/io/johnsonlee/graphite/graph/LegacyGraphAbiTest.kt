package io.johnsonlee.graphite.graph

import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.LocalDefinition
import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.TypeDescriptor
import preservation.abi.LegacyDefaults
import preservation.abi.LegacyDefinitions
import preservation.abi.OldClientGraph
import preservation.abi.OldDefaultCalls
import preservation.abi.oldFreshGraph
import java.util.concurrent.CancellationException
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertSame
import kotlin.test.assertTrue

class LegacyGraphAbiTest {
    private val method = MethodDescriptor(
        TypeDescriptor("example.Owner"), "read", listOf(TypeDescriptor("int")), TypeDescriptor("long")
    )

    private fun source() = DefaultGraph.Builder().apply {
        addNode(IntConstant(NodeId(0), 17))
        addMethod(method)
        addEnumValues("example.Mode", "ON", listOf(17))
    }.build()

    @Test
    fun frozenOldClientStillLinksAndInheritsTheNewAbsentPreservationCapability() {
        val old = oldFreshGraph()
        assertEquals(17, (old.node(NodeId(0)) as IntConstant).value)
        assertNull(old.preservation())
        // These three invokestatic calls are unchanged pre-capability bytecode.
        OldDefaultCalls.verify(old)
        // This symbol did not exist in that contract; it is explicitly a CURRENT Java ABI call.
        assertNull(CurrentPreservationCaller.defaultPreservation(old))
    }

    @Test
    fun oldDelegationKeepsExistingAnswersAndNewDelegationForwardsTheNewCapability() {
        val backing = source()
        val token = object : GraphPreservation {
            override fun preservedGraph(view: Graph): Graph = backing
        }
        val retained = object : Graph by backing {
            override fun preservation(): GraphPreservation = token
        }
        val old = OldClientGraph(retained)
        assertEquals(17, (old.node(NodeId(0)) as IntConstant).value)
        assertEquals(listOf(17), old.enumValues("example.Mode", "ON"))
        assertEquals(listOf(method), old.methods(MethodPattern()).toList())
        assertSame(retained.resources, old.resources)
        assertNull(old.preservation(), "An already compiled delegating wrapper cannot forward a method it never had")
        val current = object : Graph by retained {}
        assertSame(token, current.preservation())
        assertSame(backing, retained.preservation().preservedGraph(old), "Explicit migration keeps the original source")
    }

    @Test
    fun oldOptionalIndexesStayUnknownWhileRequiredTraversalRemainsUsable() {
        val old: Graph = LegacyDefaults(source())
        assertNull(old.nodeCount(IntConstant::class.java))
        assertEquals(listOf(17), old.nodes(IntConstant::class.java).map { it.value }.toList())
        assertNull(old.edgeCount())
        assertEquals(emptyList(), old.outgoing(NodeId(0)).toList())
        assertNull(old.methodCount())
        assertNull(old.methodSlice(MethodPattern(), 1))
        assertEquals(listOf(method), old.methods(MethodPattern()).toList())
        assertNull(old.memberAnnotationIndex())
        assertNull(old.classOverview(10))
        assertNull(old.analysisCompleteness(), "Missing old evidence must not become a claim of completeness")
        assertSame(DeclaredTypeTable.EMPTY, old.declaredTypes())
        assertNull(old.declaredTypeBinding())
    }

    @Test
    fun oldAbsentMetadataDoesNotInventOriginsIdentitiesOrRecordedWrites() {
        val old: Graph = LegacyDefaults(source())
        assertNull(old.classOrigin("example.Owner"))
        assertEquals(emptyMap(), old.classOrigins())
        assertNull(old.syntheticIdentity("example.Owner.read(int)"))
        assertEquals(emptyMap(), old.syntheticIdentities())
        assertEquals(emptyMap(), old.artifactDependencies())
        assertEquals(emptySet(), old.typeHierarchyTypes())
        assertEquals(emptyMap(), old.localDefinitions())
        assertEquals(emptyList(), old.localDefinitionsFor(NodeId(7)))
        val writes = listOf(LocalDefinition(1, NodeId(7), NodeId(0)), LocalDefinition(2, NodeId(7), null))
        val withWrites = LegacyDefinitions(source(), mapOf(NodeId(7) to writes))
        assertEquals(writes, withWrites.localDefinitionsFor(NodeId(7)),
            "Old default must dispatch to the override and retain killed writes")
        assertEquals(emptyList(), withWrites.localDefinitionsFor(NodeId(8)))
    }

    @Test
    fun oldDefaultMethodScanUsesFullIdentityAndDoesNotSwallowCancellation() {
        val old: Graph = LegacyDefaults(source())
        assertTrue(old.hasMethod(method))
        assertFalse(old.hasMethod(method.copy(returnType = TypeDescriptor("int"))))
        assertFalse(old.hasMethod(method.copy(parameterTypes = emptyList())))
        val stop = CancellationException("legacy source cancelled")
        val cancelled = object : Graph by source() {
            override fun methods(pattern: MethodPattern): Sequence<MethodDescriptor> = sequence { throw stop }
        }
        assertSame(stop, assertFailsWith<CancellationException> { LegacyDefaults(cancelled).hasMethod(method) })
    }
}
