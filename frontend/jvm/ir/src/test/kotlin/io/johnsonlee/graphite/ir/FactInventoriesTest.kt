package io.johnsonlee.graphite.ir

import com.google.protobuf.UnknownFieldSet
import io.johnsonlee.graphite.core.EnumValueReference
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.graph.AnalysisCompleteness
import io.johnsonlee.graphite.graph.AnalysisStatus
import io.johnsonlee.graphite.graph.ArtifactEvidence
import io.johnsonlee.graphite.graph.ArtifactRole
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.graph.MethodEvidence
import io.johnsonlee.graphite.input.AnalysisIdentity
import io.johnsonlee.graphite.graph.FactInventorySource
import io.johnsonlee.graphite.graph.FullGraphBuilder
import io.johnsonlee.graphite.graph.Graph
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
import io.johnsonlee.graphite.ir.v1.FactRole
import io.johnsonlee.graphite.ir.v1.FactType
import io.johnsonlee.graphite.ir.v1.FactValue
import java.io.ByteArrayInputStream
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNull
import kotlin.test.assertTrue

/**
 * The fact inventory of `ir/graphite_facts.proto` through the importer: a definition no code here knows is read, checked,
 * carried and enumerated beside the enum declarations the graph already holds; and everything the contract calls an error is
 * one, each mutation of a valid inventory on its own.
 */
class FactInventoriesTest {
    private fun int32(v: Int) = FactValue.newBuilder().setInt32Value(v).build()

    private fun int64(v: Long) = FactValue.newBuilder().setInt64Value(v).build()

    private fun string(v: String) = FactValue.newBuilder().setStringValue(v).build()

    private fun node(id: Int) = FactValue.newBuilder().setNodeValue(id).build()

    private val nullValue = FactValue.newBuilder().setNullValue(FactNull.FACT_NULL).build()

    private fun list(vararg values: FactValue) =
        FactValue.newBuilder().setListValue(FactList.newBuilder().addAllValues(values.toList())).build()

    private fun map(vararg entries: Pair<String, FactValue>): FactValue {
        val named = entries.map { (name, value) -> FactEntry.newBuilder().setName(name).setValue(value).build() }
        return FactValue.newBuilder().setMapValue(FactMap.newBuilder().addAllEntries(named)).build()
    }

    private fun role(name: String, type: FactType, build: FactRole.Builder.() -> Unit = {}) =
        FactRole.newBuilder().setName(name).setType(type).apply(build).build()

    private fun record(vararg fields: Pair<Int, FactValue>): FactRecord {
        val filled = fields.map { (role, value) -> FactField.newBuilder().setRole(role).setValue(value).build() }
        return FactRecord.newBuilder().addAllFields(filled).build()
    }

    private val identity = FactIdentity.newBuilder().setNamespace("acme.http").setName("request").setVersion(1).build()

    /** A definition nothing in this build knows, with every shape the contract has. Node ids are the stream's (from 0). */
    private fun requests(): FactFamily =
        FactFamily.newBuilder()
            .setIdentity(identity)
            .addDependencies(FactInventories.ENUM_DECLARATION)
            .addRoles(role("call_site", FactType.FACT_TYPE_NODE) { isRequired = true; isKey = true })
            .addRoles(role("verb", FactType.FACT_TYPE_STRING) { isRequired = true })
            .addRoles(role("status", FactType.FACT_TYPE_INT32))
            .addRoles(role("bytes_sent", FactType.FACT_TYPE_INT64))
            .addRoles(role("retries", FactType.FACT_TYPE_INT32) { isRepeated = true; isOrdered = true })
            .addRoles(role("bindings", FactType.FACT_TYPE_VALUE) { isRepeated = true; isOrdered = true })
            .addRecords(
                record(
                    0 to node(0),
                    1 to string("POST"),
                    2 to int32(201),
                    3 to int64(5_000_000_000L),
                    // Ordered, a duplicate kept.
                    4 to list(int32(3), int32(3), int32(1)),
                    // Two slots naming one value.
                    5 to list(map("slot" to int32(0), "value" to node(1)), map("slot" to int32(1), "value" to node(1)))))
            // status is present and null, bytes_sent is missing, retries is present and empty.
            .addRecords(record(0 to node(1), 1 to string("GET"), 2 to nullValue, 4 to list()))
            .build()

    private fun inventory(vararg families: FactFamily) =
        FactInventory.newBuilder().setContractVersion(FACT_CONTRACT_VERSION).addAllFamilies(families.toList()).build()

    private fun stream(version: Int, facts: FactInventory?): ByteArray =
        IrStream().header(version = version)
            .node(0) { setIntConstant(io.johnsonlee.graphite.ir.v1.IntConstant.newBuilder().setValue(7)) }
            .node(1) { setIntConstant(io.johnsonlee.graphite.ir.v1.IntConstant.newBuilder().setValue(8)) }
            .apply { if (facts != null) chunk(Chunk.newBuilder().setFacts(facts).build()) }
            .bytes()

    private fun read(bytes: ByteArray, builder: FullGraphBuilder = DefaultGraph.Builder()) =
        IrReader(builder).read(ByteArrayInputStream(bytes)).first

    private fun refused(facts: FactInventory): String =
        assertFailsWith<IrFormatException> { read(stream(IR_EXTENDED_SCHEMA_VERSION, facts)) }.message!!

    /** The valid family with one thing changed is refused with a message that says [why]. */
    private fun refused(why: String, change: FactFamily.Builder.() -> Unit) {
        val message = refused(inventory(requests().toBuilder().apply(change).build()))
        assertTrue(why in message, message)
    }

