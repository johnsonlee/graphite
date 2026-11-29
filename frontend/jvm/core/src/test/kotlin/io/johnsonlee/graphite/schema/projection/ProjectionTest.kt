package io.johnsonlee.graphite.schema.projection

import com.google.gson.GsonBuilder
import com.google.gson.JsonNull
import com.google.gson.JsonParser
import io.johnsonlee.graphite.schema.DefinitionId
import io.johnsonlee.graphite.schema.FactDataset
import io.johnsonlee.graphite.schema.FactDefinition
import io.johnsonlee.graphite.schema.FactRecord
import io.johnsonlee.graphite.schema.FactRegistry
import io.johnsonlee.graphite.schema.FactRole
import io.johnsonlee.graphite.schema.FactType
import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.schema.FactWire
import io.johnsonlee.graphite.schema.FamilyInventory
import io.johnsonlee.graphite.schema.RecordRef
import io.johnsonlee.graphite.schema.RunProvenance
import io.johnsonlee.graphite.schema.CoverageClaim
import io.johnsonlee.graphite.schema.qualification.QualificationCounts
import io.johnsonlee.graphite.schema.qualification.QualificationInventory
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class ProjectionTest {
    private val json = GsonBuilder().serializeNulls().create()
    private val fixture = requireNotNull(javaClass.getResourceAsStream("/projection_v1.json")).bufferedReader().use {
        JsonParser.parseReader(it).asJsonObject
    }
    private val source = DefinitionId("acme.http", "Request", "1")
    private val text = FactRole(FactType.Scalar.STRING, true)
    private val attempt = FactRole(FactType.Scalar.U64, false)
    private val definition = FactDefinition(source, "HTTP request observed in a client.",
        mapOf("verb" to text, "path" to text, "attempt" to attempt))
    private val registry = FactRegistry(listOf(definition))
    private fun obj(vararg pairs: Pair<String, FactValue>) = FactValue.Record(mapOf(*pairs))
    private fun string(value: String) = FactValue.Text(value)
    private val params = obj(
        "roles" to obj("route" to string("path"), "attempt" to string("attempt")),
        "predicates" to FactValue.ListValue(listOf(
            obj("op" to string("equals"), "role" to string("verb"), "value" to string("POST")),
            obj("op" to string("present"), "role" to string("path"))
        ))
    )
    private val binding = ProjectionBinding("acme-request", source, emptyList(), ProjectionPlan(SELECT_MAP, params))
    private val view = PublishedProjection(ProjectionId("common.http", "RequestView", "1"),
        "POST request path with its observed attempt number, when supplied.", mapOf("route" to text, "attempt" to attempt),
        emptyList(), listOf(binding))
    private val futureOp = OperationId("acme.future", "normalize", "9")
    private val max = FactValue.U64(ULong.MAX_VALUE)
    private val future = view.copy(id = view.id.copy(revision = "future-2"), bindings = listOf(binding.copy(
        plan = ProjectionPlan(futureOp, FactValue.ListValue(listOf(max, FactValue.Null, max)))
    )))
    private val rows = listOf(
        FactRecord(RecordRef("snapshot:A", source, "C7"), mapOf("verb" to string("POST"), "path" to string("/refund"))),
        FactRecord(RecordRef("snapshot:A", source, "C8"), mapOf("verb" to string("GET"), "path" to string("/refund"), "attempt" to max))
    )

    @Test fun independentDeclarationsAndExecutedRowsMatchTheNativeFixture() {
        assertEquals(fixture["source"], json.toJsonTree(FactWire.definition(definition)))
        assertEquals(fixture["projection"], json.toJsonTree(ProjectionWire.declaration(view)))
        assertEquals(fixture["future"], json.toJsonTree(ProjectionWire.declaration(future)))
        assertEquals(fixture["records"], json.toJsonTree(rows.map(FactWire::record)))
        val declarations = listOf(view, future)
        validateDeclarations(declarations)
        val cap = discover(view, registry)
        assertTrue(cap.supported && cap.bindings.single().supported)
        val evaluator = compileProjection(view, registry)
        val outputs = rows.map { r ->
            evaluator.project(binding.id, r)?.let { json.toJsonTree(ProjectionWire.row(it)) } ?: JsonNull.INSTANCE
        }
        assertEquals(fixture["expected"].asJsonArray.toList(), outputs)
        val withAttempt = rows.first().copy(roles = rows.first().roles + ("attempt" to max))
        assertEquals(max, evaluator.project(binding.id, withAttempt)?.roles?.get("attempt"))
        assertFailsWith<IllegalArgumentException> { evaluator.project("other", withAttempt) }
        assertFailsWith<IllegalArgumentException> {
            evaluator.project(binding.id, rows.last().copy(roles = rows.last().roles + ("attempt" to FactValue.I64(-1))))
        }
    }

    @Test fun capabilitiesReportMissingDependenciesAndUnsupportedOperations() {
        val cap = discover(future, registry)
        assertFalse(cap.supported)
        assertEquals(listOf(futureOp), cap.bindings.single().unsupportedOperations)
        assertFailsWith<ProjectionException.Unsupported> { compileProjection(future, registry) }
        val guarded = view.copy(bindings = listOf(binding.copy(required = listOf(futureOp))))
        assertFalse(discover(guarded, registry).supported)
        assertFailsWith<ProjectionException.Unsupported> { compileProjection(guarded, registry) }
        assertEquals(listOf(source), discover(view, FactRegistry(emptyList())).bindings.single().missingDefinitions)
        val missing = source.copy(name = "Context")
        val requiresContext = view.copy(dependencies = listOf(missing))
        assertEquals(listOf(missing), discover(requiresContext, registry).missingDependencies)
        assertFailsWith<IllegalArgumentException> { compileProjection(requiresContext, registry) }
    }

    @Test fun publishedRevisionAndBindingsAreImmutableAcrossSelectedSources() {
        assertEquals(view, resolveProjection(view.id, listOf(view, view)))
        assertFailsWith<ProjectionException.Missing> { resolveProjection(view.id, listOf(view, null)) }
        val other = view.copy(bindings = listOf(binding, binding.copy(id = "alternative")))
        assertFailsWith<ProjectionException.Conflict> { resolveProjection(view.id, listOf(view, other)) }
        assertFailsWith<IllegalArgumentException> { validateDeclarations(listOf(view, view)) }
        assertFailsWith<IllegalArgumentException> { view.copy(fields = mapOf("route" to text)).validate() }
        for (invalid in listOf(text, attempt.copy(required = true))) {
            assertFailsWith<IllegalArgumentException> {
                compileProjection(view.copy(fields = view.fields + ("attempt" to invalid)), registry)
            }
        }
    }

    @Test fun wireAndExecutionBoundRepeatedOutputAndFutureParameters() {
        val aliasNames = (0 until 8).map { "path$it" }
        val aliases = FactValue.Record(aliasNames.associateWith { string("path") })
        val map = params.copy(fields = params.fields + ("roles" to aliases))
        val eval = compileProjection(view.copy(fields = aliasNames.associateWith { text },
            bindings = listOf(binding.copy(plan = binding.plan.copy(parameters = map)))), registry)
        val row = rows.first().copy(roles = rows.first().roles + ("path" to string("x".repeat(1 shl 20))))
        assertFailsWith<IllegalArgumentException> { eval.project(binding.id, row) }
        val large = future.copy(bindings = listOf(binding.copy(plan = ProjectionPlan(futureOp, string("x".repeat(2 shl 20))))))
        large.validate()
        assertFailsWith<IllegalArgumentException> { validateDeclarations(listOf(large, large.copy(id = view.id))) }
        val deep = (1..80).fold(FactValue.Null as FactValue) { a, _ -> FactValue.ListValue(listOf(a)) }
        assertFailsWith<IllegalArgumentException> {
            future.copy(bindings = listOf(binding.copy(plan = ProjectionPlan(futureOp, deep)))).validate()
        }
    }

    @Test fun scopedBindingsExecuteAcrossTwoDifferentPhysicalInputProfiles() {
        val native = definition.copy(id = source.copy(namespace = "native.http"))
        val declaration = view.copy(bindings = listOf(binding, binding.copy(id = "native-request", source = native.id)))
        val expected = requireNotNull(javaClass.getResourceAsStream("/projection_applicability.json")).bufferedReader().use {
            JsonParser.parseReader(it).asJsonArray
        }
        for ((index, def) in listOf(definition, native).withIndex()) {
            val scope = if (index == 0) "snapshot:JVM" else "snapshot:native"
            val active = declaration.bindings[index].id
            val other = declaration.bindings[1 - index].id
            val statement = ProjectionApplicability(declaration.id, scope, mapOf(active to BindingApplicability.Applicable,
                other to BindingApplicability.Inapplicable("$scope contains only its selected input format")))
            assertEquals(expected[index], json.toJsonTree(ProjectionWire.applicability(statement)))
            validateApplicability(scope, listOf(declaration), listOf(statement))
            val local = FactRegistry(listOf(def))
            assertFailsWith<IllegalArgumentException> { compileProjection(declaration, local) }
            val cap = discoverScoped(declaration, local, scope, statement)
            assertTrue(cap.supported)
            assertEquals(active, cap.bindings.single { it.supported }.binding)
            val evaluator = compileScoped(declaration, local, scope, statement)
            val record = rows.first().copy(reference = rows.first().reference.copy(scope = scope, definition = def.id))
            assertEquals(record.reference, evaluator.project(active, record)?.source)
            assertFailsWith<IllegalArgumentException> { evaluator.project(active, rows.first()) }
            assertFailsWith<IllegalArgumentException> { evaluator.project(other, record) }
            val unknown = statement.copy(bindings = statement.bindings +
                (other to BindingApplicability.Unknown("input profile undetermined")))
            assertFalse(discoverScoped(declaration, local, scope, unknown).supported)
            assertFailsWith<IllegalArgumentException> { compileScoped(declaration, local, scope, unknown) }
            assertFailsWith<IllegalArgumentException> { compileScoped(declaration, local, "wrong", statement) }
        }
    }

    @Test fun absentPredicateSelectsOnlyRecordsWithoutTheRole() {
        fun predicate(op: String): PublishedProjection {
            val filter = obj("op" to string(op), "role" to string("attempt"))
            val plan = binding.plan.copy(parameters = params.copy(fields = params.fields +
                ("predicates" to FactValue.ListValue(listOf(filter)))))
            return view.copy(bindings = listOf(binding.copy(plan = plan)))
        }
        val eval = compileProjection(predicate("absent"), registry)
        assertEquals(rows.first().reference, eval.project(binding.id, rows.first())?.source)
        assertEquals(null, eval.project(binding.id, rows.last()))
        assertFailsWith<IllegalArgumentException> { compileProjection(predicate("missing-or-null"), registry) }
        assertEquals(view.id, assertFailsWith<ProjectionException.Missing> { resolveProjection(view.id, emptyList()) }.id)
    }

    @Test fun damagedPackageReportsMissingCatalogue() {
        val source = LegacyProjections::class.java
        val resource = source.name.replace('.', '/') + ".class"
        val bytes = requireNotNull(source.classLoader.getResourceAsStream(resource)).use { it.readBytes() }
        val loader = object : ClassLoader(source.classLoader) {
            fun isolated(): Class<*> = defineClass(source.name, bytes, 0, bytes.size)
            override fun getResource(name: String) =
                if (name.endsWith("/legacy_capabilities.json")) null else super.getResource(name)
        }
        val isolated = loader.isolated()
        val instance = isolated.getField("INSTANCE").get(null)
        val error = assertFailsWith<java.lang.reflect.InvocationTargetException> {
            isolated.getMethod("openCapabilities").invoke(instance)
        }
        assertEquals("Missing built-in projection catalogue", error.cause?.message)
    }

    @Test fun historicalContractsArePackagedWithoutEnginePolicyDrift() {
        val caps = LegacyProjections.openCapabilities().bufferedReader().use { JsonParser.parseReader(it).asJsonArray }
        assertEquals(4, caps.size())
        fun capability(namespace: String) = caps.map { it.asJsonObject }.single { it["id"].asJsonObject["namespace"].asString == namespace }
        val cypher = capability("graphite.compat.cypher.rust")
        assertEquals(17, cypher["sources"].asJsonArray.size())
        val explore = capability("graphite.compat.explore.native")
        assertEquals(22, explore["sources"].asJsonArray.size())
        assertEquals("serde-json-widen-f32-null-nonfinite", explore["contract"].asJsonObject["semantics"].asJsonObject["number"].asString)
    }

    @Test fun datasetSpecDistinguishesPresentEmptyInventoryFromAbsentAndPreservesUnknownProjections() {
        val base = object : FactDataset {
            override val scope = "s"
            override val baseBinding = "base"
            override val inventory = emptyList<FamilyInventory>()
            override val runs = emptyList<RunProvenance>()
            override val coverage = emptyList<CoverageClaim>()
            override fun records(family: DefinitionId) = emptySequence<FactRecord>()
        }
        assertTrue("qualification" !in FactWire.spec(base) && "projections" !in FactWire.spec(base))
        val extended = object : FactDataset by base {
            override val qualification = QualificationInventory(1u, QualificationCounts())
            override val projections = listOf(future)
        }
        assertTrue(base.qualificationItems().none())
        val applicable = ProjectionApplicability(future.id, base.scope, mapOf(binding.id to BindingApplicability.Applicable))
        val qualified = object : FactDataset by extended { override val projectionApplicability = listOf(applicable) }
        val statement = json.toJsonTree(FactWire.spec(qualified)).asJsonObject["projection_applicability"].asJsonArray.single().asJsonObject
        assertEquals("s", statement["scope"].asString)
        assertEquals("applicable", statement["bindings"].asJsonObject[binding.id].asJsonObject["status"].asString)
        val wire = json.toJsonTree(FactWire.spec(extended)).asJsonObject
        assertEquals(fixture["future"], wire["projections"].asJsonArray.single())
        assertEquals(7, wire["qualification"].asJsonObject["counts"].asJsonObject.size())
        assertFailsWith<IllegalArgumentException> { QualificationInventory(2u, QualificationCounts()).validate() }
        assertFailsWith<IllegalArgumentException> { QualificationCounts(runs = ULong.MAX_VALUE, claims = 1u).total() }
    }
}
