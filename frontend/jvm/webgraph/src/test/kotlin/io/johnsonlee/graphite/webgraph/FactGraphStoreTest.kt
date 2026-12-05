package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.DataFlowEdge
import io.johnsonlee.graphite.core.DataFlowKind
import io.johnsonlee.graphite.core.Edge
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.graph.EnumValueIndexSource
import io.johnsonlee.graphite.schema.CoverageClaim
import io.johnsonlee.graphite.schema.DefinitionId
import io.johnsonlee.graphite.schema.FactCoverage
import io.johnsonlee.graphite.schema.FactDataset
import io.johnsonlee.graphite.schema.FactDefinition
import io.johnsonlee.graphite.schema.FactPredicate
import io.johnsonlee.graphite.schema.FactRegistry
import io.johnsonlee.graphite.schema.FactSelectionSpec
import io.johnsonlee.graphite.schema.compileSelection
import io.johnsonlee.graphite.schema.FactRecord
import io.johnsonlee.graphite.schema.FactRole
import io.johnsonlee.graphite.schema.FactType
import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.schema.FamilyInventory
import io.johnsonlee.graphite.schema.RecordRef
import io.johnsonlee.graphite.schema.RunProvenance
import io.johnsonlee.graphite.schema.TreeToken
import java.nio.file.Files
import java.nio.file.Path
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFails
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertTrue

class FactGraphStoreTest {
    private val family = DefinitionId("interop.test", "external", "1")
    private val empty = DefinitionId("interop.test", "empty", "1")
    private val scope = "interchange-output"
    private val producer = "build-node-ids"
    private val graph = DefaultGraph.Builder().apply { addNode(IntConstant(NodeId(0), 17)) }.build()

    private fun sample(domain: String = producer): FactDataset = object : FactDataset {
        override val scope = this@FactGraphStoreTest.scope
        override val baseBinding = producer
        override val inventory = listOf(
            FamilyInventory(FactDefinition(family, "External observation", mapOf(
                "data" to FactRole(FactType.ListTree(mapOf("node" to FactType.Scalar.NODE_REF)), true))), 1u),
            FamilyInventory(FactDefinition(empty, "Explicit empty family", emptyMap()), 0u)
        )
        override val runs = listOf(RunProvenance(producer = "interop", inputs = emptyList()))
        override val coverage = listOf(CoverageClaim(scope, empty, "input", emptyMap(), FactCoverage.Complete))
        override fun records(family: DefinitionId) = if (family == empty) emptySequence() else sequenceOf(
            FactRecord(RecordRef(scope, family, "r"), mapOf("data" to FactValue.ListTree(listOf(
                TreeToken.BeginList, TreeToken.Leaf("node", FactValue.NodeRef(domain, 0u)), TreeToken.EndList))))
        )
    }

    @Test
    fun historicalFactSnapshotsKeepTheirBytesBindingAndOwnNodeReferences() {
        val root = Files.createTempDirectory("historical-fact-preservation")
        try {
            for (mode in listOf(GraphStore.LoadMode.EAGER, GraphStore.LoadMode.MAPPED)) {
                assertHistoricalFactPreservation(root, mode)
            }
        } finally { root.toFile().deleteRecursively() }
    }