    @Test
    fun `an unseen definition is imported, carried with graph node ids and enumerated beside the enum declarations`() {
        val graph = read(stream(IR_EXTENDED_SCHEMA_VERSION, inventory(requests())))
        val families = FactInventories.families(graph)
        // The definitions the graph's metadata provides, then what the graph stores.
        // This stream lacks both completeness evidence and a producer statement.
        val expectedDerived =
            DERIVED_IDENTITIES - ANALYSIS_ARTIFACT_IDENTITY - CLASS_ANALYSIS_GAP_IDENTITY - METHOD_BODY_GAP_IDENTITY
        assertEquals(expectedDerived.toList() + identity, families.map { it.identity })
        assertEquals(FactInventories.ENUM_DECLARATION, families.first().identity)
        val stored = families.last()
        assertEquals(FactCoverage.FACT_COVERAGE_UNKNOWN, stored.coverage)
        // A node reference names a node of the graph: the stream's 0 is the graph's 1.
        assertEquals(IntConstant(NodeId(1), 7), graph.node(NodeId(stored.getRecords(0).getFields(0).value.nodeValue)))
        val rows = FactInventories.rows(stored, "shop")
        assertEquals(
            mapOf(
                "call_site" to mapOf("graphId" to "shop", "id" to 1),
                "verb" to "POST",
                "status" to 201,
                "bytes_sent" to 5_000_000_000L,
                "retries" to listOf(3, 3, 1),
                "bindings" to
                    listOf(
                        mapOf("slot" to 0, "value" to mapOf("graphId" to "shop", "id" to 2)),
                        mapOf("slot" to 1, "value" to mapOf("graphId" to "shop", "id" to 2)))),
            rows[0])
        // Present and null, missing, present and empty are three different rows.
        assertEquals(setOf("call_site", "verb", "status", "retries"), rows[1].keys)
        assertNull(rows[1].getValue("status"))
        assertEquals(emptyList<Any?>(), rows[1]["retries"])
        // 32 and 64 bits stay what they were.
        assertTrue(rows[0]["status"] is Int && rows[0]["bytes_sent"] is Long)
        // The graph's bytes cannot be changed through what it hands out.
        val source = graph as FactInventorySource
        source.factInventory()!!.fill(0)
        assertContentEquals(source.factInventory(), source.factInventory())
        assertEquals(identity, FactInventory.parseFrom(source.factInventory()).getFamilies(0).identity)
    }

    @Test
    fun `a family may hold no record, and says nothing by that unless its producer claims coverage`() {
        val empty = requests().toBuilder().clearRecords().build()
        fun coverage(family: FactFamily) = FactInventories.storedFamilies(read(stream(2, inventory(family)))).single().coverage
        assertEquals(FactCoverage.FACT_COVERAGE_UNKNOWN, coverage(empty))
        val complete = empty.toBuilder().setCoverage(FactCoverage.FACT_COVERAGE_COMPLETE).build()
        assertEquals(FactCoverage.FACT_COVERAGE_COMPLETE, coverage(complete))
    }

    @Test
    fun `class origins and artifact dependencies are families from the metadata that holds them, strings as stored`() {
        val graph =
            DefaultGraph.Builder()
                .addClassOrigin("shop.Zebra", "BOOT-INF/lib/zoo-1.0.jar")
                .addClassOrigin("shop.Cart", "BOOT-INF/classes")
                .addArtifactDependency("classes", "zoo-1.0", 2)
                .addArtifactDependency("classes", "zoo-1.0", 3)
                .addArtifactDependency("classes", "ant", 1)
                .build()
        val origins = FactInventories.derivedFamily(graph, FactInventories.CLASS_ORIGIN)!!
        assertEquals(listOf("class" to true, "origin" to false), origins.rolesList.map { it.name to it.isKey })
        assertEquals(FactCoverage.FACT_COVERAGE_UNKNOWN, origins.coverage)
        // In class order, with the origin as the producer wrote it: no version, service or environment is read out of it.
        assertEquals(
            listOf(
                mapOf("class" to "shop.Cart", "origin" to "BOOT-INF/classes"),
                mapOf("class" to "shop.Zebra", "origin" to "BOOT-INF/lib/zoo-1.0.jar")),
            FactInventories.rows(origins, "g"))
        val dependencies = FactInventories.derivedFamily(graph, FactInventories.ARTIFACT_DEPENDENCY)!!
        assertEquals(listOf(true, true, false), dependencies.rolesList.map { it.isKey })
        assertEquals(
            listOf(
                mapOf("from_artifact" to "classes", "to_artifact" to "ant", "weight" to 1),
                mapOf("from_artifact" to "classes", "to_artifact" to "zoo-1.0", "weight" to 5)),
            FactInventories.rows(dependencies, "g"))
        // The dependency keys are the producer's own (here an origin's last segment without `.jar`): no key is an origin.
        val keys = FactInventories.rows(dependencies, "g").flatMap { listOf(it["from_artifact"], it["to_artifact"]) }
        assertTrue(keys.none { key -> FactInventories.rows(origins, "g").any { it["origin"] == key } })
        // Both pass the check every stored family passes, but for being derived; a graph that recorded none holds the
        // definition with no record; and an identity the metadata does not provide is not derived.
        for (family in listOf(origins, dependencies)) {
            FactInventories.check(inventory(family.toBuilder().setIdentity(identity).build())) { false }
            assertTrue("cannot be stored as a family" in refused(inventory(family)))
        }
        // What a derived family will build is known before it is built, for a caller that charges it first.
        assertEquals(origins.recordsCount, FactInventories.derivedRecordCount(graph, FactInventories.CLASS_ORIGIN))
        assertEquals(dependencies.recordsCount, FactInventories.derivedRecordCount(graph, FactInventories.ARTIFACT_DEPENDENCY))
        assertEquals(0, FactInventories.derivedRecordCount(graph, FactInventories.ENUM_DECLARATION))
        assertNull(FactInventories.derivedRecordCount(graph, identity))
        val bare = DefaultGraph.Builder().build()
        assertEquals(0, FactInventories.derivedFamily(bare, FactInventories.CLASS_ORIGIN)!!.recordsCount)
        assertEquals(0, FactInventories.derivedFamily(bare, FactInventories.ARTIFACT_DEPENDENCY)!!.recordsCount)
        assertEquals(FactInventories.ENUM_DECLARATION, FactInventories.derivedFamily(bare, FactInventories.ENUM_DECLARATION)!!.identity)
        assertNull(FactInventories.derivedFamily(bare, identity))
        // A stored family may depend on any of them.
        val dependent = requests().toBuilder().addDependencies(FactInventories.CLASS_ORIGIN).build()
        FactInventories.check(inventory(dependent)) { true }
    }

