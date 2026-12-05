package io.johnsonlee.graphite.sootup

import com.google.gson.Gson
import io.johnsonlee.graphite.bytecode.ClassDeclarations
import io.johnsonlee.graphite.bytecode.classDescriptor
import io.johnsonlee.graphite.input.DependencyBodyScope
import io.johnsonlee.graphite.input.LoaderConfig
import io.johnsonlee.graphite.input.document
import io.johnsonlee.graphite.schema.CoverageClaim
import io.johnsonlee.graphite.schema.DefinitionId
import io.johnsonlee.graphite.schema.FactCoverage
import io.johnsonlee.graphite.schema.FactDefinition
import io.johnsonlee.graphite.schema.FactEmitter
import io.johnsonlee.graphite.schema.FactRecord
import io.johnsonlee.graphite.schema.FactRole
import io.johnsonlee.graphite.schema.FactType
import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.schema.QualificationEmitter
import io.johnsonlee.graphite.schema.RecordRef
import io.johnsonlee.graphite.schema.RunProvenance
import sootup.core.inputlocation.AnalysisInputLocation
import sootup.core.model.SootClass
import java.nio.file.Path
import java.nio.file.Files
import org.objectweb.asm.ClassReader
import org.objectweb.asm.tree.ClassNode

/** The shared resolution-view definition that analyzer extensions can depend on. */
val jvmResolutionContextId = DefinitionId("graphite.jvm", "ResolutionContext", "1")

private const val ORDINAL = "ordinal"
private const val CONTEXT = "context"
private const val DESCRIPTOR = "descriptor"
private const val OWNER = "owner"

internal object JvmDeclarations {
    private fun id(name: String) = DefinitionId("graphite.jvm", name, "1")
    private val text = FactRole(FactType.Scalar.STRING, true)
    val input = FactDefinition(id("ResolutionInput"), "One actual analysis input location in JVM class-resolution order.",
        mapOf(ORDINAL to FactRole(FactType.Scalar.U32, true), "source" to text, "sha256" to text, "role" to text),
        identity = listOf(ORDINAL))
    val context = FactDefinition(jvmResolutionContextId, "The ordered class-resolution inputs of this SootUp view.",
        mapOf("inputs" to FactRole(FactType.ListOf(FactType.RecordRef(input.id), ordered = true, allowDuplicates = true), true)),
        dependencies = setOf(input.id))
    val clazz = FactDefinition(id("ClassDeclaration"), "A resolved class declaration observed in a classfile or DEX header.",
        mapOf(CONTEXT to FactRole(FactType.RecordRef(context.id), true), "origin" to FactRole(FactType.RecordRef(input.id), false),
            DESCRIPTOR to text, "binary_name" to text, "header_format" to text),
        identity = listOf(CONTEXT, DESCRIPTOR), dependencies = setOf(input.id, context.id))
    val method = FactDefinition(id("MethodDeclaration"), "A declared method header, independently of call sites or body analysis.",
        mapOf(OWNER to FactRole(FactType.RecordRef(clazz.id), true), "name" to text, DESCRIPTOR to text),
        identity = listOf(OWNER, "name", DESCRIPTOR), dependencies = setOf(clazz.id))
}