    private fun assertHistoricalFactPreservation(root: Path, mode: GraphStore.LoadMode) {
        val source = root.resolve("source-${mode.name}")
        GraphStore.save(graph, source)
        // Assemble a v3 fixture before binding facts: v4 uses the same payload layout.
        for (name in listOf("graph.metadata", "graph.nodedata", "graph.nodeindex",
            "graph.nodeoffsets", "graph.typeindex", "graph.comparisons", "graph.classoverview")) {
            val file = source.resolve(name)
            if (Files.exists(file)) {
                val bytes = Files.readAllBytes(file)
                assertEquals(4, bytes[3].toInt(), name)
                bytes[3] = 3
                Files.write(file, bytes)
            }
        }
        val layout = java.security.MessageDigest.getInstance("SHA-256")
            .digest(Files.readAllBytes(source.resolve("graph.nodedata")))
        ForwardProperties.write(source, mapOf(ForwardProperties.NODE_LAYOUT_KEY to
            java.util.HexFormat.of().formatHex(layout)))
        AnalysisCompletenessStore.save(source, graph.analysisCompleteness(), layout)
        GraphManifest.write(source)
        // An ordinary semantic save upgrades the format before any facts exist.
        GraphStore.load(source, mode).let { loaded ->
            try { GraphStore.save(loaded, root.resolve("ordinary-${mode.name}")) }
            finally { (loaded as? AutoCloseable)?.close() }
        }
        assertEquals(4, Files.readAllBytes(root.resolve("ordinary-${mode.name}/graph.nodedata"))[3].toInt())
        writeFactDataset(source, sample(), producer)
        GraphManifest.write(source)
        val before = Files.list(source).use { files ->
            files.filter(Files::isRegularFile).toList().associate { it.fileName.toString() to Files.readAllBytes(it) }
        }
        GraphStore.openDataset(source, mode).use { loaded ->
            val facts = assertNotNull(loaded.facts)
            val expectedRecords = facts.records(family).toList()
            val output = root.resolve("copy-${mode.name}")
            GraphStore.save(loaded.graph, output)
            for ((name, bytes) in before) {
                kotlin.test.assertContentEquals(bytes, Files.readAllBytes(output.resolve(name)), name)
            }
            GraphStore.openDataset(output, mode).use { saved ->
                assertEquals(loaded.snapshot, saved.snapshot)
                val preserved = assertNotNull(saved.facts)
                assertEquals(facts.baseBinding, preserved.baseBinding)
                assertEquals(expectedRecords, preserved.records(family).toList())
            }
            assertInventory(output, mode)
        }
    }

    private fun wrapperSource(path: Path): ByteArray {
        val declarations = DefaultGraph.Builder().apply {
            addNode(IntConstant(NodeId(0), 17))
            addEnumValues("OnlyDeclaration", "A", listOf("kept"))
            addEdge(DataFlowEdge(NodeId(0), NodeId(0), DataFlowKind.ASSIGN))
        }.build()
        GraphStore.save(declarations, path)
        val resources = java.io.ByteArrayOutputStream().also { bytes ->
            java.io.DataOutputStream(bytes).use { out ->
                out.writeInt(0x47525201)
                out.writeInt(3)
                for ((name, source, content) in listOf(
                    Triple("model.bin", "binary", byteArrayOf(0, -1, 4)),
                    Triple("same.txt", "first", byteArrayOf(1)),
                    Triple("same.txt", "second", byteArrayOf(2))
                ) ) {
                    for (field in listOf(name.toByteArray(), source.toByteArray(), content)) {
                        out.writeInt(field.size)
                        out.write(field)
                    }
                }
            }
        }.toByteArray()
        Files.write(path.resolve("graph.resources"), resources)
        Files.writeString(path.resolve(FOLD_REPORT_FILE), "retained report")
        writeFactDataset(path, sample(), producer)
        // Seal the complete assembled fixture, including its replacement resources and producer facts.
        GraphManifest.write(path)
        return resources
    }

    @Test
    fun graphDelegationPreservesFactsResourcesReportAndOriginalGeneration() {
        val root = Files.createTempDirectory("delegated-preservation")
        try {
            for (mode in listOf(GraphStore.LoadMode.EAGER, GraphStore.LoadMode.MAPPED)) {
                assertDelegatedGeneration(root, mode)
            }
        } finally { root.toFile().deleteRecursively() }
    }

    private fun assertDelegatedGeneration(root: Path, mode: GraphStore.LoadMode) {
        val source = root.resolve(mode.name)
        val resources = wrapperSource(source)
        GraphStore.openDataset(source, mode).use { loaded ->
            val inner = object : Graph by loaded.graph {}
            val wrapped = object : Graph by inner {}
            assertNotNull(wrapped.preservation())
            val snapshot = loaded.snapshot
            Files.move(source, root.resolve("retired-${mode.name}"))
            GraphStore.save(DefaultGraph.Builder().apply { addNode(IntConstant(NodeId(0), 99)) }.build(), source)
            val output = root.resolve("copy-${mode.name}")
            GraphStore.save(wrapped, output)
            assertInventory(output, mode)
            kotlin.test.assertContentEquals(resources, Files.readAllBytes(output.resolve("graph.resources")))
            assertEquals("retained report", Files.readString(output.resolve(FOLD_REPORT_FILE)))
            GraphStore.openDataset(output, mode).use { saved ->
                assertEquals(snapshot, saved.snapshot)
                assertEquals(listOf("kept"), saved.graph.enumValues("OnlyDeclaration", "A"))
                assertEquals(listOf(DataFlowEdge(NodeId(0), NodeId(0), DataFlowKind.ASSIGN)),
                    saved.graph.outgoing(NodeId(0)).toList())
            }
        }
    }