    @Test
    fun `the enum declarations are a family of the same contract, keyed by class and case, from the metadata that holds them`() {
        val arguments = listOf(1, 2L, 1.5f, 2.5, true, "x", null, EnumValueReference("shop.Kind", "A"), listOf(3))
        val graph =
            DefaultGraph.Builder()
                .addEnumValues("shop.Method", "card", emptyList())
                .addEnumValues("shop.Method", "applePay", arguments)
                .build()
        val family = FactInventories.families(graph).first()
        assertEquals(FactInventories.ENUM_DECLARATION, family.identity)
        assertEquals(listOf(true, true, false), family.rolesList.map { it.isKey })
        assertEquals(FactCoverage.FACT_COVERAGE_UNKNOWN, family.coverage)
        val rows = FactInventories.rows(family, "g")
        assertEquals(listOf("applePay", "card"), rows.map { it["name"] })
        assertEquals(listOf(1, 2L, 1.5f, 2.5, true, "x", null, EnumValueReference("shop.Kind", "A"), listOf(3)), rows[0]["values"])
        // No arguments is an empty list, present.
        assertEquals(emptyList<Any?>(), rows[1].getValue("values"))
        // The family is the contract's own: it passes the check every stored family passes, but for being the derived one.
        val renamed = family.toBuilder().setIdentity(identity).build()
        FactInventories.check(inventory(renamed)) { false }
        // An argument the contract has no form for is an error, not its text.
        val odd = DefaultGraph.Builder().addEnumValues("shop.Method", "odd", listOf(Any())).build()
        assertFailsWith<FactInventoryException> { FactInventories.enumDeclarations(odd) }
    }

    @Test
    fun `an inventory needs version 2 and a builder that can keep it, and version 2 needs no inventory`() {
        val v1 = assertFailsWith<IrFormatException> { read(stream(1, inventory(requests()))) }.message!!
        assertTrue("a fact inventory: these require schema version 2" in v1, v1)
        // A version-2 stream is read as what it holds: nothing version 2 added, or a class literal alone, and no
        // inventory either way. A builder written before inventories existed reads both.
        val known =
            IrStream().header(version = 2)
                .node(0) { setClassConstant(io.johnsonlee.graphite.ir.v1.ClassConstant.newBuilder().setValue(0)) }
                .apply { str("Lsample/Payload;") }
                .bytes()
        for (bytes in listOf(stream(2, null), known)) {
            assertNull((read(bytes) as FactInventorySource).factInventory())
            val legacy = object : FullGraphBuilder by DefaultGraph.Builder() {}
            assertNull((read(bytes, legacy) as FactInventorySource).factInventory())
        }
        assertEquals(io.johnsonlee.graphite.core.ClassConstant(NodeId(1), "Lsample/Payload;"), read(known).node(NodeId(1)))
        val twice =
            IrStream().header(version = 2)
                .chunk(Chunk.newBuilder().setFacts(inventory(requests())).build())
                .chunk(Chunk.newBuilder().setFacts(inventory(requests())).build())
                .bytes()
        assertTrue("two fact inventories" in assertFailsWith<IrFormatException> { read(twice) }.message!!)
        // A builder that is not a sink would build the graph without the facts: the inventory is refused when it arrives,
        // and a stream without one goes through the same builder as it always did.
        val plain = object : FullGraphBuilder by DefaultGraph.Builder() {}
        assertTrue("cannot keep" in assertFailsWith<IrFormatException> { read(stream(2, inventory(requests())), plain) }.message!!)
        assertNull((read(stream(1, null), object : FullGraphBuilder by DefaultGraph.Builder() {}) as FactInventorySource).factInventory())
    }

    @Test
    fun `an overwritten oneof arm must not hide unknown wire fields`() {
        fun wire(write: com.google.protobuf.CodedOutputStream.() -> Unit): ByteArray {
            val buffer = java.io.ByteArrayOutputStream()
            val stream = com.google.protobuf.CodedOutputStream.newInstance(buffer)
            stream.write()
            stream.flush()
            return buffer.toByteArray()
        }
        val unknown = UnknownFieldSet.newBuilder().addField(99, UnknownFieldSet.Field.newBuilder().addVarint(1).build()).build()
        val value = wire {
            writeMessage(10, FactList.newBuilder().setUnknownFields(unknown).build())
            writeString(7, "kept")
        }
        val field = wire { writeByteArray(2, value) }
        val record = wire { writeByteArray(1, field) }
        val family = wire {
            writeMessage(1, FactIdentity.newBuilder().setNamespace("sample").setName("event").setVersion(1).build())
            writeMessage(2, FactRole.newBuilder().setName("value").setType(FactType.FACT_TYPE_VALUE).build())
            writeByteArray(5, record)
        }
        val inventory = wire {
            writeUInt32(1, 1)
            writeByteArray(2, family)
        }
        val error = assertFailsWith<FactInventoryException> { FactInventories.parse(inventory) { true } }
        assertTrue("fields" in error.message.orEmpty())

        val chunk = wire { writeByteArray(Chunk.FACTS_FIELD_NUMBER, inventory) }
        val frame = wire {
            writeUInt32NoTag(chunk.size)
            writeRawBytes(chunk)
        }
        val header = IrStream().header(version = 2).chunks.single()
        val stream = wire { writeMessageNoTag(header) } + frame
        val rejected = assertFailsWith<IrFormatException> { read(stream) }
        assertTrue("fields" in rejected.message.orEmpty())
    }

    @Test
    fun `the wire check rejects invalid fields and malformed frames`() {
        val wrongContractVersionType = byteArrayOf(10, 0)
        val invalidWireType = assertFailsWith<FactInventoryException> {
            FactInventories.parse(wrongContractVersionType) { true }
        }
        assertTrue("wire type" in invalidWireType.message.orEmpty())

        val endGroupFrame = byteArrayOf(1, 12)
        val truncatedFrame = byteArrayOf(4, 8, 1)
        val negativeFrameSize = byteArrayOf(-1, -1, -1, -1, 15)
        for (frame in listOf(endGroupFrame, truncatedFrame, negativeFrameSize)) {
            assertFailsWith<IrFormatException> { readFactAwareChunk(frame.inputStream()) }
        }
        assertNull(readFactAwareChunk(byteArrayOf().inputStream()))
    }