/** Captures the already selected native declarations. No method body is opened to establish this inventory. */
internal class JvmProducerFacts(
    val emitter: FactEmitter, input: Path, locations: InputLocations, config: LoaderConfig,
    private val version: String?, foldConfigSha256: String?
) {
    private val options = buildOptions(config).toMutableMap()
    private val platformLocation = locations.platformLocation
    private val origins = mutableMapOf<AnalysisInputLocation, RecordRef>()
    val context = RecordRef(emitter.scope, JvmDeclarations.context.id, "resolution")
    private val qualification = (emitter as? QualificationEmitter)?.let { JvmQualifications(it, context) }
    private var classes = 0L
    private var methods = 0L
    private var missingHeaders = 0
    private val orderedDigests: List<String>
    private val sourceDomain = "class and method headers selected by this SootUp resolution view"

    init {
        listOf(JvmDeclarations.input, JvmDeclarations.context, JvmDeclarations.clazz, JvmDeclarations.method,
            JvmArtifacts.content, JvmArtifacts.origin).forEach(emitter::declare)
        emitter.expect(JvmDeclarations.input.id, locations.locations.size.toULong())
        emitter.expect(JvmArtifacts.origin.id, locations.locations.size.toULong())
        val artifacts = JvmArtifactInputs(emitter, input)
        artifacts.record(artifacts.primary)
        orderedDigests = locations.locations.mapIndexed { ordinal, location ->
            val name = locations.sources.getValue(location)
            val path = (location as? ParsedClassLocation)?.path ?: locations.externalPaths.getValue(location)
            val digest = artifacts.content(path).digest
            val ref = RecordRef(emitter.scope, JvmDeclarations.input.id, ordinal.toString())
            origins[location] = ref
            artifacts.origin(ref, path, locations.members[location])
            emitter.emit(FactRecord(ref, mapOf(ORDINAL to FactValue.U32(ordinal.toUInt()), "source" to FactValue.Text(name),
                "role" to FactValue.Text(locations.roleOf(location).name), "sha256" to FactValue.Text(digest))))
            "sha256:$digest"
        }
        emitter.expect(JvmDeclarations.context.id, 1u)
        val orderedInputs = locations.locations.map { FactValue.Ref(origins.getValue(it)) }
        emitter.emit(FactRecord(context, mapOf("inputs" to FactValue.ListValue(orderedInputs))))
        qualification?.orderedInputs(orderedInputs)
        options["primary_input_sha256"] = artifacts.primary.digest
        options["primary_input_content_domain"] = artifacts.primary.domain
        locations.dexApi?.let { options["dex_api"] = it.toString() }
        foldConfigSha256?.let { options["fold_config_sha256"] = it }
        claim(CoverageClaim(emitter.scope, JvmDeclarations.input.id, "analysis input locations", emptyMap(), FactCoverage.Complete))
    }

    fun begin(extensions: List<GraphiteExtension>) {
        options["extensions"] = Gson().toJson(extensions.map { it.javaClass.name })
        val run = RunProvenance(producer = "graphite-sootup", version = version?.takeIf { it.isNotBlank() && it != "unknown" },
            inputs = orderedDigests, options = options)
        if (qualification == null) emitter.addRun(run) else qualification.bindRun(run)
    }

    fun header(sootClass: SootClass, header: ClassDeclarations?, format: String, observedOrigin: Boolean) {
        if (platformLocation != null && sootClass.classSource.analysisInputLocation === platformLocation) {
            // The APK resource view and DEX name index cannot establish the selected platform class.
            val platform = selectedClassHeader(sootClass.classSource.sourcePath, sootClass.type.fullyQualifiedName)
            emitHeader(sootClass, platform, "jvm-classfile", true)
        } else emitHeader(sootClass, header, format, observedOrigin)
    }

    private fun emitHeader(sootClass: SootClass, header: ClassDeclarations?, format: String, observedOrigin: Boolean) {
        if (header == null) {
            missingHeaders++
            return
        }
        val owner = RecordRef(emitter.scope, JvmDeclarations.clazz.id, (classes++).toString())
        emitter.expect(JvmDeclarations.clazz.id, 1u)
        emitter.emit(FactRecord(owner, buildMap {
            put(CONTEXT, FactValue.Ref(context))
            if (observedOrigin) origins[sootClass.classSource.analysisInputLocation]?.let { put("origin", FactValue.Ref(it)) }
            put(DESCRIPTOR, FactValue.Text(classDescriptor(header.name)))
            put("binary_name", FactValue.Text(header.name))
            put("header_format", FactValue.Text(format))
        }))
        emitter.expect(JvmDeclarations.method.id, header.methods.size.toULong())
        for (method in header.methods) {
            val ref = RecordRef(emitter.scope, JvmDeclarations.method.id, (methods++).toString())
            emitter.emit(FactRecord(ref, mapOf(OWNER to FactValue.Ref(owner), "name" to FactValue.Text(method.name),
                DESCRIPTOR to FactValue.Text(method.descriptor))))
        }
    }

    fun finishHeaders() {
        val status = if (missingHeaders == 0) FactCoverage.Complete
            else FactCoverage.Partial(listOf("$missingHeaders unavailable class headers"))
        for (definition in listOf(JvmDeclarations.clazz, JvmDeclarations.method)) {
            claim(CoverageClaim(emitter.scope, definition.id, sourceDomain, emptyMap(), status))
        }
    }

    private fun claim(claim: CoverageClaim) {
        if (qualification == null) emitter.claim(claim) else qualification.claim(claim)
    }

    private fun buildOptions(config: LoaderConfig): Map<String, String> {
        val gson = Gson()
        val reachable = config.dependencyBodies as? DependencyBodyScope.Reachable
        return buildMap {
            put("include_libraries", config.includeLibraries.toString())
            put("include_packages", gson.toJson(config.includePackages))
            put("exclude_packages", gson.toJson(config.excludePackages))
            put("library_filters", gson.toJson(config.libraryFilters))
            put("interprocedural_dataflow", config.interproceduralDataflow.toString())
            put("extract_annotations", config.extractAnnotations.toString())
            put("cross_method_functional_dispatch", config.trackCrossMethodFunctionalDispatch.toString())
            put("build_call_graph", config.buildCallGraph.toString())
            put("call_graph_algorithm", config.callGraphAlgorithm.name)
            put("dependency_artifacts", gson.toJson(config.dependencyBodies.artifacts))
            put("dependency_packages", gson.toJson(config.dependencyBodies.packages))
            reachable?.let {
                put("dependency_reachable", it.maxClasses.toString())
                put("dependency_roots", gson.toJson(it.roots))
            }
            put("fold_rules", gson.toJson(config.folding?.rules.orEmpty().map { it.document() }))
        }
    }
}

/** Read the class file supplied by the winning input location, excluding executable code. */
internal fun selectedClassHeader(path: Path, binaryName: String): ClassDeclarations? {
    if (!Files.isRegularFile(path)) return null
    val node = ClassNode()
    Files.newInputStream(path).use { input ->
        val reader = ClassReader(input)
        require(reader.className == binaryName.replace('.', '/')) { "Selected class header does not name $binaryName" }
        reader.accept(node, ClassReader.SKIP_CODE or ClassReader.SKIP_DEBUG or ClassReader.SKIP_FRAMES)
    }
    return ClassDeclarations.from(node)
}