    @Test
    fun transformedOrClosedDelegatingGraphsCannotPublishStrippedOrStaleDatasets() {
        val root = Files.createTempDirectory("delegated-refusal")
        try {
            val source = root.resolve("source")
            wrapperSource(source)
            val loaded = GraphStore.openDataset(source, GraphStore.LoadMode.EAGER)
            val unchanged = object : Graph by loaded.graph {}
            try {
                val changed = object : Graph by loaded.graph {
                    override fun <T : io.johnsonlee.graphite.core.Node> nodes(type: Class<T>): Sequence<T> = emptySequence()
                }
                val changedResource = object : Graph by loaded.graph {
                    override val resources = graph.resources
                }
                val changedEnum = object : Graph by loaded.graph {
                    override fun enumValues(enumClass: String, enumName: String): List<Any?>? = emptyList()
                }
                val changedEdges = object : Graph by loaded.graph {
                    override fun outgoing(id: NodeId): Sequence<Edge> = emptySequence()
                }
                val addedEnum = object : Graph by loaded.graph, EnumValueIndexSource {
                    override fun enumValueIndex() = mapOf(
                        "OnlyDeclaration#A" to listOf("kept"), "NewDeclaration#B" to listOf("new"))
                }
                for ((index, view) in listOf(changed, changedResource, changedEnum, changedEdges, addedEnum).withIndex()) {
                    val output = root.resolve("refused-$index")
                    assertFails { GraphStore.save(view, output) }
                    assertTrue(Files.notExists(output))
                }
                // Explicit producer save must not replace the inherited dataset either.
                val replaced = root.resolve("replaced")
                assertFails { GraphStore.save(unchanged, sample(), replaced, producerNodeScope = producer) }
                assertTrue(Files.notExists(replaced))
                assertInventory(source)
            } finally { loaded.close() }
            val closed = root.resolve("closed")
            assertFails { GraphStore.save(unchanged, closed) }
            assertTrue(Files.notExists(closed))
            val fresh = root.resolve("fresh")
            assertEquals(null, graph.preservation())
            GraphStore.save(graph, fresh)
            GraphStore.openDataset(fresh).use {
                assertEquals(null, it.facts)
                assertEquals(17, (it.graph.node(NodeId(0)) as IntConstant).value)
            }
        } finally { root.toFile().deleteRecursively() }
    }

    private fun assertInventory(dir: Path, mode: GraphStore.LoadMode = GraphStore.LoadMode.AUTO) {
        GraphStore.openDataset(dir, mode).use { snapshot ->
            val dataset = assertNotNull(snapshot.facts)
            assertEquals(sample().inventory, dataset.inventory)
            assertEquals(sample().coverage, dataset.coverage)
            assertEquals(sample().runs, dataset.runs)
            assertEquals(emptyList(), dataset.records(empty).toList())
            val node = FactValue.NodeRef(dataset.baseBinding, 0u)
            val value = FactValue.ListTree(listOf(TreeToken.BeginList, TreeToken.Leaf("node", node), TreeToken.EndList))
            assertEquals(FactRecord(RecordRef(scope, family, "r"), mapOf("data" to value)), dataset.records(family).single())
            assertEquals(17, (snapshot.graph.node(NodeId(0)) as IntConstant).value)
        }
    }

    private val conclusion = DefinitionId("interop.test", "derived", "1")