    @Test
    fun `the envelope is held to the contract`() {
        // This build reads contract versions 1 and 2; 0 and 3 are the nearest it does not.
        for (unknown in listOf(0, 3)) {
            assertTrue("contract version $unknown" in refused(inventory(requests()).toBuilder().setContractVersion(unknown).build()))
        }
        // An inventory without a record reference reads the same under either version it knows.
        FactInventories.check(inventory(requests()).toBuilder().setContractVersion(FACT_REFERENCE_CONTRACT_VERSION).build()) { true }
        assertTrue("holds no family" in refused(inventory()))
        assertTrue("is given twice" in refused(inventory(requests(), requests())))
        assertFailsWith<FactInventoryException> { FactInventories.parse(byteArrayOf(-1), { true }) }
    }

    @Test
    fun `an interrupted inventory check can be retried`() {
        val expected = inventory(requests())
        val bytes = expected.toByteArray()
        val reader = Thread.currentThread()
        try {
            assertFailsWith<InterruptedException> {
                FactInventories.parse(bytes) {
                    reader.interrupt()
                    true
                }
            }
            assertTrue(reader.isInterrupted)
        } finally {
            Thread.interrupted()
        }
        assertEquals(expected, FactInventories.parse(bytes) { true })
    }

    @Test
    fun `a field the contract does not define is refused wherever it sits, and survives the node shift to be seen`() {
        val unknown = UnknownFieldSet.newBuilder().addField(99, UnknownFieldSet.Field.newBuilder().addVarint(1).build()).build()
        val inList = FactList.newBuilder().addValues(int32(1)).setUnknownFields(unknown).build()
        val inMap = FactMap.newBuilder().addEntries(FactEntry.newBuilder().setName("a").setValue(node(0))).setUnknownFields(unknown).build()
        val carriers =
            listOf<FactFamily.Builder.() -> Unit>(
                { setUnknownFields(unknown) },
                { setIdentity(identity.toBuilder().setUnknownFields(unknown)) },
                { setRoles(0, getRoles(0).toBuilder().setUnknownFields(unknown)) },
                { setRecords(1, getRecords(1).toBuilder().setUnknownFields(unknown)) },
                { setRecords(1, getRecords(1).toBuilder().setFields(0, getRecords(1).getFields(0).toBuilder().setUnknownFields(unknown))) },
                { setRecords(1, record(0 to node(1), 1 to string("GET"), 4 to FactValue.newBuilder().setListValue(inList).build())) },
                { setRecords(1, record(0 to node(1), 1 to string("GET"), 5 to list(FactValue.newBuilder().setMapValue(inMap).build()))) })
        for (carrier in carriers) refused("the fact contract does not define", carrier)
        assertTrue("does not define" in refused(inventory(requests()).toBuilder().setUnknownFields(unknown).build()))
    }

    @Test
    fun `the completeness evidence gives its scope and its recorded exceptions as recorded, and nothing when it is absent`() {
        val scope =
            AnalysisIdentity(
                includePackages = listOf("states.app", "states.dropped"),
                excludePackages = listOf("states.dropped"),
                includeLibraries = true,
                dependencyReachable = 1)
        val methods =
            mapOf(
                "states.app.States.now()J" to MethodEvidence(AnalysisStatus.NATIVE),
                "states.app.Big.run(I)I" to MethodEvidence(AnalysisStatus.ANALYZED_WITHOUT_CONTROL_FLOW),
                "states.app.Broken.run(I)I" to MethodEvidence(AnalysisStatus.RESOLUTION_FAILED, "Stack underrun"))
        val evidence = AnalysisCompleteness(scope, emptyMap(), emptyMap(), methods)
        val graph = DefaultGraph.Builder().setAnalysisCompleteness(evidence).build()
        val recorded = FactInventories.derivedFamily(graph, ANALYSIS_SCOPE_IDENTITY)!!
        // Exactly the recorded fields: the digest the build did not have is no key, the budget it had is.
        assertEquals(
            listOf(
                mapOf(
                    "include_packages" to listOf("states.app", "states.dropped"),
                    "exclude_packages" to listOf("states.dropped"),
                    "include_libraries" to true,
                    "library_filters" to emptyList<String>(),
                    "dependency_artifacts" to emptyList<String>(),
                    "dependency_packages" to emptyList<String>(),
                    "dependency_reachable" to 1,
                    "dependency_roots" to emptyList<String>())),
            FactInventories.rows(recorded, "g"))
        val gaps = FactInventories.derivedFamily(graph, METHOD_ANALYSIS_GAP_IDENTITY)!!
        // Every recorded status under its own name, in identity order; a body read without its control flow is listed
        // as that, not as unread; a message only where the producer left one.
        assertEquals(
            listOf(
                mapOf("method" to "states.app.Big.run(I)I", "status" to "ANALYZED_WITHOUT_CONTROL_FLOW"),
                mapOf("method" to "states.app.Broken.run(I)I", "status" to "RESOLUTION_FAILED", "message" to "Stack underrun"),
                mapOf("method" to "states.app.States.now()J", "status" to "NATIVE")),
            FactInventories.rows(gaps, "g"))
        // The evidence authorizes its own statement and no more: neither family is complete for its being there.
        assertEquals(FactCoverage.FACT_COVERAGE_UNKNOWN, recorded.coverage)
        assertEquals(FactCoverage.FACT_COVERAGE_UNKNOWN, gaps.coverage)
        assertEquals(1, FactInventories.derivedRecordCount(graph, ANALYSIS_SCOPE_IDENTITY))
        assertEquals(3, FactInventories.derivedRecordCount(graph, METHOD_ANALYSIS_GAP_IDENTITY))
        // A build with a platform digest and no budget records the one and not the other.
        val android = AnalysisIdentity(androidPlatformSha256 = "a".repeat(64))
        val platform = DefaultGraph.Builder().setAnalysisCompleteness(evidence.copy(scope = android)).build()
        val keys = FactInventories.rows(FactInventories.derivedFamily(platform, ANALYSIS_SCOPE_IDENTITY)!!, "g").single().keys
        assertTrue("android_platform_sha256" in keys && "dependency_reachable" !in keys, "$keys")
        // Without the evidence the graph holds both definitions and no record of either: unknown, not "no exceptions".
        val bare = DefaultGraph.Builder().build()
        for (identity in listOf(ANALYSIS_SCOPE_IDENTITY, METHOD_ANALYSIS_GAP_IDENTITY)) {
            val family = FactInventories.derivedFamily(bare, identity)!!
            assertEquals(0, family.recordsCount)
            assertEquals(FactCoverage.FACT_COVERAGE_UNKNOWN, family.coverage)
            assertEquals(0, FactInventories.derivedRecordCount(bare, identity))
            assertTrue("cannot be stored as a family" in refused(inventory(requests().toBuilder().setIdentity(identity).build())))
        }
        // An evidence that records no exception is a present scope and an empty list, which is not the same answer.
        val clean = DefaultGraph.Builder().setAnalysisCompleteness(evidence.copy(methods = emptyMap())).build()
        assertEquals(1, FactInventories.derivedFamily(clean, ANALYSIS_SCOPE_IDENTITY)!!.recordsCount)
        assertEquals(0, FactInventories.derivedFamily(clean, METHOD_ANALYSIS_GAP_IDENTITY)!!.recordsCount)
    }

