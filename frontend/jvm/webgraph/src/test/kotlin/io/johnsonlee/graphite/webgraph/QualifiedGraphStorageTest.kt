package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.schema.CoverageClaim
import io.johnsonlee.graphite.schema.DefinitionId
import io.johnsonlee.graphite.schema.FactDataset
import io.johnsonlee.graphite.schema.FactDefinition
import io.johnsonlee.graphite.schema.FactRecord
import io.johnsonlee.graphite.schema.FactRole
import io.johnsonlee.graphite.schema.FactType
import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.schema.FactWire
import io.johnsonlee.graphite.schema.FamilyInventory
import io.johnsonlee.graphite.schema.RecordRef
import io.johnsonlee.graphite.schema.TreeToken
import io.johnsonlee.graphite.schema.projection.ProjectionApplicability
import io.johnsonlee.graphite.schema.projection.BindingApplicability
import io.johnsonlee.graphite.schema.RunProvenance
import io.johnsonlee.graphite.schema.qualification.Key
import io.johnsonlee.graphite.schema.qualification.Mode
import io.johnsonlee.graphite.schema.qualification.RunSource
import io.johnsonlee.graphite.schema.qualification.Target
import io.johnsonlee.graphite.schema.qualification.DomainKey
import io.johnsonlee.graphite.schema.qualification.Item
import io.johnsonlee.graphite.schema.qualification.QualificationCounts
import io.johnsonlee.graphite.schema.qualification.QualificationInventory
import java.io.DataOutputStream
import java.nio.file.Files
import java.nio.file.Path
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFails
import kotlin.test.assertNotNull
import kotlin.test.assertTrue

internal object V3Fixture {
    private val id = DefinitionId("test", "occurrence", "1")
    private val definition = FactDefinition(id, "an occurrence", mapOf("text" to FactRole(FactType.Scalar.STRING, true)))
    private val names = listOf("direct", "empty", "batched", "derived", "cycle")
    private fun resource(name: String) = requireNotNull(javaClass.getResource("/$name")).readText()
    private val items = resource("qualification_v1.jsonl").lineSequence().filter(String::isNotBlank)
        .map { FactTransportCodec.qualificationItem(it.toByteArray()) }.toList()
    private val future = decodeProjection(FactJson.read(resource("projection_v1.json").toByteArray()).asJsonObject.get("future"))
    private const val domain = "producer:nodes"
    val graph = DefaultGraph.Builder().apply { addNode(IntConstant(NodeId(0), 17)) }.build()
    fun dataset() = object : FactDataset {
        override val scope = "S"
        override val baseBinding = domain
        override val inventory = listOf(FamilyInventory(definition, names.size.toULong()))
        override val runs = emptyList<RunProvenance>()
        override val coverage = emptyList<CoverageClaim>()
        override val projections = listOf(future)
        override val projectionApplicability = listOf(ProjectionApplicability(future.id, scope,
            future.bindings.associate { it.id to BindingApplicability.Unknown("adapter did not classify this binding") }))
        override val qualification = QualificationInventory(1u, QualificationCounts(2u, 4u, 1u, 1u, 7u, 4u, 2u))
        override fun qualificationItems() = items.asSequence() +
            Item.Domain("node", DomainKey.Node(FactValue.NodeRef(domain, 0u)), parent = "all")
        override fun records(family: DefinitionId) = names.asSequence().map { FactRecord(RecordRef(scope, id, it),
            mapOf("text" to FactValue.Text(it))) }
    }
    fun write(path: Path) {
        val data = dataset()
        GraphStore.save(graph, data, path, producerNodeScope = domain)
        // The fixture is a historical full-frame catalogue even when the
        // production writer emits compact records for new datasets.
        val payload = path.resolve("graph.facts.00000000")
        DataOutputStream(Files.newOutputStream(payload)).use { out ->
            for (record in data.records(id)) {
                val frame = FactWire.encodeRecord(record, FactJson::bytes)
                out.writeInt(frame.size)
                out.write(frame)
            }
        }
        val cataloguePath = path.resolve(FACT_CATALOG)
        val catalogue = FactJson.read(Files.readAllBytes(cataloguePath)).asJsonObject
        catalogue.addProperty("version", 3)
        catalogue.getAsJsonArray("payloads").set(0, FactJson.read(FactJson.bytes(factSeal(payload).wire())))
        val bytes = FactJson.bytes(catalogue)
        Files.write(cataloguePath, bytes)
        Files.writeString(path.resolve(FACT_CATALOG_SEAL), factDigest().digest(bytes).factHex() + "\n")
        GraphManifest.write(path)
    }