    private fun derived(source: GraphDatasetSnapshot): FactDataset {
        val base = requireNotNull(source.snapshot)
        val premise = requireNotNull(source.facts).inventory.first().copy(count = 0u)
        return object : FactDataset {
            override val scope = "derived-output"
            override val baseBinding = producer
            override val dependencies = listOf(base)
            override val inventory = listOf(premise, FamilyInventory(FactDefinition(conclusion, "External reference pair", mapOf(
                "origin" to FactRole(FactType.Scalar.NODE_REF, true),
                "premise" to FactRole(FactType.RecordRef(family), true)), dependencies = setOf(family)), 1u))
            override val coverage = emptyList<CoverageClaim>()
            override val runs = emptyList<RunProvenance>()
            override fun records(family: DefinitionId) = if (family != conclusion) emptySequence() else sequenceOf(
                FactRecord(RecordRef(scope, conclusion, "d"), mapOf(
                    "origin" to FactValue.NodeRef(base.baseBinding, 0u),
                    "premise" to FactValue.Ref(RecordRef(base.scope, premise.definition.id, "r")))))
        }
    }

    private fun assertFilteredPremise(facts: FactDataset, row: FactRecord) {
        val registry = FactRegistry(facts.inventory.map { it.definition })
        fun selected(origin: FactValue) = registry.compileSelection(FactSelectionSpec(
            conclusion, listOf("premise"), listOf(FactPredicate.Equals("origin", origin), FactPredicate.Present("premise"))))
        val expected = row.copy(roles = mapOf("premise" to row.roles.getValue("premise")))
        assertEquals(listOf(expected), facts.records(conclusion).mapNotNull(selected(row.roles.getValue("origin"))::select).toList())
        assertTrue(facts.records(conclusion).mapNotNull(selected(FactValue.NodeRef("another-domain", 0u))::select).none())
    }

    private fun assertDerived(source: GraphDatasetSnapshot, path: Path) {
        val expected = derived(source)
        GraphStore.openDataset(path).use { unbound ->
            val facts = requireNotNull(unbound.facts)
            assertEquals(expected.dependencies, facts.dependencies)
            assertFailsWith<UnsupportedOperationException> { facts.records(conclusion).toList() }
            assertFailsWith<UnsupportedOperationException> { GraphStore.save(unbound.graph, path) }
        }
        GraphStore.openDataset(path, dependencies = listOf(source)).use { bound ->
            val facts = requireNotNull(bound.facts)
            assertEquals(expected.inventory, facts.inventory)
            assertEquals(expected.records(conclusion).toList(), facts.records(conclusion).toList())
            assertFilteredPremise(facts, expected.records(conclusion).single())
            GraphStore.save(bound.graph, path)
            val copy = Files.createTempDirectory("federated-preservation")
            try {
                val dest = copy.resolve("copy")
                GraphStore.save(bound.graph, dest)
                GraphStore.openDataset(dest, dependencies = listOf(source)).use {
                    assertEquals(bound.snapshot, it.snapshot)
                    assertEquals(facts.records(conclusion).toList(), it.facts!!.records(conclusion).toList())
                }
            } finally { copy.toFile().deleteRecursively() }
        }
    }

    @Test
    fun derivedSnapshotRequiresExactDirectDependenciesForScanAndSave() {
        val dir = Files.createTempDirectory("federated-source")
        try {
            val path = dir.resolve("base")
            GraphStore.save(graph, sample(), path, producerNodeScope = producer)
            GraphStore.openDataset(path).use { source ->
                val facts = derived(source)
                val physical = DefaultGraph.Builder().apply { addNode(IntConstant(NodeId(0), 7)) }.build()
                val output = dir.resolve("derived")
                assertFailsWith<UnsupportedOperationException> { GraphStore.save(physical, facts, output, producerNodeScope = producer) }
                assertFalse(Files.exists(output))
                GraphStore.factSink(physical, output, producer, dependencies = listOf(source)).submit(facts)
                assertDerived(source, output)
                checkTransitive(source, output, physical, facts)
                val wrong = dir.resolve("wrong")
                val changedRun = object : FactDataset by sample() {
                    override val runs = listOf(RunProvenance(producer = "another run"))
                }
                GraphStore.save(graph, changedRun, wrong, producerNodeScope = producer)
                GraphStore.openDataset(wrong).use { changed ->
                    assertEquals(source.snapshot!!.baseBinding, changed.snapshot!!.baseBinding)
                    assertTrue(source.snapshot!!.catalogSha256 != changed.snapshot!!.catalogSha256)
                    assertFails { GraphStore.openDataset(output, dependencies = listOf(changed)) }
                    assertFails { GraphStore.openDataset(output, dependencies = listOf(source, changed)) }
                }
            }
        } finally { dir.toFile().deleteRecursively() }
    }