    /**
     * The family the Apple frontend writes (`CallOccurrenceFacts.swift`), spelled out here role for role: one record per
     * call site, the index's USRs and UTF-8 position beside the node. The importer has no code for it and needs none.
     */
    @Test
    fun `the Apple frontend's call occurrences are imported as the definition it writes, absent roles absent`() {
        val family =
            FactFamily.newBuilder()
                .setIdentity(FactIdentity.newBuilder().setNamespace("apple").setName("call-occurrence").setVersion(1))
                .addRoles(role("call_site", FactType.FACT_TYPE_NODE) { isRequired = true; isKey = true })
                .addRoles(role("module", FactType.FACT_TYPE_STRING))
                .addRoles(role("callee_usr", FactType.FACT_TYPE_STRING) { isRequired = true })
                .addRoles(role("caller_usr", FactType.FACT_TYPE_STRING))
                .addRoles(role("file", FactType.FACT_TYPE_STRING))
                // The index's coordinates, 64 bits wide: a value past the 32-bit range is kept, not clamped.
                .addRoles(role("line", FactType.FACT_TYPE_INT64) { isRequired = true })
                .addRoles(role("utf8_column", FactType.FACT_TYPE_INT64) { isRequired = true })
                // A call in a function of a package: everything the index said, the file relative to the package.
                .addRecords(
                    record(
                        0 to node(0),
                        1 to string("OccurrenceProbe"),
                        2 to string("s:15OccurrenceProbe0B0V4readySbSSFZ"),
                        3 to string("s:15OccurrenceProbe0B0V3runSbyFZ"),
                        4 to string("Sources/OccurrenceProbe/Probe.swift"),
                        5 to int64(3),
                        6 to int64(17)))
                // A top-level Objective-C call in a file outside the project: no module, no caller, no portable file, and
                // a column no 32-bit integer holds.
                .addRecords(
                    record(0 to node(1), 2 to string("c:objc(cs)Probe(cm)read:"), 5 to int64(3), 6 to int64(5_000_000_000L)))
                .build()
        val graph = read(stream(IR_EXTENDED_SCHEMA_VERSION, inventory(family)))
        val rows = FactInventories.rows(FactInventories.storedFamilies(graph).single(), "g")
        assertEquals(
            listOf("call_site", "module", "callee_usr", "caller_usr", "file", "line", "utf8_column"), rows[0].keys.toList())
        assertEquals(mapOf("graphId" to "g", "id" to 1), rows[0]["call_site"])
        assertEquals(17L, rows[0]["utf8_column"])
        // What the frontend did not record is not a key, and no value is a path of a machine. Without a file the two
        // numbers are raw index coordinates, kept exactly.
        assertEquals(listOf("call_site", "callee_usr", "line", "utf8_column"), rows[1].keys.toList())
        assertEquals(5_000_000_000L, rows[1]["utf8_column"])
        assertTrue(rows.none { row -> row.values.any { it is String && it.startsWith("/") } })
        // The same stream declared as version 1 is refused: an older importer must not save the graph without the records.
        assertTrue("require schema version 2" in assertFailsWith<IrFormatException> { read(stream(1, inventory(family))) }.message!!)
    }

    @Test
    fun `the synthetic identities are a family from the metadata that holds them, as the accessor answers them`() {
        // U+10000 is two UTF-16 units starting 0xD800, so it sorts before U+FF5E here and must in the Rust reader too.
        val identities =
            mapOf(
                "shop.Cart.lambda\$run\$0(int)" to "000102030405060708090a0b0c0d0e0f",
                "shop.～" to "abababababababababababababababab",
                "shop.𐀀" to "000102030405060708090a0b0c0d0e0f")
        val builder = DefaultGraph.Builder()
        for ((member, identity) in identities) builder.addSyntheticIdentity(member, identity)
        val graph = builder.build()
        val family = FactInventories.derivedFamily(graph, SYNTHETIC_IDENTITY_IDENTITY)!!
        assertEquals(
            listOf(
                mapOf("member" to "shop.Cart.lambda\$run\$0(int)", "identity" to "000102030405060708090a0b0c0d0e0f"),
                mapOf("member" to "shop.𐀀", "identity" to "000102030405060708090a0b0c0d0e0f"),
                mapOf("member" to "shop.～", "identity" to "abababababababababababababababab")),
            FactInventories.rows(family, "g"))
        // Each record is what the accessor answers for that member, and the count is the accessor's.
        for (row in FactInventories.rows(family, "g")) assertEquals(graph.syntheticIdentity(row["member"] as String), row["identity"])
        assertEquals(3, FactInventories.derivedRecordCount(graph, SYNTHETIC_IDENTITY_IDENTITY))
        assertEquals(FactCoverage.FACT_COVERAGE_UNKNOWN, family.coverage)
        // A graph whose producer fingerprinted nothing holds the definition and no record.
        val bare = DefaultGraph.Builder().build()
        assertEquals(0, FactInventories.derivedFamily(bare, SYNTHETIC_IDENTITY_IDENTITY)!!.recordsCount)
        assertEquals(0, FactInventories.derivedRecordCount(bare, SYNTHETIC_IDENTITY_IDENTITY))
        assertTrue(
            "cannot be stored as a family" in refused(inventory(requests().toBuilder().setIdentity(SYNTHETIC_IDENTITY_IDENTITY).build())))
    }