    fun check(path: Path, expectedVersion: Int = 3) {
        val catalogue = FactJson.read(Files.readAllBytes(path.resolve(FACT_CATALOG))).asJsonObject
        assertEquals(expectedVersion, catalogue.get("version").asInt)
        GraphStore.openDataset(path).use { snapshot ->
            val data = assertNotNull(snapshot.facts)
            assertEquals(listOf(future), data.projections)
            assertEquals(dataset().projectionApplicability, data.projectionApplicability)
            assertEquals(dataset().qualification, data.qualification)
            val expected = items + Item.Domain("node", DomainKey.Node(FactValue.NodeRef(data.baseBinding, 0u)), parent = "all")
            assertEquals(expected, data.qualificationItems().toList())
            assertEquals(names, data.records(id).map { it.reference.id }.toList())
        }
    }
}

class QualifiedGraphStorageTest {
    @Test
    fun preservesUnknownProjectionAndEveryQualificationKindAcrossResave() {
        val root = Files.createTempDirectory("qualified-dataset")
        try {
            val target = root.resolve("original")
            V3Fixture.write(target)
            V3Fixture.check(target)
            GraphStore.openDataset(target).use { snapshot ->
                GraphStore.save(snapshot.graph, target)
                val copy = root.resolve("resaved")
                GraphStore.save(snapshot.graph, copy)
                V3Fixture.check(copy)
                assertEquals(snapshot.snapshot, GraphStore.openDataset(copy).use { it.snapshot })
            }
        } finally { deleteFactDirectory(root) }
    }

    @Test
    fun requiresTheDirectEvidenceOwnerAndRejectsAReferenceThroughAnIntermediate() {
        val root = Files.createTempDirectory("qualified-federation")
        try {
            val source = root.resolve("source")
            V3Fixture.write(source)
            GraphStore.openDataset(source).use { upstream ->
                val base = V3Fixture.dataset()
                fun child(name: String, direct: GraphDatasetSnapshot) = object : FactDataset by base {
                    override val scope = name
                    override val projectionApplicability = base.projectionApplicability.map { it.copy(scope = name) }
                    override val inventory = emptyList<FamilyInventory>()
                    override val dependencies = listOf(assertNotNull(direct.snapshot))
                    override val qualification = QualificationInventory(1u, QualificationCounts(assignments = 1u))
                    override fun qualificationItems() = sequenceOf(Item.Assignment(Target.Scope, Mode.APPEND, listOf(Key("S", "A"))))
                }
                val middle = root.resolve("middle")
                GraphStore.save(V3Fixture.graph, child("middle", upstream), middle,
                    producerNodeScope = base.baseBinding, dependencies = listOf(upstream))
                GraphStore.openDataset(middle).use { unbound -> assertFails { unbound.facts?.qualificationItems()?.toList() } }
                GraphStore.openDataset(middle, dependencies = listOf(upstream)).use { bound ->
                    assertEquals(1, assertNotNull(bound.facts).qualificationItems().count())
                    val indirect = root.resolve("indirect")
                    assertFails { GraphStore.save(V3Fixture.graph, child("indirect", bound), indirect,
                        producerNodeScope = base.baseBinding, dependencies = listOf(bound, upstream)) }
                    assertTrue(Files.notExists(indirect))
                }
            }
        } finally { deleteFactDirectory(root) }
    }

    @Test
    fun projectsStoredRowsWithTheirSourceAndRemainsStrictOnKnownOperations() {
        val root = Files.createTempDirectory("stored-select-map")
        try {
            val fixture = FactJson.read(requireNotNull(javaClass.getResource("/projection_v1.json")).readBytes()).asJsonObject
            val projection = decodeProjection(fixture.field("projection"))
            val definition = FactWireReader.definition(fixture.field("source"))
            val rows = fixture.field("records").asJsonArray.map(FactWireReader::record)
            val base = V3Fixture.dataset()
            val dataset = object : FactDataset by base {
                override val scope = rows.first().reference.scope
                override val qualification = null
                override val inventory = listOf(FamilyInventory(definition, rows.size.toULong()))
                override val projections = listOf(projection)
                override val projectionApplicability = emptyList<ProjectionApplicability>()
                override fun records(family: DefinitionId) = rows.asSequence()
                override fun qualificationItems() = emptySequence<Item>()
            }
            val target = root.resolve("saved")
            GraphStore.save(V3Fixture.graph, dataset, target, producerNodeScope = base.baseBinding)
            GraphStore.openDataset(target).use { snapshot ->
                val row = snapshot.project(projection.id).single()
                assertEquals(rows.first().reference, row.source)
                assertEquals(mapOf("route" to FactValue.Text("/refund")), row.roles)
            }
        } finally { deleteFactDirectory(root) }
    }

    @Test
    fun publishedParametersUseOnlyExistingDirectTargetsEvenInFuturePlans() {
        val root = Files.createTempDirectory("published-parameters")
        try {
            val source = root.resolve("source")
            V3Fixture.write(source)
            GraphStore.openDataset(source).use { upstream ->
                checkPublishedTargets(root, upstream)
            }
        } finally { deleteFactDirectory(root) }
    }