    private fun checkTransitive(source: GraphDatasetSnapshot, output: Path, physical: Graph, facts: FactDataset) {
        GraphStore.openDataset(output, dependencies = listOf(source)).use { intermediary ->
            val transitive = object : FactDataset by facts {
                override val scope = "top"
                override val dependencies = listOf(requireNotNull(intermediary.snapshot))
                override fun records(family: DefinitionId) = facts.records(family).map { row ->
                    row.copy(reference = row.reference.copy(scope = scope))
                }
            }
            val top = output.resolveSibling("top")
            assertFails { GraphStore.save(physical, transitive, top, producerNodeScope = producer,
                dependencies = listOf(intermediary, source)) }
            assertFalse(Files.exists(top))
            val direct = object : FactDataset by transitive {
                override val dependencies = transitive.dependencies + requireNotNull(source.snapshot)
            }
            GraphStore.save(physical, direct, top, producerNodeScope = producer, dependencies = listOf(source, intermediary))
            GraphStore.openDataset(top, dependencies = listOf(intermediary, source)).use {
                assertEquals(direct.records(conclusion).toList(), it.facts!!.records(conclusion).toList())
            }
        }
    }

    @Test
    fun producerAndPreservationUseTheSamePersistedGeneration() {
        val dir = Files.createTempDirectory("fact-generation")
        try {
            val source = System.getenv("GRAPHITE_JVM_FACT_FIXTURE_OUT")?.let(Path::of) ?: dir.resolve("source")
            V3Fixture.write(source.resolveSibling("${source.fileName}.v3"))
            GraphStore.factSink(graph, source, producer).submit(sample())
            val catalogue = FactJson.read(Files.readAllBytes(source.resolve(FACT_CATALOG))).asJsonObject
            assertEquals(COMPACT_RECORD_CATALOG_VERSION, catalogue.get("version").asInt)
            val manifest = assertNotNull(GraphManifest.read(source))
            val files = Files.list(source).use { entries ->
                entries.filter(Files::isRegularFile).map { it.fileName.toString() }.toList().toSet()
            }
            assertEquals(files - GraphManifest.FILE_NAME, manifest.entries.keys)
            assertTrue(FACT_CATALOG in manifest.entries)
            assertTrue(FACT_CATALOG_SEAL in manifest.entries)
            assertEquals(emptyList(), GraphStore.verify(source))
            assertInventory(source)
            GraphStore.openDataset(source).use {
                val derivedPath = source.resolveSibling("${source.fileName}.derived")
                val physical = DefaultGraph.Builder().apply { addNode(IntConstant(NodeId(0), 7)) }.build()
                GraphStore.save(physical, derived(it), derivedPath, producerNodeScope = producer, dependencies = listOf(it))
                assertDerived(it, derivedPath)
                GraphStore.save(it.graph, source)
            }
            assertInventory(source)
            val nestedEntry = Path.of("schema", "opaque-producer-data")
            Files.createDirectories(source.resolve(nestedEntry).parent)
            Files.writeString(source.resolve(nestedEntry), "opaque entry")
            val pinned = GraphStore.loadMapped(source)
            assertFails { GraphStore.save(graph, source) }
            assertFails { writeFactDataset(source, sample(), producer) }
            assertInventory(source)
            if (source.parent == dir) {
                Files.move(source, dir.resolve("previous"))
                GraphStore.save(graph, source)
            }
            val resaved = dir.resolve("resaved")
            GraphStore.save(pinned, resaved)
            assertInventory(resaved)
            assertEquals("opaque entry", Files.readString(resaved.resolve(nestedEntry)))
            assertFails { GraphStore.save(pinned, resaved) }
            assertInventory(resaved)
            GraphDatasetSnapshot(pinned, null).close()
        } finally {
            dir.toFile().deleteRecursively()
        }
    }

    @Test
    fun readsNativeProducerWhenFixtureIsSupplied() {
        val source = System.getenv("GRAPHITE_RUST_FACT_FIXTURE") ?: return
        val base = Path.of(source)
        V3Fixture.check(base.resolveSibling("${base.fileName}.v4"), expectedVersion = COMPACT_RECORD_CATALOG_VERSION)
        GraphStore.openDataset(base).use { assertDerived(it, base.resolveSibling("${base.fileName}.derived")) }
        for (mode in listOf(GraphStore.LoadMode.EAGER, GraphStore.LoadMode.MAPPED)) {
            assertInventory(base, mode)
            assertInventory(base.resolveSibling("${base.fileName}.unindexed"), mode)
        }
    }