    @Test
    fun `the recorded artifacts are listed with their role and multi-release observation`() {
        // The Rust reader's test of the same name (`facts_tests.rs`) holds its reader to the same. Recorded out of name
        // order; two graphs can record `shard-00.jar` with another flag each, so the name is a graph's own.
        val recorded =
            linkedMapOf(
                "shard-00.jar" to ArtifactEvidence(ArtifactRole.APPLICATION, multiRelease = true),
                "BOOT-INF/classes/" to ArtifactEvidence(ArtifactRole.APPLICATION),
                "android.jar" to ArtifactEvidence(ArtifactRole.PLATFORM),
                "BOOT-INF/lib/slf4j-api-2.0.16.jar" to ArtifactEvidence(ArtifactRole.LIBRARY, multiRelease = true))
        val evidence = AnalysisCompleteness(AnalysisIdentity(), recorded, emptyMap(), emptyMap())
        val graph = DefaultGraph.Builder().setAnalysisCompleteness(evidence).build()
        val family = FactInventories.derivedFamily(graph, ANALYSIS_ARTIFACT_IDENTITY)!!
        assertEquals(
            listOf(
                mapOf("artifact" to "BOOT-INF/classes/", "role" to "APPLICATION", "multi_release" to false),
                mapOf("artifact" to "BOOT-INF/lib/slf4j-api-2.0.16.jar", "role" to "LIBRARY", "multi_release" to true),
                mapOf("artifact" to "android.jar", "role" to "PLATFORM", "multi_release" to false),
                mapOf("artifact" to "shard-00.jar", "role" to "APPLICATION", "multi_release" to true)),
            FactInventories.rows(family, "g"))
        // Unknown coverage: the evidence lists what the build loaded, not what the input held.
        assertEquals(FactCoverage.FACT_COVERAGE_UNKNOWN, family.coverage)
        assertEquals(emptyList(), family.dependenciesList)
        assertEquals(
            listOf(
                listOf("artifact", FactType.FACT_TYPE_STRING, true, true),
                listOf("role", FactType.FACT_TYPE_STRING, false, true),
                listOf("multi_release", FactType.FACT_TYPE_BOOL, false, true)),
            family.rolesList.map { listOf(it.name, it.type, it.isKey, it.isRequired) })
        assertEquals(recorded.size, FactInventories.derivedRecordCount(graph, ANALYSIS_ARTIFACT_IDENTITY))
        // The same name with the other observation is another graph's record, read as recorded.
        val unflagged = evidence.copy(artifacts = mapOf("shard-00.jar" to ArtifactEvidence(ArtifactRole.APPLICATION)))
        val other = DefaultGraph.Builder().setAnalysisCompleteness(unflagged).build()
        assertEquals(
            listOf(mapOf("artifact" to "shard-00.jar", "role" to "APPLICATION", "multi_release" to false)),
            FactInventories.rows(FactInventories.derivedFamily(other, ANALYSIS_ARTIFACT_IDENTITY)!!, "g"))
        // Evidence that lists no artifact holds the definition with no record, under unknown coverage: it does not say
        // the input had no artifact. A graph without evidence does not hold the definition at all. Two answers.
        val listless = DefaultGraph.Builder().setAnalysisCompleteness(evidence.copy(artifacts = emptyMap())).build()
        val none = FactInventories.derivedFamily(listless, ANALYSIS_ARTIFACT_IDENTITY)!!
        assertEquals(0, none.recordsCount)
        assertEquals(FactCoverage.FACT_COVERAGE_UNKNOWN, none.coverage)
        assertEquals(0, FactInventories.derivedRecordCount(listless, ANALYSIS_ARTIFACT_IDENTITY))
        val bare = DefaultGraph.Builder().build()
        assertNull(FactInventories.derivedFamily(bare, ANALYSIS_ARTIFACT_IDENTITY))
        assertEquals(0, FactInventories.derivedRecordCount(bare, ANALYSIS_ARTIFACT_IDENTITY))
        assertTrue(FactInventories.families(bare).none { it.identity == ANALYSIS_ARTIFACT_IDENTITY })
        assertTrue(
            "cannot be stored as a family" in refused(inventory(requests().toBuilder().setIdentity(ANALYSIS_ARTIFACT_IDENTITY).build())))
    }

    @Test
    fun `the duplicate classes are the evidence's own, each with its sources in the order it recorded them`() {
        // Neither the classes nor a class's sources are in name order as recorded: the first is put in order, the
        // second is the producer's order and is kept.
        val duplicates =
            linkedMapOf(
                "org.slf4j.Logger" to listOf("lib/slf4j-api-2.jar", "lib/a-shaded.jar"),
                "com.acme.App" to listOf("BOOT-INF/classes/", "lib/acme-old.jar"))
        val evidence = AnalysisCompleteness(AnalysisIdentity(), emptyMap(), emptyMap(), emptyMap(), duplicates)
        val graph = DefaultGraph.Builder().setAnalysisCompleteness(evidence).build()
        val family = FactInventories.derivedFamily(graph, DUPLICATE_CLASS_IDENTITY)!!
        assertEquals(
            listOf(
                mapOf("class" to "com.acme.App", "sources" to listOf("BOOT-INF/classes/", "lib/acme-old.jar")),
                mapOf("class" to "org.slf4j.Logger", "sources" to listOf("lib/slf4j-api-2.jar", "lib/a-shaded.jar"))),
            FactInventories.rows(family, "g"))
        assertEquals(2, FactInventories.derivedRecordCount(graph, DUPLICATE_CLASS_IDENTITY))
        assertEquals(FactCoverage.FACT_COVERAGE_UNKNOWN, family.coverage)
        // Evidence that lists none, and no evidence at all, both hold the definition and no record.
        val clean = DefaultGraph.Builder().setAnalysisCompleteness(evidence.copy(duplicateClasses = emptyMap())).build()
        for (other in listOf(clean, DefaultGraph.Builder().build())) {
            assertEquals(0, FactInventories.derivedFamily(other, DUPLICATE_CLASS_IDENTITY)!!.recordsCount)
            assertEquals(0, FactInventories.derivedRecordCount(other, DUPLICATE_CLASS_IDENTITY))
        }
        assertTrue(
            "cannot be stored as a family" in refused(inventory(requests().toBuilder().setIdentity(DUPLICATE_CLASS_IDENTITY).build())))
    }