    private fun checkPublishedTargets(root: Path, upstream: GraphDatasetSnapshot) {
        val base = V3Fixture.dataset()
        val future = base.projections.single()
        val targetRecord = requireNotNull(upstream.facts).records(base.inventory.single().definition.id).first().reference
        val snapshot = requireNotNull(upstream.snapshot)
        for ((node, record, authorized) in listOf(Triple(0u, targetRecord.id, true), Triple(777u, targetRecord.id, true),
            Triple(0u, "missing", true), Triple(0u, targetRecord.id, false))) {
            val ref = FactValue.Ref(targetRecord.copy(id = record))
            val parameters = FactValue.ListTree(listOf(TreeToken.Leaf("nested",
                FactValue.ListValue(listOf(FactValue.NodeRef(snapshot.baseBinding, node), ref)))))
            val projection = future.copy(bindings = future.bindings.map { it.copy(plan = it.plan.copy(parameters = parameters)) })
            val dataset = object : FactDataset by base {
                override val scope = "child"
                override val projections = listOf(projection)
                override val projectionApplicability = listOf(ProjectionApplicability(projection.id, scope,
                    projection.bindings.associate { it.id to BindingApplicability.Inapplicable("other frontend") }))
                override val dependencies = if (authorized) listOf(snapshot) else emptyList()
                override val inventory = emptyList<FamilyInventory>()
                override val qualification = null
                override fun qualificationItems() = emptySequence<Item>()
            }
            val target = root.resolve("$node-$record-$authorized")
            fun write() = GraphStore.save(V3Fixture.graph, dataset, target, producerNodeScope = base.baseBinding,
                dependencies = listOf(upstream))
            if (node == 0u && record == targetRecord.id && authorized) {
                write()
                GraphStore.openDataset(target, dependencies = listOf(upstream)).use { saved ->
                    assertEquals(dataset.projections, saved.facts?.projections)
                    assertEquals(dataset.projectionApplicability, saved.facts?.projectionApplicability)
                    assertTrue(saved.project(projection.id).none())
                }
            } else {
                assertFails { write() }
                assertTrue(Files.notExists(target))
            }
        }
    }

    @Test
    fun independentProducerContributionsKeepTheirReportedIndicesAndCheckedCounts() {
        val root = Files.createTempDirectory("qualified-contributions")
        try {
            GraphStore.newFactSession().use { session ->
                val definition = V3Fixture.dataset().inventory.single().definition
                session.declare(definition)
                session.claim(CoverageClaim(session.scope, definition.id, "z", emptyMap()))
                val claim = CoverageClaim(session.scope, definition.id, "a", emptyMap())
                assertEquals(1u, session.claimIndexed(claim))
                session.addRun(RunProvenance(producer = "first"))
                assertEquals(1u, session.addRunIndexed(RunProvenance(producer = "second")))
                session.declareQualification(QualificationInventory(1u, QualificationCounts(runs = 1u)))
                session.qualify(Item.Run("bridge", RunSource.LegacyIndex(1u)))
                session.declareQualification(QualificationInventory(1u, QualificationCounts(domains = 1u, claims = 1u)))
                session.qualify(Item.Domain("all", DomainKey.Scope))
                session.qualify(Item.Claim("bridged", definition.id, "all", emptyMap(), claim.coverage, emptyList(), 1u, "a"))
                assertFails { session.declareQualification(QualificationInventory(1u, QualificationCounts(runs = ULong.MAX_VALUE))) }
                GraphStore.save(V3Fixture.graph, session, root.resolve("saved"))
            }
            GraphStore.openDataset(root.resolve("saved")).use { snapshot ->
                val dataset = assertNotNull(snapshot.facts)
                assertEquals(listOf("z", "a"), dataset.coverage.map { it.domain })
                assertEquals(3, dataset.qualificationItems().count())
            }
        } finally { deleteFactDirectory(root) }
    }

    @Test
    fun explicitEmptyPayloadDiffersFromAbsenceAndDanglingQualificationsPreventPublication() {
        val root = Files.createTempDirectory("qualified-empty")
        try {
            val base = V3Fixture.dataset()
            val empty = object : FactDataset by base {
                override val qualification = QualificationInventory(1u, QualificationCounts())
                override fun qualificationItems() = emptySequence<Item>()
            }
            val dir = root.resolve("empty")
            GraphStore.save(V3Fixture.graph, empty, dir, producerNodeScope = base.baseBinding)
            assertEquals(0L, Files.size(dir.resolve(QUALIFICATION_FILE)))
            GraphStore.openDataset(dir).use { assertEquals(empty.qualification, assertNotNull(it.facts).qualification) }
            val invalid = object : FactDataset by base {
                override fun qualificationItems() = base.qualificationItems().map {
                    if (it is Item.BatchMember) it.copy(record = it.record.copy(id = "missing")) else it
                }
            }
            val refused = root.resolve("refused")
            assertFails { GraphStore.save(V3Fixture.graph, invalid, refused, producerNodeScope = base.baseBinding) }
            assertTrue(Files.notExists(refused))
            Files.write(dir.resolve(QUALIFICATION_FILE), byteArrayOf(0))
            assertFails { GraphStore.openDataset(dir).close() }
        } finally { deleteFactDirectory(root) }
    }
}