    @Test
    fun legacyDomainWithoutOffsetsRemainsUnindexedWhenMappedGraphIsResaved() {
        val dir = Files.createTempDirectory("fact-legacy")
        try {
            val base = dir.resolve("base")
            GraphStore.save(graph, base)
            Files.delete(base.resolve(NODE_OFFSETS_FILE))
            // Model a historical unsealed graph whose physical domain has no offset sidecar.
            unsealGraph(base)
            writeFactDataset(base, sample(), producer)
            GraphStore.openDataset(base, GraphStore.LoadMode.MAPPED).use { loaded ->
                assertEquals(1, assertNotNull(loaded.facts).records(family).count())
                val resaved = System.getenv("GRAPHITE_JVM_FACT_FIXTURE_OUT")?.let(Path::of)?.let {
                    it.resolveSibling("${it.fileName}.unindexed")
                } ?: dir.resolve("preserved")
                GraphStore.save(loaded.graph, resaved)
                assertFalse(Files.exists(resaved.resolve(NODE_OFFSETS_FILE)))
                assertEquals(factBaseBinding(base), factBaseBinding(resaved))
                assertInventory(resaved)
            }
        } finally {
            dir.toFile().deleteRecursively()
        }
    }

    @Test
    fun rejectsEditedCatalogSealAndDamagedFramesBeforePreservation() {
        val dir = Files.createTempDirectory("fact-failure")
        try {
            val base = dir.resolve("base")
            GraphStore.factSink(graph, base, producer).submit(sample())
            assertFails { GraphFactSnapshots.requireGeneration(base, "a different directory") }
            val pinned = GraphStore.load(base)
            try {
                val payload = base.resolve("graph.facts.00000000")
                val content = Files.readAllBytes(payload)
                Files.write(payload, content.copyOf(content.size - 1))
                assertFails { GraphStore.save(pinned, dir.resolve("failed")) }
                // The node reference retains an explicit base binding in both encodings.
                val binding = factBaseBinding(base)
                val wrongBinding = binding.dropLast(1) + if (binding.last() == '0') '1' else '0'
                val alternate = String(content, Charsets.ISO_8859_1).replace(binding, wrongBinding)
                    .toByteArray(Charsets.ISO_8859_1)
                assertFalse(alternate.contentEquals(content))
                // Change a syntactically valid field without changing frame length or scope.
                val typed = String(content, Charsets.ISO_8859_1).replace(""""id":"r"""", """"id":"s"""").toByteArray(Charsets.ISO_8859_1)
                Files.write(payload, typed)
                assertFails { GraphStore.save(pinned, dir.resolve("wrong-digest")) }
                Files.write(payload, alternate)
                assertFails { GraphStore.save(pinned, dir.resolve("wrong-scope")) }
                Files.write(payload, content)
                val catalogue = Files.readAllBytes(base.resolve(FACT_CATALOG)) + byteArrayOf(10)
                Files.write(base.resolve(FACT_CATALOG), catalogue)
                Files.writeString(base.resolve(FACT_CATALOG_SEAL), factDigest().digest(catalogue).factHex() + "\n")
                assertFails { GraphStore.save(pinned, dir.resolve("wrong-generation")) }
                assertFalse(Files.exists(dir.resolve("failed")))
                val future = FactJson.read(catalogue).asJsonObject.also {
                    it.addProperty("version", COMPACT_RECORD_CATALOG_VERSION + 1)
                    it.addProperty("new_wire_feature", "future")
                }
                val bytes = future.toString().toByteArray()
                Files.write(base.resolve(FACT_CATALOG), bytes)
                Files.writeString(base.resolve(FACT_CATALOG_SEAL), factDigest().digest(bytes).factHex() + "\n")
                // A structurally intact sealed future catalogue must reach the unsupported-version check.
                GraphManifest.write(base)
                assertEquals(emptyList(), GraphStore.verify(base))
                assertFailsWith<UnsupportedOperationException> { GraphStore.openDataset(base) }

            } finally {
                GraphDatasetSnapshot(pinned, null).close()
            }
        } finally {
            dir.toFile().deleteRecursively()
        }
    }

    @Test
    fun nestedScalarCollectionsNeedNoNodeScopeRewrite() {
        val original = sample()
        val declaration = FactDefinition(empty, "Scalar records", mapOf(
            "items" to FactRole(FactType.ListOf(FactType.Record(mapOf("v" to FactRole(FactType.Scalar.U32, true))),
                ordered = true, allowDuplicates = true), true)))
        val data = FactValue.ListValue(listOf(FactValue.Record(mapOf("v" to FactValue.U32(UInt.MAX_VALUE)))))
        val dataset = object : FactDataset by original {
            override val inventory = listOf(FamilyInventory(declaration, 1u))
            override fun records(family: DefinitionId) = sequenceOf(FactRecord(RecordRef(scope, family, "1"), mapOf("items" to data)))
        }
        val dir = Files.createTempDirectory("scalar-facts")
        try {
            val target = dir.resolve("result")
            GraphStore.factSink(graph, target, producer).submit(dataset)
            GraphStore.openDataset(target).use { assertEquals(data, assertNotNull(it.facts).records(empty).single().roles["items"]) }
        } finally {
            dir.toFile().deleteRecursively()
        }
    }

    @Test
    fun bindingMatchesIndependentBinaryVectorWithSparseOutOfOrderIds() {
        val dir = Files.createTempDirectory("binding-vector")
        try {
            val components = mapOf("forward.graph" to "G", "forward.properties" to "nodes=8\n", "graph.labels" to "L",
                "graph.metadata" to "M", "graph.strings" to "S")
            components.forEach { (name, text) -> Files.writeString(dir.resolve(name), text) }
            Files.write(dir.resolve("graph.nodedata"), java.util.HexFormat.of().parseHex("47524e0300000002000000070600000002000000002a"))
            java.io.DataOutputStream(Files.newOutputStream(dir.resolve(NODE_OFFSETS_FILE))).use { offsets ->
                offsets.writeInt(NodeSerializer.MAGIC_NODEOFFSETS or 3)
                offsets.writeInt(8)
                for (offset in listOf(0, 0, 14, 0, 0, 0, 0, 9)) offsets.writeLong(offset.toLong())
            }
            assertEquals("sha256:ca6d3b8553bcaadbc101c894f875238c955d2d5804768d6af65ae243b221df66", factBaseBinding(dir))
            val data = dir.resolve("graph.nodedata")
            val original = Files.readAllBytes(data)
            val broken = original.clone().also { it[12] = 127 }
            Files.write(data, broken)
            FactNodeDomain(dir).use { nodes ->
                // A malformed unrequested frame does not invalidate the requested intact frame.
                assertTrue(nodes.contains(2u))
                assertFails { nodes.contains(7u) }
                assertFalse(nodes.contains(5u))
            }
            Files.write(data, original.clone().also { it[17] = 6 })
            FactNodeDomain(dir).use { nodes -> assertFails { nodes.contains(2u) } }
            // A gap before the first frame cannot be masked by internally consistent adjusted offsets.
            Files.write(data, original.copyOfRange(0, 8) + byteArrayOf(0) + original.copyOfRange(8, original.size))
            java.io.RandomAccessFile(dir.resolve(NODE_OFFSETS_FILE).toFile(), "rw").use { offsets ->
                offsets.seek(8L + 2 * Long.SIZE_BYTES)
                offsets.writeLong(15)
                offsets.seek(8L + 7 * Long.SIZE_BYTES)
                offsets.writeLong(10)
            }
            FactNodeDomain(dir).use { nodes -> assertFails { nodes.verify() } }
            Files.write(data, original)
            Files.delete(dir.resolve(NODE_OFFSETS_FILE))
            assertEquals("sha256:e220270c539b102a128b80134818f7cc595c021cad5476c55ee79fc2ab80126f", factBaseBinding(dir))
            FactNodeDomain(dir).use { nodes ->
                assertTrue(nodes.contains(2u))
                assertTrue(nodes.contains(7u))
                assertFalse(nodes.contains(3u))
            }
            Files.writeString(dir.resolve("forward.properties"), "nodes:3\nnodes=8\n")
            assertFails { factBaseBinding(dir) }
        } finally {
            dir.toFile().deleteRecursively()
        }
    }

    @Test
    fun aCompetingEmptyDirectorySurvivesPublication() {
        val parent = Files.createTempDirectory("exclusive-publication")
        try {
            val target = parent.resolve("graph")
            assertFails { publishFactGraph(target) { stage ->
                Files.writeString(stage.resolve("complete"), "ready")
                // The competing process wins after the initial check, immediately before publication.
                Files.createDirectory(target)
            } }
            assertTrue(Files.list(target).use { it.findAny().isEmpty })
            for (platform in listOf(com.sun.jna.Platform.MAC, com.sun.jna.Platform.LINUX, com.sun.jna.Platform.WINDOWS)) {
                val rename = ExclusiveGraphRename.current(platform)
                val windows = rename == ExclusiveGraphRename.WINDOWS
                assertEquals(windows, rename.succeeded(1))
                assertEquals(!windows, rename.succeeded(0))
                assertTrue(rename.arguments("from", "to").isNotEmpty())
                assertEquals(if (windows) com.sun.jna.Function.ALT_CONVENTION else com.sun.jna.Function.C_CONVENTION, rename.convention())
            }
            assertFails { ExclusiveGraphRename.current(-1) }
        } finally {
            parent.toFile().deleteRecursively()
        }
    }

    @Test
    fun orphanedFactsLeaveLegacyTraversalUsableButBlockInventoryAndResave() {
        val dir = Files.createTempDirectory("orphaned-facts")
        try {
            val source = dir.resolve("source")
            GraphStore.save(graph, source)
            Files.write(source.resolve("graph.facts.00000004"), byteArrayOf(0))
            val loaded = GraphStore.load(source)
            try {
                assertEquals(17, (loaded.node(NodeId(0)) as IntConstant).value)
                assertFails { GraphStore.save(loaded, dir.resolve("dropped")) }
                assertFails { GraphStore.openDataset(source) }
                assertFails { GraphStore.save(graph, source) }
                assertFalse(Files.exists(dir.resolve("dropped")))
            } finally {
                GraphDatasetSnapshot(loaded, null).close()
            }
        } finally {
            dir.toFile().deleteRecursively()
        }
    }

    @Test
    fun competingFactPublicationCannotBeTruncatedByALegacySave() {
        val dir = Files.createTempDirectory("competing-writers")
        try {
            val target = dir.resolve("target")
            val legacy = object : io.johnsonlee.graphite.graph.Graph by graph {
                override fun analysisCompleteness() = graph.analysisCompleteness().also {
                    GraphStore.factSink(graph, target, producer).submit(sample())
                }
            }
            assertFails { GraphStore.save(legacy, target) }
            assertInventory(target)
            val source = dir.resolve("plain")
            GraphStore.save(graph, source)
            GraphStore.openDataset(source).use { plain ->
                assertEquals(null, plain.facts)
                assertEquals(17, (plain.graph.node(NodeId(0)) as IntConstant).value)
            }
            val noFileKey = GraphFactSnapshots.loadPinned(source, null, ::loadEagerGraph)
            assertEquals(null, GraphFactSnapshots.facts(noFileKey))
            GraphDatasetSnapshot(noFileKey, null).close()
            val selected = GraphFactSnapshots.load(source) { view ->
                Files.move(source, dir.resolve("previous"))
                Files.move(target, source)
                loadEagerGraph(view)
            }
            // A concurrent publication after pinning cannot switch the already selected plain generation.
            assertEquals(null, GraphFactSnapshots.facts(selected))
            assertEquals(17, (selected.node(NodeId(0)) as IntConstant).value)
            GraphDatasetSnapshot(selected, null).close()
        } finally {
            dir.toFile().deleteRecursively()
        }
    }

    @Test
    fun rejectsUnrelatedNodeDomainsWithoutPublishingAnyFiles() {
        val dir = Files.createTempDirectory("fact-invalid-domain")
        try {
            val target = dir.resolve("target")
            assertFails { GraphStore.save(graph, sample(), target) }
            assertFails { GraphStore.factSink(graph, target, producer).submit(sample("different")) }
            assertFalse(Files.exists(target))
            assertTrue(Files.list(dir).use { it.findAny().isEmpty })
        } finally {
            dir.toFile().deleteRecursively()
        }
    }
}