    @Test
    fun `a version is any unsigned 32-bit number but zero, and a graph that checked its inventory answers from it`() {
        // The upper half of the range, which the binding holds as negative numbers, names versions like any other.
        for (bits in listOf(Int.MAX_VALUE, Int.MIN_VALUE, -1)) {
            val family = requests().toBuilder().setIdentity(identity.toBuilder().setVersion(bits)).build()
            FactInventories.check(inventory(family)) { true }
        }
        // A message names such a version as the number it is.
        val twice = requests().toBuilder().setIdentity(identity.toBuilder().setVersion(-1)).build()
        assertTrue("acme.http:request@4294967295 is given twice" in refused(inventory(twice, twice)))

        val base = DefaultGraph.Builder().build()
        val checked = inventory(requests())
        fun opened(held: FactInventory?): Graph =
            object : Graph by base, CheckedFactInventorySource {
                override fun checkedFactInventory(): FactInventory? = held
            }
        // What the graph checked is handed out as it is: nothing is parsed, and nothing is checked again.
        assertTrue(FactInventories.storedFamilies(opened(checked)).single() === checked.getFamilies(0))
        assertEquals(emptyList(), FactInventories.storedFamilies(opened(null)))
        assertEquals(emptyList(), FactInventories.storedFamilies(base))
    }

    @Test
    fun `a specialized definition is named and is neither derived, stored, referred to nor selected`() {
        // The Rust reader's test of the same name (`facts_tests.rs`) holds its reader to the same.
        val id = METHOD_DECLARATION_IDENTITY
        assertEquals(listOf("graphite", "method-declaration", 1), listOf(id.namespace, id.name, id.version))
        assertEquals(setOf(id), SPECIALIZED_IDENTITIES)
        assertTrue(id !in DERIVED_IDENTITIES)
        // Its key is the declaration's whole identity; the parameter types are an ordered list.
        val string = FactType.FACT_TYPE_STRING
        assertEquals(
            listOf(
                listOf("class", string, true, false),
                listOf("name", string, true, false),
                listOf("descriptor", string, true, false),
                listOf("parameter_types", string, false, true),
                listOf("return_type", string, false, false)),
            METHOD_DECLARATION_ROLES.map { listOf(it.name, it.type, it.isKey, it.isRepeated && it.isOrdered) })
        assertTrue(METHOD_DECLARATION_ROLES.all { it.isRequired })
        assertEquals(METHOD_DECLARATION_ROLES, DEFINITION_ROLES[id])
        // No reader hands it out: it is no family the graph derives, and no definition of one.
        val bare = DefaultGraph.Builder().build()
        assertNull(FactInventories.derivedFamily(bare, id))
        assertNull(FactInventories.derivedRecordCount(bare, id))
        assertNull(FactDefinitions.of(bare, id))
        assertTrue(FactInventories.families(bare).none { it.identity == id })
        assertEquals(
            "graphite:method-declaration@1 is not available through facts(): its records are read one at a time by a pattern " +
                "(MATCH (m:Method))",
            assertFailsWith<FactInventoryException> { FactDefinitions.requireSelectable(id) }.message)
        // Every other identity is selectable: a derived one, a stored one, one nothing knows, another version.
        val others = listOf(CLASS_ORIGIN_IDENTITY, METHOD_GAP_ENUMERATION_IDENTITY, identity, id.toBuilder().setVersion(2).build())
        others.forEach(FactDefinitions::requireSelectable)
        // A family stored under the identity, a dependency on it, and a reference to it.
        val stored = "graphite:method-declaration@1 is read from the graph's own records and cannot be stored as a family"
        for (version in listOf(FACT_CONTRACT_VERSION, FACT_REFERENCE_CONTRACT_VERSION)) {
            val taken = inventory(requests().toBuilder().setIdentity(id).build()).toBuilder().setContractVersion(version).build()
            assertTrue(stored in refused(taken))
        }
        refused("depends on definitions") { addDependencies(id) }
        val referring = role("declared", FactType.FACT_TYPE_RECORD_REF) { target = id }
        val references = inventory(requests().toBuilder().addDependencies(id).addRoles(referring).build())
        assertTrue("depends on definitions" in refused(references.toBuilder().setContractVersion(FACT_REFERENCE_CONTRACT_VERSION).build()))
    }

    @Test
    fun `a definition that is not one is refused`() {
        refused("is not an identity") { setIdentity(identity.toBuilder().setVersion(0)) }
        refused("is not an identity") { setIdentity(identity.toBuilder().setName("")) }
        refused("cannot be stored as a family") { setIdentity(FactInventories.ENUM_DECLARATION).clearDependencies() }
        refused("a coverage the contract does not name") { setCoverageValue(7) }
        refused("depends on definitions") { addDependencies(identity.toBuilder().setName("other")) }
        refused("depends on definitions") { addDependencies(identity) }
        refused("names no role, or one twice") { clearRoles().clearRecords() }
        refused("names no role, or one twice") { addRoles(role("verb", FactType.FACT_TYPE_STRING)) }
        refused("without a name or a type") { addRoles(role("", FactType.FACT_TYPE_STRING)) }
        refused("without a name or a type") { addRoles(role("x", FactType.FACT_TYPE_UNSPECIFIED)) }
        // An enum number this contract does not name.
        refused("without a name or a type") { addRoles(FactRole.newBuilder().setName("x").setTypeValue(42)) }
        refused("ordered or unique but not repeated") { addRoles(role("x", FactType.FACT_TYPE_INT32) { isUnique = true }) }
        refused("ordered or unique but not repeated") { addRoles(role("x", FactType.FACT_TYPE_INT32) { isOrdered = true }) }
        refused("a key but not required and single") { addRoles(role("x", FactType.FACT_TYPE_INT32) { isKey = true }) }
        refused("a key but not required and single") {
            addRoles(role("x", FactType.FACT_TYPE_INT32) { isKey = true; isRequired = true; isRepeated = true })
        }
    }

    @Test
    fun `a record that is not one of its definition is refused`() {
        fun replaced(vararg fields: Pair<Int, FactValue>): FactFamily.Builder.() -> Unit = { setRecords(1, record(*fields)) }
        // A role named twice, or out of order, or not a role.
        refused("out of order", replaced(0 to node(1), 1 to string("GET"), 1 to string("PUT")))
        refused("out of order", replaced(1 to string("GET"), 0 to node(1)))
        refused("out of order", replaced(0 to node(1), 1 to string("GET"), 9 to int32(1)))
        refused("has no verb", replaced(0 to node(1)))
        // A node the graph does not hold, directly and inside a structure.
        refused("does not hold", replaced(0 to node(2), 1 to string("GET")))
        refused("does not hold", replaced(0 to node(1), 1 to string("GET"), 5 to list(map("value" to node(5)))))
        // Types are what they are: no number is another width, nothing is a string that was not one.
        refused("does not hold", replaced(0 to node(1), 1 to int32(1)))
        refused("does not hold", replaced(0 to node(1), 1 to string("GET"), 2 to int64(1)))
        refused("does not hold", replaced(0 to node(1), 1 to string("GET"), 3 to int32(1)))
        refused("does not hold", replaced(0 to int32(1), 1 to string("GET")))
        // A repeated role holds a list of its type; a single role holds no list.
        refused("does not hold", replaced(0 to node(1), 1 to string("GET"), 4 to int32(1)))
        refused("does not hold", replaced(0 to node(1), 1 to string("GET"), 4 to list(string("x"))))
        refused("does not hold", replaced(0 to node(1), 1 to list(string("GET"))))
        // A value that is not set, a null that is not the null, a map that names an entry twice.
        refused("does not hold", replaced(0 to node(1), 1 to FactValue.getDefaultInstance()))
        refused("does not hold", replaced(0 to node(1), 1 to FactValue.newBuilder().setNullValueValue(3).build()))
        refused("does not hold", replaced(0 to node(1), 1 to string("GET"), 5 to list(map("a" to int32(1), "a" to int32(2)))))
        refused("does not hold", replaced(0 to node(1), 1 to string("GET"), 5 to list(map("a" to FactValue.getDefaultInstance()))))
        // A key is not null, and no two records share one.
        refused("does not hold", replaced(0 to nullValue, 1 to string("GET")))
        refused("repeats the key", replaced(0 to node(0), 1 to string("GET")))
    }

    @Test
    fun `every type holds its own member, and a free value holds any`() {
        val values =
            mapOf(
                FactType.FACT_TYPE_BOOL to FactValue.newBuilder().setBoolValue(true).build(),
                FactType.FACT_TYPE_INT32 to int32(1),
                FactType.FACT_TYPE_INT64 to int64(1),
                FactType.FACT_TYPE_FLOAT32 to FactValue.newBuilder().setFloat32Value(1.5f).build(),
                FactType.FACT_TYPE_FLOAT64 to FactValue.newBuilder().setFloat64Value(1.5).build(),
                FactType.FACT_TYPE_STRING to string("s"),
                FactType.FACT_TYPE_ENUM_REF to
                    FactValue.newBuilder().setEnumRefValue(FactEnumRef.newBuilder().setEnumClass("C").setEnumName("A")).build(),
                FactType.FACT_TYPE_NODE to node(1))
        fun family(type: FactType, value: FactValue) =
            FactFamily.newBuilder().setIdentity(identity).addRoles(role("v", type)).addRecords(record(0 to value)).build()
        for ((type, value) in values) {
            for ((other, _) in values) {
                val check = { FactInventories.check(inventory(family(other, value))) { it == 1 } }
                if (other == type) check() else assertFailsWith<FactInventoryException>("$type as $other") { check() }
            }
            FactInventories.check(inventory(family(FactType.FACT_TYPE_VALUE, value))) { it == 1 }
            FactInventories.check(inventory(family(type, nullValue))) { false }
            val row = FactInventories.rows(family(type, value), "g").single().getValue("v")
            if (type == FactType.FACT_TYPE_ENUM_REF) assertEquals(EnumValueReference("C", "A"), row)
        }
        // A list or a named structure is a free value only.
        FactInventories.check(inventory(family(FactType.FACT_TYPE_VALUE, list(map("a" to list()))))) { false }
        assertFailsWith<FactInventoryException> { FactInventories.check(inventory(family(FactType.FACT_TYPE_STRING, map()))) { false } }
    }

    @Test
    fun `values are the same by member and payload, floats by their bits`() {
        fun float(v: Float) = FactValue.newBuilder().setFloat32Value(v).build()
        fun double(v: Double) = FactValue.newBuilder().setFloat64Value(v).build()
        fun unique(vararg values: FactValue) =
            inventory(
                FactFamily.newBuilder()
                    .setIdentity(identity)
                    .addRoles(role("v", FactType.FACT_TYPE_VALUE) { isRepeated = true; isUnique = true })
                    .addRecords(record(0 to list(*values)))
                    .build())
        fun distinct(vararg values: FactValue) = FactInventories.check(unique(*values)) { true }
        fun repeated(vararg values: FactValue) { assertFailsWith<FactInventoryException> { distinct(*values) } }
        // A 32-bit 1 is not a 64-bit 1; 0.0 is not -0.0; a NaN is itself, and a NaN of other bits is another.
        distinct(int32(1), int64(1))
        distinct(float(0.0f), float(-0.0f))
        distinct(double(0.0), double(-0.0))
        repeated(float(Float.NaN), float(Float.NaN))
        repeated(double(Double.NaN), double(Double.NaN))
        distinct(float(Float.NaN), float(Float.fromBits(0x7fc00001)))
        repeated(int32(1), int32(1))
        repeated(list(int32(1), int32(2)), list(int32(1), int32(2)))
        distinct(list(int32(1), int32(2)), list(int32(2), int32(1)))
        repeated(map("a" to float(Float.NaN)), map("a" to float(Float.NaN)))
        distinct(map("a" to int32(1)), map("b" to int32(1)))
    }
}
