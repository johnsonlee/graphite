package io.johnsonlee.graphite.webgraph

import com.google.gson.JsonParser
import io.johnsonlee.graphite.core.BranchScope
import io.johnsonlee.graphite.core.CallEdge
import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.ControlFlowEdge
import io.johnsonlee.graphite.core.DataFlowEdge
import io.johnsonlee.graphite.core.Edge
import io.johnsonlee.graphite.core.ResourceEdge
import io.johnsonlee.graphite.core.TypeEdge
import io.johnsonlee.graphite.core.LocalDefinition
import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.cypher.query
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.graph.MethodPattern
import io.johnsonlee.graphite.input.LoaderConfig
import io.johnsonlee.graphite.sootup.JavaProjectLoader
import it.unimi.dsi.fastutil.ints.IntOpenHashSet
import java.io.Closeable
import java.io.BufferedInputStream
import java.io.DataInputStream
import java.nio.file.Files
import java.nio.file.Path
import java.security.MessageDigest
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import java.util.jar.JarFile
import kotlin.io.path.fileSize
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertTrue

private const val FOUR_GIB_BYTES = 4L * 1024L * 1024L * 1024L
private const val RECORD_PROPERTY = "large.corpus.record"
private const val MAPPED_LOAD_SAMPLE_COUNT = 5
private val correctnessOnly get() = java.lang.Boolean.getBoolean("graphite.correctness.only")
private fun phaseStart(): Long = if (correctnessOnly) 0L else System.nanoTime()
private const val CALL_SITE_INDEX_FILE = "graph.callsite-string-index"
private const val BRANCH_DEFINITIONS_FILE = "graph.branchdefs"
private const val METADATA_FILE = "graph.metadata"

private fun sha256(path: Path): String {
    val digest = MessageDigest.getInstance("SHA-256")
    Files.newInputStream(path).use { input ->
        val buffer = ByteArray(DEFAULT_BUFFER_SIZE)
        while (true) {
            val read = input.read(buffer)
            if (read < 0) break
            digest.update(buffer, 0, read)
        }
    }
    return digest.digest().joinToString("") { "%02x".format(it) }
}

private class DefinitionFingerprint(
    val scopes: Long,
    val sideDefinitions: Long,
    val scopeDigest: ByteArray,
    val tables: Long,
    val tableDefinitions: Long,
    val tableDigest: ByteArray
) {
    override fun equals(other: Any?): Boolean = other is DefinitionFingerprint &&
        scopes == other.scopes && sideDefinitions == other.sideDefinitions && scopeDigest.contentEquals(other.scopeDigest) &&
        tables == other.tables && tableDefinitions == other.tableDefinitions && tableDigest.contentEquals(other.tableDigest)

    override fun hashCode(): Int = scopeDigest.contentHashCode() * 31 + tableDigest.contentHashCode()

    override fun toString(): String =
        "DefinitionFingerprint(scopes=$scopes, sideDefinitions=$sideDefinitions, scopeDigest=${hex(scopeDigest)}, " +
            "tables=$tables, tableDefinitions=$tableDefinitions, tableDigest=${hex(tableDigest)})"

    private fun hex(bytes: ByteArray): String = bytes.joinToString("") { "%02x".format(it) }
}

/** Growable list of 64-bit hashes whose sorted content is digested with SHA-256. */
private class LongArrayBuilder {
    private var values = LongArray(1024)
    var size = 0
        private set

    fun add(value: Long) {
        if (size == values.size) values = values.copyOf(size * 2)
        values[size++] = value
    }

    fun canonicalDigest(): ByteArray {
        val sorted = values.copyOf(size)
        sorted.sort()
        val digest = MessageDigest.getInstance("SHA-256")
        val buffer = java.nio.ByteBuffer.allocate(Long.SIZE_BYTES)
        for (value in sorted) {
            buffer.clear()
            buffer.putLong(value)
            digest.update(buffer.array())
        }
        return digest.digest()
    }
}

data class CorpusBaseline(
    val id: String,
    val coordinate: String,
    val jarProperty: String,
    val sha256: String,
    val jarBytes: Long,
    val classCount: Long,
    val nodeCount: Long,
    val sourceEdgeCount: Long,
    val persistedEdgeCount: Long,
    val methodCount: Long,
    val callSiteCount: Long,
    val maxPipelineMillis: Long,
    // A lossless product must still reproduce the historical number of distinct (from, to) pairs.
    val legacyArcCount: Long? = null
)

/**
 * Counts measured on SootUp 3.0.1, whose type assigner gives every local a concrete type where 2.0.0
 * left `unknown`: node, edge, method and call-site counts are identical to the 2.0.0 build, and only
 * the string table, hence the persisted size, grows (Tika +6,166, Hive +3,870, Kotlin compiler
 * +10,705 bytes). With call-site ordinals, the `graph.callsite-ordinals` sidecar adds eight bytes
 * per call site, a 44-byte header, 36 bytes of index per block of 256 call sites (the block's first
 * node id and the SHA-256 of its entries, so a mapped graph proves a block on its first touch rather
 * than hash the whole sidecar per mapping) and the 36-byte binding at the end of `graph.metadata`
 * (Tika +8,190,900, Hive +11,754,172, Kotlin compiler +7,512,796 bytes), again with every count unchanged.
 * The declared-type table keeps every array dimension of a method's parameter and return types, so
 * methods whose keys collided on the flattened rendering are distinct again: Tika +64 methods
 * (312,788 -> 312,852), Hive +27 (404,016 -> 404,043), Kotlin compiler unchanged; nodes, edges and
 * call sites are unchanged (`docs/declared-types-corpus-identity-audit.md`). Methods are then keyed
 * by their complete identity (`MethodDescriptor.identity`, the signature plus the return type), so a
 * bridge is counted beside the covariant override it delegates to instead of replacing it: Tika
 * +5,133 (312,852 -> 317,985), Hive +48,464 (404,043 -> 452,507), Kotlin compiler +14,959
 * (249,669 -> 264,628); nodes, edges and call sites are unchanged again (Attempt311). A static
 * field reference is then the field of the class that declares it, by the JVM's field resolution,
 * so a field javac spells through a subclass or an implementing class (`Textifier.OPCODES` for
 * `Printer`'s, `ElementType.CLASS_KEYWORD` for the interface's) is one node with the declaration
 * it reads: Tika -558 nodes (3,901,103 -> 3,900,545), Hive -761 (5,992,914 -> 5,992,153), Kotlin
 * compiler -550 (3,292,214 -> 3,291,664); edges, methods and call sites are unchanged (PR #193,
 * review of the static-field dataflow identity).
 */
internal object LargeCorpusBaselines {
    // Add only independently reviewed exact product-identity/corpus expectations here.
    // An unapproved graph change must fail the historical counts; entries are keyed by the exact
    // product identity (v2) of the reviewed head.
    const val LEGACY_PRODUCT = "29249fd7f37ee3018b818fd23b930c6b8485a0a37c06ec2febd987d93de3c89d"
    const val LOSSLESS_PRODUCT = "fdfc827ce9ef4f6c470cb84093d5bbc99ef7e6f7cf1b2d9a262184b21aedf46c"
    private val approvedCounts = mapOf(
        // Keep the exact pre-migration base pinned when the feature later changes the JUnit defaults.
        (LEGACY_PRODUCT to "tika") to ApprovedCorpusCounts(3_900_545, 4_510_016, 4_353_588, 317_985, 1_006_172),
        (LEGACY_PRODUCT to "hive") to ApprovedCorpusCounts(5_992_153, 6_597_267, 6_376_682, 452_507, 1_443_886),
        (LEGACY_PRODUCT to "kotlin-compiler") to ApprovedCorpusCounts(3_291_664, 3_906_617, 3_785_858, 264_628, 922_876),
        // #247. Source census on the pinned JARs, collapsing only identical relationships.
        // Keep the old arc totals as a second, independent invariant for the approved product.
        (LOSSLESS_PRODUCT to "tika") to
            ApprovedCorpusCounts(3_900_545, 4_510_016, 4_407_617, 317_985, 1_006_172, legacyArcCount = 4_353_588),
        (LOSSLESS_PRODUCT to "hive") to
            ApprovedCorpusCounts(5_992_153, 6_597_267, 6_457_747, 452_507, 1_443_886, legacyArcCount = 6_376_682),
        (LOSSLESS_PRODUCT to "kotlin-compiler") to
            ApprovedCorpusCounts(3_291_664, 3_906_617, 3_840_026, 264_628, 922_876, legacyArcCount = 3_785_858),
        // PR #174 (head e6f122d, the code of 6d0104e rebased onto main 52df93e): declared-type member keys keep every array dimension, so methods whose
        // keys collided on the flattened rendering are distinct again (Tika +64, Hive +27), and methods
        // are keyed by their complete identity (signature plus return type), so a bridge is counted
        // beside the covariant override it delegates to (Tika +5,133, Hive +48,464, Kotlin compiler
        // +14,959; Attempt311). Nodes, edges and call sites are unchanged in all three corpora.
        ("b94430b5ec2f971b4ec6037ed72841c688e08b7c9a7be12c11de22d72299732c" to "tika") to
            ApprovedCorpusCounts(
                nodes = 3_901_103, sourceEdges = 4_510_016, persistedEdges = 4_353_588,
                methods = 317_985, callSites = 1_006_172
            ),
        ("b94430b5ec2f971b4ec6037ed72841c688e08b7c9a7be12c11de22d72299732c" to "hive") to
            ApprovedCorpusCounts(
                nodes = 5_992_914, sourceEdges = 6_597_267, persistedEdges = 6_376_682,
                methods = 452_507, callSites = 1_443_886
            ),
        ("b94430b5ec2f971b4ec6037ed72841c688e08b7c9a7be12c11de22d72299732c" to "kotlin-compiler") to
            ApprovedCorpusCounts(
                nodes = 3_292_214, sourceEdges = 3_906_617, persistedEdges = 3_785_858,
                methods = 264_628, callSites = 922_876
            ),
        // PR #193 (ac7df2b3): resolving static fields to their declarations merges 558 Tika, 761 Hive
        // and 550 Kotlin compiler nodes. Whole-JAR checks in CI run 41738605252 confirmed all five counts.
        ("26a030f6e3be700397d2979d87cae0dc62d73d107ff15a11084600dd96c57989" to "tika") to
            ApprovedCorpusCounts(
                nodes = 3_900_545, sourceEdges = 4_510_016, persistedEdges = 4_353_588,
                methods = 317_985, callSites = 1_006_172
            ),
        ("26a030f6e3be700397d2979d87cae0dc62d73d107ff15a11084600dd96c57989" to "hive") to
            ApprovedCorpusCounts(
                nodes = 5_992_153, sourceEdges = 6_597_267, persistedEdges = 6_376_682,
                methods = 452_507, callSites = 1_443_886
            ),
        ("26a030f6e3be700397d2979d87cae0dc62d73d107ff15a11084600dd96c57989" to "kotlin-compiler") to
            ApprovedCorpusCounts(
                nodes = 3_291_664, sourceEdges = 3_906_617, persistedEdges = 3_785_858,
                methods = 264_628, callSites = 922_876
            ),
        // PR #193 after merging #194 (8ca97ecc): run 41764623126 confirms the same whole-JAR counts.
        ("28eabd41c03937e579d3c5117918a723c2d3634a15282fb48be3d54452d7e4a3" to "tika") to
            ApprovedCorpusCounts(
                nodes = 3_900_545, sourceEdges = 4_510_016, persistedEdges = 4_353_588,
                methods = 317_985, callSites = 1_006_172
            ),
        ("28eabd41c03937e579d3c5117918a723c2d3634a15282fb48be3d54452d7e4a3" to "hive") to
            ApprovedCorpusCounts(
                nodes = 5_992_153, sourceEdges = 6_597_267, persistedEdges = 6_376_682,
                methods = 452_507, callSites = 1_443_886
            ),
        ("28eabd41c03937e579d3c5117918a723c2d3634a15282fb48be3d54452d7e4a3" to "kotlin-compiler") to
            ApprovedCorpusCounts(
                nodes = 3_291_664, sourceEdges = 3_906_617, persistedEdges = 3_785_858,
                methods = 264_628, callSites = 922_876
            ),
        // PR #193 after merging #197 (fa7e38d1): run 41824455946 confirms the same whole-JAR counts.
        ("97e9ed053cde34a6607dc92858062c3b0a7a1346a2798fab584745b9c835c349" to "tika") to
            ApprovedCorpusCounts(
                nodes = 3_900_545, sourceEdges = 4_510_016, persistedEdges = 4_353_588,
                methods = 317_985, callSites = 1_006_172
            ),
        ("97e9ed053cde34a6607dc92858062c3b0a7a1346a2798fab584745b9c835c349" to "hive") to
            ApprovedCorpusCounts(
                nodes = 5_992_153, sourceEdges = 6_597_267, persistedEdges = 6_376_682,
                methods = 452_507, callSites = 1_443_886
            ),
        ("97e9ed053cde34a6607dc92858062c3b0a7a1346a2798fab584745b9c835c349" to "kotlin-compiler") to
            ApprovedCorpusCounts(
                nodes = 3_291_664, sourceEdges = 3_906_617, persistedEdges = 3_785_858,
                methods = 264_628, callSites = 922_876
            ),
        // PR #193 after dependency completeness fixes (4e078e1a): run 41963895331 confirms the same whole-JAR counts.
        ("91c9cf4b5151841b7f502f0e808e1e3fd75f5760cbadf177536a8f131db70d7b" to "tika") to
            ApprovedCorpusCounts(
                nodes = 3_900_545, sourceEdges = 4_510_016, persistedEdges = 4_353_588,
                methods = 317_985, callSites = 1_006_172
            ),
        ("91c9cf4b5151841b7f502f0e808e1e3fd75f5760cbadf177536a8f131db70d7b" to "hive") to
            ApprovedCorpusCounts(
                nodes = 5_992_153, sourceEdges = 6_597_267, persistedEdges = 6_376_682,
                methods = 452_507, callSites = 1_443_886
            ),
        ("91c9cf4b5151841b7f502f0e808e1e3fd75f5760cbadf177536a8f131db70d7b" to "kotlin-compiler") to
            ApprovedCorpusCounts(
                nodes = 3_291_664, sourceEdges = 3_906_617, persistedEdges = 3_785_858,
                methods = 264_628, callSites = 922_876
            ),
        // PR #193 after merging #199 and #201 (4f9988de): run 42005295724 confirms the same whole-JAR counts.
        ("8bf93d3eb24e0dd42006a7e2f77a6082fd1b814b3f2d9a513ec40a7e88071b50" to "tika") to
            ApprovedCorpusCounts(
                nodes = 3_900_545, sourceEdges = 4_510_016, persistedEdges = 4_353_588,
                methods = 317_985, callSites = 1_006_172
            ),
        ("8bf93d3eb24e0dd42006a7e2f77a6082fd1b814b3f2d9a513ec40a7e88071b50" to "hive") to
            ApprovedCorpusCounts(
                nodes = 5_992_153, sourceEdges = 6_597_267, persistedEdges = 6_376_682,
                methods = 452_507, callSites = 1_443_886
            ),
        ("8bf93d3eb24e0dd42006a7e2f77a6082fd1b814b3f2d9a513ec40a7e88071b50" to "kotlin-compiler") to
            ApprovedCorpusCounts(
                nodes = 3_291_664, sourceEdges = 3_906_617, persistedEdges = 3_785_858,
                methods = 264_628, callSites = 922_876
            ),
        // PR #193 after merging #203 (a7759713): run 42025460049 confirms the same whole-JAR counts.
        ("91c5f098cd78ea13d9e57d28f7e475a60fb9c83b23b37c3d584361ed85656307" to "tika") to
            ApprovedCorpusCounts(
                nodes = 3_900_545, sourceEdges = 4_510_016, persistedEdges = 4_353_588,
                methods = 317_985, callSites = 1_006_172
            ),
        ("91c5f098cd78ea13d9e57d28f7e475a60fb9c83b23b37c3d584361ed85656307" to "hive") to
            ApprovedCorpusCounts(
                nodes = 5_992_153, sourceEdges = 6_597_267, persistedEdges = 6_376_682,
                methods = 452_507, callSites = 1_443_886
            ),
        ("91c5f098cd78ea13d9e57d28f7e475a60fb9c83b23b37c3d584361ed85656307" to "kotlin-compiler") to
            ApprovedCorpusCounts(
                nodes = 3_291_664, sourceEdges = 3_906_617, persistedEdges = 3_785_858,
                methods = 264_628, callSites = 922_876
            )
    )

    fun forProduct(corpus: String, productIdentity: String?): CorpusBaseline {
        val baseline = when (corpus) {
            "tika" -> tika
            "hive" -> hive
            "kotlin-compiler" -> kotlinCompiler
            else -> error("Unknown whole-JAR corpus: $corpus")
        }
        return applyApprovedCounts(baseline, productIdentity, approvedCounts)
    }

    val tika = CorpusBaseline(
        id = "tika",
        coordinate = "org.apache.tika:tika-app:2.9.2",
        jarProperty = "tika.jar.path",
        sha256 = "87e06f88c801fcb2beae5f15e707241edb14da468a154ad78be4e31ff982c3da",
        jarBytes = 60_900_523,
        classCount = 33_128,
        nodeCount = 3_900_545,
        sourceEdgeCount = 4_510_016,
        persistedEdgeCount = 4_407_617,
        legacyArcCount = 4_353_588,
        methodCount = 317_985,
        callSiteCount = 1_006_172,
        maxPipelineMillis = 120_000
    )
    val hive = CorpusBaseline(
        id = "hive",
        coordinate = "org.apache.hive:hive-exec:4.0.0",
        jarProperty = "hive.jar.path",
        sha256 = "232d67c5d2ff54806944bb5b7402eaf1ebb81f11dbe4fd51bc5604a8e0c0bdad",
        jarBytes = 84_163_106,
        classCount = 38_999,
        nodeCount = 5_992_153,
        sourceEdgeCount = 6_597_267,
        persistedEdgeCount = 6_457_747,
        legacyArcCount = 6_376_682,
        methodCount = 452_507,
        callSiteCount = 1_443_886,
        maxPipelineMillis = 180_000
    )
    val kotlinCompiler = CorpusBaseline(
        id = "kotlin-compiler",
        coordinate = "org.jetbrains.kotlin:kotlin-compiler-embeddable:2.0.21",
        jarProperty = "kotlin.compiler.jar.path",
        sha256 = "9fa8cdd1de0dccffe154c997d423ec6b5f53cd6d9177e3a77a9b0de03fb1bc81",
        jarBytes = 58_272_093,
        classCount = 24_941,
        nodeCount = 3_291_664,
        sourceEdgeCount = 3_906_617,
        persistedEdgeCount = 3_840_026,
        legacyArcCount = 3_785_858,
        methodCount = 264_628,
        callSiteCount = 922_876,
        maxPipelineMillis = 120_000
    )
}

/** Only graph totals can be approved; fixture identity and readback invariants are never overridden. */
internal data class ApprovedCorpusCounts(
    val nodes: Long,
    val sourceEdges: Long,
    val persistedEdges: Long,
    val methods: Long,
    val callSites: Long,
    val legacyArcCount: Long? = null
) {
    init {
        require(listOf(nodes, sourceEdges, persistedEdges, methods, callSites).all { it >= 0 })
        if (legacyArcCount != null) require(legacyArcCount in 0 until persistedEdges && persistedEdges <= sourceEdges)
    }
}

internal fun applyApprovedCounts(
    baseline: CorpusBaseline,
    productIdentity: String?,
    approvals: Map<Pair<String, String>, ApprovedCorpusCounts>
): CorpusBaseline {
    if (productIdentity == null) return baseline
    require(productIdentity.matches(Regex("[0-9a-f]{64}"))) { "Invalid product identity" }
    val counts = approvals[productIdentity to baseline.id] ?: return baseline
    return baseline.copy(
        nodeCount = counts.nodes,
        sourceEdgeCount = counts.sourceEdges,
        persistedEdgeCount = counts.persistedEdges,
        methodCount = counts.methods,
        callSiteCount = counts.callSites,
        legacyArcCount = counts.legacyArcCount
    )
}

private data class GateMeasurement(
    val nodes: Long,
    val sourceEdges: Long,
    val persistedEdges: Long,
    val methods: Long,
    val callSites: Long,
    val persistedBytes: Long,
    val callSiteIndexBytes: Long,
    val branchDefinitionBytes: Long,
    val branchDefinitionsMillis: Long,
    /** Synthetic members with a stable identity (the `GRS` section of `graph.metadata`), restored by the mapped graph. */
    val syntheticIdentities: Long,
    val productionIndexPrepared: Boolean,
    val buildMillis: Long,
    val saveMillis: Long,
    val mappedLoadSampleCount: Int,
    val mappedLoadMinMillis: Long,
    val mappedLoadMillis: Long,
    val mappedLoadMaxMillis: Long,
    val queryMillis: Long,
    val pipelineMillis: Long,
    val peakHeapBytes: Long
)

internal class LargeCorpusValidation(private val baseline: CorpusBaseline) {
    /** One analysis session per input. Old products keep their shipped writer; incomplete new APIs fail the gate. */
    class ProductionBuild(private val input: Path, private val inputHash: String) : AutoCloseable {
        private val loader = JavaProjectLoader(LoaderConfig(
            buildCallGraph = false, extractAnnotations = false, trackCrossMethodFunctionalDispatch = false))
        private val factory = GraphStore::class.java.methods.singleOrNull { it.name == "newFactSession" && it.parameterCount == 0 }
        private var session: AutoCloseable? = null

        fun load(): Graph {
            val modes = loader.javaClass.methods.filter { it.name == "loadFacts" }
            if (factory == null) {
                val emitterPresent = try {
                    Class.forName("io.johnsonlee.graphite.schema.FactEmitter", false, loader.javaClass.classLoader)
                    true
                } catch (_: ClassNotFoundException) { false }
                require(modes.isEmpty() && !emitterPresent) { "Fact producer is present without its session factory" }
                return loader.load(input)
            }
            val emitter = Class.forName("io.johnsonlee.graphite.schema.FactEmitter")
            val load = loader.javaClass.getMethod("loadFacts", Path::class.java, emitter, String::class.java, String::class.java)
            val active = invoke(factory, GraphStore) as AutoCloseable
            session = active
            return invoke(load, loader, input, active, loader.javaClass.`package`.implementationVersion, null) as Graph
        }

        fun save(graph: Graph, output: Path): Boolean {
            if (factory == null) return saveWithProductionCallSiteIndex(graph, output)
            val active = checkNotNull(session) { "A fact-bearing graph must be built in its production session" }
            val save = GraphStore::class.java.getMethod("saveBuild", Graph::class.java, factory.returnType,
                Path::class.java, String::class.java)
            invoke(save, GraphStore, graph, active, output, null)
            return true
        }

        fun expectedFacts(output: Path) = SavedFacts(input, inputHash, output, factory != null)

        override fun close() { session?.close() }

        private fun invoke(method: java.lang.reflect.Method, receiver: Any, vararg args: Any?): Any? = try {
            method.invoke(receiver, *args)
        } catch (failure: java.lang.reflect.InvocationTargetException) {
            throw failure.targetException
        }

        /** Uses the shipped production overload when present while remaining source-compatible with main. */
        private fun saveWithProductionCallSiteIndex(graph: Graph, output: Path): Boolean {
            val productionSave = GraphStore::class.java.methods.singleOrNull { method ->
                method.name == "save" && method.parameterTypes.contentEquals(
                    arrayOf(Graph::class.java, Path::class.java, Integer.TYPE, java.lang.Boolean.TYPE)
                )
            }
            if (productionSave == null) {
                GraphStore.save(graph, output)
                return false
            }
            productionSave.invoke(GraphStore, graph, output, 2, true)
            return true
        }
    }

    /** Original input bytes can be deleted before these harness-only checks execute. */
    data class SavedFacts(val input: Path, val inputHash: String, val output: Path, val expected: Boolean) {
        fun verify() {
            if (!expected) {
                check(Files.notExists(output.resolve("graph.facts.catalog.json"))) { "Unexpected fact catalog: $output" }
                return
            }
            val bytes = Files.readAllBytes(output.resolve("graph.facts.catalog.json"))
            val digest = MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) }
            check(Files.readString(output.resolve("graph.facts.catalog.sha256")) == "$digest\n")
            val spec = JsonParser.parseString(bytes.toString(Charsets.UTF_8)).asJsonObject.getAsJsonObject("spec")
            val counts = spec.getAsJsonArray("families").map { it.asJsonObject }.filter {
                it.getAsJsonObject("definition").getAsJsonObject("id").get("namespace").asString == "graphite.jvm"
            }.associate { it.getAsJsonObject("definition").getAsJsonObject("id").get("name").asString to it.get("count").asLong }
            check(counts.getValue("ResolutionContext") == 1L)
            for (family in listOf("ResolutionInput", "ClassDeclaration", "MethodDeclaration")) check(counts.getValue(family) > 0)
            val run = spec.getAsJsonArray("runs").single { it.asJsonObject.get("producer").asString == "graphite-sootup" }.asJsonObject
            val primary = run.getAsJsonObject("options").get("primary_input_sha256").asString
            check(primary == inputHash && run.getAsJsonArray("inputs").any { it.asString == "sha256:$primary" })
            println("PRODUCER_FACTS\t$input\t$digest\t$counts")
        }

    }

    fun verify() {
        val jar = fixtureJar()
        assertEquals(baseline.jarBytes, jar.fileSize(), "Unexpected artifact size for ${baseline.coordinate}")
        assertEquals(baseline.sha256, sha256(jar), "Unexpected artifact checksum for ${baseline.coordinate}")
        JarFile(jar.toFile()).use { archive ->
            assertEquals(baseline.classCount, archive.entries().asSequence().count { it.name.endsWith(".class") }.toLong())
        }
        assertTrue(
            Runtime.getRuntime().maxMemory() <= FOUR_GIB_BYTES,
            "Gate must run with at most 4 GiB heap; maxMemory=${Runtime.getRuntime().maxMemory()}"
        )

        val measurement = PeakHeapSampler().use { sampler -> runPipeline(jar, sampler) }
        if (correctnessOnly) {
            println("CORRECTNESS_PASS\tlarge-corpus\t${baseline.id}\tnodes=${measurement.nodes}" +
                "\tsourceEdges=${measurement.sourceEdges}\tpersistedEdges=${measurement.persistedEdges}" +
                "\tmethods=${measurement.methods}\tcallSites=${measurement.callSites}")
        } else println(measurement.baselineLine(baseline))

        assertEquals(baseline.nodeCount, measurement.nodes, "Node baseline changed for ${baseline.id}")
        assertEquals(baseline.sourceEdgeCount, measurement.sourceEdges, "Source edge baseline changed for ${baseline.id}")
        assertEquals(
            baseline.persistedEdgeCount,
            measurement.persistedEdges,
            "Persisted edge baseline changed for ${baseline.id}"
        )
        assertEquals(baseline.methodCount, measurement.methods, "Method baseline changed for ${baseline.id}")
        assertEquals(baseline.callSiteCount, measurement.callSites, "Call-site baseline changed for ${baseline.id}")
        if (!correctnessOnly && !java.lang.Boolean.getBoolean(RECORD_PROPERTY)) {
            assertTrue(
                measurement.pipelineMillis <= baseline.maxPipelineMillis,
                "${baseline.id} pipeline took ${measurement.pipelineMillis} ms; ceiling=${baseline.maxPipelineMillis} ms"
            )
        }
    }

    private fun fixtureJar(): Path {
        val configured = System.getProperty(baseline.jarProperty)
        require(!configured.isNullOrBlank()) { "Missing -D${baseline.jarProperty}=<path>" }
        return Path.of(configured).also { require(Files.isRegularFile(it)) { "Fixture JAR not found at $it" } }
    }

    private fun runPipeline(jar: Path, sampler: PeakHeapSampler): GateMeasurement {
        val root = Files.createTempDirectory("graphite-${baseline.id}-gate")
        val output = root.resolve("graph")
        val build = ProductionBuild(jar, baseline.sha256)
        var sourceGraph: Graph? = null
        var loadedGraph: Graph? = null
        try {
            val buildStart = phaseStart()
            sourceGraph = build.load()
            val buildMillis = elapsedMillis(buildStart)

            // Capture truth before handing the graph to the writer. No product codec or on-disk flag selects the policy.
            val edgeCounts = EdgeCounts.source(sourceGraph, baseline)
            val saveStart = phaseStart()
            val productionIndexPrepared = build.save(sourceGraph, output)
            val saveMillis = elapsedMillis(saveStart)
            build.expectedFacts(output).verify()
            val callSiteIndex = output.resolve(CALL_SITE_INDEX_FILE)
            val callSiteIndexBytes = if (Files.isRegularFile(callSiteIndex)) Files.size(callSiteIndex) else 0L
            if (productionIndexPrepared) {
                assertTrue(callSiteIndexBytes > 0L, "Production save must persist the CallSite index")
            } else {
                assertEquals(0L, callSiteIndexBytes, "Legacy base unexpectedly persisted a CallSite index")
            }

            val nodes = sourceGraph.nodes(Node::class.java).count().toLong()
            val expectedIdentities = sourceGraph.syntheticIdentities()
            assertTrue(expectedIdentities.isNotEmpty(), "A large corpus has synthetic members for ${baseline.id}")
            val methods = sourceGraph.methodCount() ?: sourceGraph.methods(MethodPattern()).count().toLong()
            val callSites = sourceGraph.nodes(CallSiteNode::class.java).count().toLong()
            val expectedPropertyRows = sourceGraph.query(PROPERTY_QUERY).rows
            val expectedRelationshipRows = sourceGraph.query(RELATIONSHIP_QUERY).rows
            val expectedIndexedRows = sourceGraph.query(CALL_SITE_INDEX_QUERY).rows
            assertTrue(expectedPropertyRows.isNotEmpty(), "Property query must cover ${baseline.id}")
            assertTrue(expectedRelationshipRows.isNotEmpty(), "Relationship query must cover ${baseline.id}")
            val expectedDefinitions = definitionFingerprint(sourceGraph)
            val expectedPositions = positionalDefinitionDigest(
                sourceGraph.branchScopes().map { scope -> scope.trueDefinitions to scope.falseDefinitions }
            )
            closeQuietly(sourceGraph)
            sourceGraph = null

            val mappedLoadSamples = LongArray(MAPPED_LOAD_SAMPLE_COUNT)
            repeat(MAPPED_LOAD_SAMPLE_COUNT) { index ->
                val loadStart = phaseStart()
                val sampleGraph = GraphStore.loadMapped(output)
                mappedLoadSamples[index] = elapsedMillis(loadStart)
                if (index == mappedLoadSamples.lastIndex) {
                    loadedGraph = sampleGraph
                } else {
                    closeQuietly(sampleGraph)
                }
            }
            val mappedLoadMillis = mappedLoadSamples.sorted()[mappedLoadSamples.size / 2]
            val queryGraph = checkNotNull(loadedGraph) { "Mapped graph sample was not retained" }

            val queryStart = phaseStart()
            val loadedCallSites = queryGraph.query(CALL_SITE_COUNT_QUERY)
            val loadedPropertyRows = queryGraph.query(PROPERTY_QUERY).rows
            val loadedRelationshipRows = queryGraph.query(RELATIONSHIP_QUERY).rows
            val loadedIndexedRows = queryGraph.query(CALL_SITE_INDEX_QUERY).rows
            val queryMillis = elapsedMillis(queryStart)
            val mappedCallSites = (loadedCallSites.rows.single()["count"] as Number).toLong()
            val mappedNodes = queryGraph.nodeCount(Node::class.java)
                ?: queryGraph.nodes(Node::class.java).count().toLong()
            val mappedMethods = queryGraph.methodCount() ?: queryGraph.methods(MethodPattern()).count().toLong()
            val mappedEdges = queryGraph.edgeCount()
                ?: queryGraph.nodes(Node::class.java).sumOf { node -> queryGraph.outgoing(node.id).count().toLong() }
            assertEquals(nodes, mappedNodes, "Mapped graph must preserve node count for ${baseline.id}")
            assertEquals(callSites, mappedCallSites, "Mapped query must preserve call-site count for ${baseline.id}")
            assertEquals(methods, mappedMethods, "Mapped graph must preserve method count for ${baseline.id}")
            assertEquals(expectedPropertyRows, loadedPropertyRows, "Mapped graph must preserve node properties")
            assertEquals(expectedRelationshipRows, loadedRelationshipRows, "Mapped graph must preserve relationships")
            assertEquals(expectedIndexedRows, loadedIndexedRows, "Mapped graph must preserve indexed CallSite results")
            assertEquals(
                edgeCounts.persisted,
                mappedEdges,
                "Mapped graph must preserve the source graph's persistable edge count for ${baseline.id}"
            )
            edgeCounts.verify(queryGraph, baseline)
            // First branch-definition access on the mapped graph: reads and verifies the sidecar, materialises
            // every scope and table. Timed and reported separately; it is not part of the pipeline sum.
            val branchDefinitionsStart = phaseStart()
            val mappedDefinitions = definitionFingerprint(queryGraph)
            val branchDefinitionsMillis = elapsedMillis(branchDefinitionsStart)
            assertEquals(expectedDefinitions, mappedDefinitions, "Mapped graph must restore the source graph's definitions")
            val branchDefinitionBytes =
                verifyBranchDefinitions(output, queryGraph, mappedDefinitions, expectedPositions, nodes.toInt())
            assertEquals(expectedIdentities, queryGraph.syntheticIdentities(), "Mapped graph must restore synthetic identities")

            val persistedBytes = Files.walk(output).use { entries ->
                entries.filter { path ->
                    Files.isRegularFile(path) && path.fileName.toString() != CALL_SITE_INDEX_FILE
                }.mapToLong(Files::size).sum()
            }
            sampler.sample()
            return GateMeasurement(
                nodes = nodes,
                sourceEdges = edgeCounts.logical,
                persistedEdges = mappedEdges,
                methods = methods,
                callSites = callSites,
                persistedBytes = persistedBytes,
                callSiteIndexBytes = callSiteIndexBytes,
                branchDefinitionBytes = branchDefinitionBytes,
                branchDefinitionsMillis = branchDefinitionsMillis,
                syntheticIdentities = expectedIdentities.size.toLong(),
                productionIndexPrepared = productionIndexPrepared,
                buildMillis = buildMillis,
                saveMillis = saveMillis,
                mappedLoadSampleCount = mappedLoadSamples.size,
                mappedLoadMinMillis = mappedLoadSamples.min(),
                mappedLoadMillis = mappedLoadMillis,
                mappedLoadMaxMillis = mappedLoadSamples.max(),
                queryMillis = queryMillis,
                pipelineMillis = buildMillis + saveMillis + mappedLoadMillis + queryMillis,
                peakHeapBytes = sampler.peakBytes()
            )
        } finally {
            closeQuietly(loadedGraph)
            closeQuietly(sourceGraph)
            build.close()
            root.toFile().deleteRecursively()
        }
    }

    /**
     * Canonical digest of a graph's branch scopes and per-local definition tables: every scope
     * (method, condition, comparison, the true and false branch node sets, ordered true-side writes,
     * ordered false-side writes) and every table (local, ordered writes) is hashed to 64 bits, the
     * hashes are sorted, and SHA-256 is taken over the sorted sequence. Independent of materialisation
     * order, sensitive to a write moved to another scope, side or position, and computable without
     * holding the source and mapped graphs at once. The branch node sets discriminate scopes that test
     * the same local against the same constant in the same method and guard different code; they are
     * hashed order-independently (no sort per scope). Two scopes can still share every key (two
     * sequential `if (p) { x = a } else { x = b }` blocks reuse the same nodes), and the sorted multiset
     * cannot see their side payloads swapped; [positionalDefinitionDigest] covers that case.
     */
    private fun definitionFingerprint(graph: Graph): DefinitionFingerprint {
        val scopeHashes = LongArrayBuilder()
        var sideDefinitions = 0L
        graph.branchScopes().forEach { scope ->
            sideDefinitions += scope.trueDefinitions.size + scope.falseDefinitions.size
            scopeHashes.add(
                mix(
                    methodHash(scope.method),
                    scope.conditionNodeId.value.toLong(),
                    scope.comparison.operator.ordinal.toLong(),
                    scope.comparison.comparandNodeId.value.toLong(),
                    nodeSetHash(scope.trueBranchNodeIds),
                    nodeSetHash(scope.falseBranchNodeIds),
                    definitionsHash(scope.trueDefinitions),
                    definitionsHash(scope.falseDefinitions)
                )
            )
        }
        val tableHashes = LongArrayBuilder()
        var tableDefinitions = 0L
        for ((localId, definitions) in graph.localDefinitions()) {
            tableDefinitions += definitions.size
            tableHashes.add(mix(localId.value.toLong(), definitionsHash(definitions)))
        }
        return DefinitionFingerprint(
            scopes = scopeHashes.size.toLong(),
            sideDefinitions = sideDefinitions,
            scopeDigest = scopeHashes.canonicalDigest(),
            tables = tableHashes.size.toLong(),
            tableDefinitions = tableDefinitions,
            tableDigest = tableHashes.canonicalDigest()
        )
    }

    /**
     * SHA-256 over the side-definition hashes of every branch scope in the order given, mixed with the
     * position. `graph.metadata` is written in the source graph's [Graph.branchScopes] order and the
     * sidecar's scope records are aligned with it by position, so the digest of the source enumeration
     * must equal the digest of the decoded sidecar records: a payload moved between two scopes changes
     * it even when the scopes share every other key, which the sorted multiset in
     * [definitionFingerprint] cannot detect.
     */
    private fun positionalDefinitionDigest(sides: Sequence<Pair<List<LocalDefinition>, List<LocalDefinition>>>): ByteArray {
        val digest = MessageDigest.getInstance("SHA-256")
        val buffer = java.nio.ByteBuffer.allocate(Long.SIZE_BYTES)
        var position = 0L
        for ((trueSide, falseSide) in sides) {
            buffer.clear()
            buffer.putLong(mix(position++, definitionsHash(trueSide), definitionsHash(falseSide)))
            digest.update(buffer.array())
        }
        return digest.digest()
    }

    private fun methodHash(method: MethodDescriptor): Long =
        mix(method.signature.hashCode().toLong(), method.returnType.className.hashCode().toLong())

    /** Order-independent hash of a node id set: the size and the sum of the mixed ids. */
    private fun nodeSetHash(ids: IntOpenHashSet): Long {
        var sum = 0L
        val iterator = ids.iterator()
        while (iterator.hasNext()) sum += mix(iterator.nextInt().toLong())
        return mix(ids.size.toLong(), sum)
    }

    private fun definitionsHash(definitions: List<LocalDefinition>): Long {
        var hash = 17L
        for (definition in definitions) {
            val constant = (definition.constantNodeId?.value ?: BranchScope.NO_CONSTANT).toLong()
            hash = mix(hash, definition.stmtOrdinal.toLong(), definition.localNodeId.value.toLong(), constant)
        }
        return hash
    }

    private fun mix(vararg values: Long): Long {
        var hash = 0x9E3779B97F4A7C15uL.toLong()
        for (value in values) {
            hash = (hash xor value) * 0xC2B2AE3D27D4EB4FuL.toLong()
            hash = hash xor (hash ushr 29)
        }
        return hash
    }

    /**
     * The sidecar must be written by every save, decode against the trailer `graph.metadata` carries
     * with the exact metadata scope count, hold the source graph's side definitions at the source
     * graph's positions ([expectedPositions]), and be what the mapped graph restored (compared through
     * [fingerprint], already checked against the source graph). It is counted inside the persisted size.
     */
    private fun verifyBranchDefinitions(
        output: Path,
        mapped: Graph,
        fingerprint: DefinitionFingerprint,
        expectedPositions: ByteArray,
        nodeCount: Int
    ): Long {
        val sidecar = output.resolve(BRANCH_DEFINITIONS_FILE)
        assertTrue(Files.isRegularFile(sidecar), "Save must persist the branch-definition sidecar for ${baseline.id}")
        assertTrue(fingerprint.sideDefinitions > 0, "${baseline.id} must persist branch-side definitions")
        assertTrue(fingerprint.tables > 0, "${baseline.id} must persist per-local definition tables")

        // The trailer follows the fixed sections and precedes the synthetic identity section, so it is
        // read the way the loader reads it rather than from the end of the file.
        val trailerDigest = DataInputStream(BufferedInputStream(Files.newInputStream(output.resolve(METADATA_FILE)))).use { metadata ->
            val strings = StringTable.load(output)
            NodeSerializer.readMetadataOptionalSections(metadata, strings, NodeSerializer.loadMetadata(metadata, strings))
                .branchDefinitionDigest
        }
        assertNotNull(trailerDigest, "graph.metadata must carry the branch-definition trailer for ${baseline.id}")
        val bytes = Files.readAllBytes(sidecar)
        val preamble = NodeSerializer.decodeBranchDefinitionPreamble(
            bytes.copyOf(NodeSerializer.BRANCH_DEFINITIONS_PREAMBLE_BYTES),
            (bytes.size - NodeSerializer.BRANCH_DEFINITIONS_PREAMBLE_BYTES).toLong(),
            trailerDigest
        )
        val payloadDigest = checkNotNull(preamble.payloadDigest) {
            "Branch-definition sidecar must match graph.metadata for ${baseline.id}: ${preamble.rejection}"
        }
        val decoded = NodeSerializer.decodeBranchDefinitionPayload(
            bytes.copyOfRange(NodeSerializer.BRANCH_DEFINITIONS_PREAMBLE_BYTES, bytes.size),
            fingerprint.scopes.toInt(),
            payloadDigest,
            nodeCount,
            NodeSerializer.NodeTagLookup { nodeId -> mapped.node(NodeId(nodeId))?.let(NodeSerializer::tagOf) ?: NodeSerializer.NO_NODE }
        )
        val definitions = checkNotNull(decoded.definitions) {
            "Branch-definition sidecar must decode for ${baseline.id}: ${decoded.rejection}"
        }
        assertEquals(fingerprint.scopes, definitions.scopes.size.toLong(), "Sidecar scope count for ${baseline.id}")
        val persistedSideDefinitions = definitions.scopes.sumOf { (trueSide, falseSide) ->
            (trueSide.size + falseSide.size) / BranchScope.DEFINITION_STRIDE
        }.toLong()
        assertEquals(fingerprint.sideDefinitions, persistedSideDefinitions, "Sidecar side definitions for ${baseline.id}")
        val persistedPositions = positionalDefinitionDigest(
            definitions.scopes.asSequence().map { (trueSide, falseSide) ->
                BranchScope.unpackDefinitions(trueSide) to BranchScope.unpackDefinitions(falseSide)
            }
        )
        assertTrue(
            expectedPositions.contentEquals(persistedPositions),
            "Sidecar must hold each scope's side definitions at the source graph's position for ${baseline.id}"
        )
        assertEquals(fingerprint.tables, definitions.locals.size.toLong(), "Sidecar definition tables for ${baseline.id}")
        val mappedTables = mapped.localDefinitions()
        definitions.locals.forEach { (localId, packed) ->
            assertEquals(
                BranchScope.unpackDefinitions(packed),
                mappedTables[NodeId(localId)],
                "Mapped definition table of local $localId for ${baseline.id}"
            )
        }
        return Files.size(sidecar)
    }

    private fun GateMeasurement.baselineLine(baseline: CorpusBaseline): String = listOf(
        "LARGE_CORPUS_BASELINE",
        baseline.id,
        "nodes=$nodes",
        "sourceEdges=$sourceEdges",
        "persistedEdges=$persistedEdges",
        "methods=$methods",
        "callSites=$callSites",
        "persistedBytes=$persistedBytes",
        "callSiteIndexBytes=$callSiteIndexBytes",
        "branchDefinitionBytes=$branchDefinitionBytes",
        "branchDefinitionsMs=$branchDefinitionsMillis",
        "syntheticIdentities=$syntheticIdentities",
        "productionIndexPrepared=${if (productionIndexPrepared) 1 else 0}",
        "buildMs=$buildMillis",
        "saveMs=$saveMillis",
        "mappedLoadSamples=$mappedLoadSampleCount",
        "mappedLoadMinMs=$mappedLoadMinMillis",
        "mappedLoadMs=$mappedLoadMillis",
        "mappedLoadMaxMs=$mappedLoadMaxMillis",
        "queryMs=$queryMillis",
        "pipelineMs=$pipelineMillis",
        "peakHeapBytes=$peakHeapBytes"
    ).joinToString("\t")

    private fun elapsedMillis(start: Long): Long = if (correctnessOnly) 0L else (System.nanoTime() - start) / 1_000_000

    private fun closeQuietly(graph: Graph?) {
        runCatching { (graph as? Closeable)?.close() }
    }

    private companion object {
        const val CALL_SITE_COUNT_QUERY = "MATCH (n:CallSiteNode) RETURN count(*) AS count"
        const val PROPERTY_QUERY =
            "MATCH (n:CallSiteNode) " +
                "RETURN n.callee_class AS className, n.callee_name AS methodName " +
                "ORDER BY className, methodName LIMIT 20"
        const val RELATIONSHIP_QUERY =
            "MATCH (c:IntConstant)-[:DATAFLOW]->(cs:CallSiteNode) " +
                "RETURN DISTINCT c.value AS value, cs.callee_class AS className, cs.callee_name AS methodName " +
                "ORDER BY value, className, methodName LIMIT 20"
        const val CALL_SITE_INDEX_QUERY =
            "MATCH (n:CallSiteNode) WHERE n.caller_class CONTAINS 'java' RETURN count(*) AS count"
    }
}

/** A bounded-memory source oracle. Readback is never deduplicated, even for the legacy product. */
internal class EdgeCounts private constructor(
    val logical: Long,
    val persisted: Long,
    private val fingerprint: String
) {
    fun verify(mapped: Graph, baseline: CorpusBaseline) {
        val actual = scan(mapped, baseline, readback = true)
        assertEquals(persisted, actual.logical, "Persisted relationship multiplicity for ${baseline.id}")
        assertEquals(fingerprint, actual.fingerprint, "Persisted relationship payloads for ${baseline.id}")
    }

    companion object {
        fun source(graph: Graph, baseline: CorpusBaseline): EdgeCounts {
            val expected = scan(graph, baseline, readback = false)
            assertEquals(baseline.sourceEdgeCount, expected.logical, "Source relationship count for ${baseline.id}")
            assertEquals(baseline.persistedEdgeCount, expected.persisted, "Source-derived persisted count for ${baseline.id}")
            return expected
        }

        private fun scan(graph: Graph, baseline: CorpusBaseline, readback: Boolean): EdgeCounts {
            val ids = IntArray(Math.toIntExact(baseline.nodeCount))
            var n = 0
            graph.nodes(Node::class.java).forEach { ids[n++] = it.id.value }
            assertEquals(ids.size, n, "Node count for edge validation")
            ids.sort()
            val digest = MessageDigest.getInstance("SHA-256")
            val record = java.nio.ByteBuffer.allocate(6 * Int.SIZE_BYTES)
            val row = ArrayList<Edge>()
            var logical = 0L
            var persisted = 0L
            var arcs = 0L
            for (id in ids) {
                row.clear()
                graph.outgoing(NodeId(id)).forEach { edge ->
                    check(edge.from.value == id) { "Wrong adjacency owner for $edge" }
                    row.add(edge)
                }
                logical += row.size
                // Stable grouping preserves encounter order without retaining a high-fanout hash table across rows.
                row.sortBy { it.to.value }
                var seen: MutableSet<Edge>? = null
                for ((i, edge) in row.withIndex()) {
                    val first = i == 0 || row[i - 1].to != edge.to
                    val last = i == row.lastIndex || row[i + 1].to != edge.to
                    if (first) {
                        arcs++
                        seen = null
                    }
                    if (!readback) {
                        if (baseline.legacyArcCount == null) {
                            if (!last) continue
                        } else if (!first || !last) {
                            val group = seen ?: HashSet<Edge>().also { seen = it }
                            if (!group.add(edge)) continue
                        }
                    }
                    persisted++
                    record.clear()
                    record.putInt(edge.from.value).putInt(edge.to.value)
                    when (edge) {
                        is DataFlowEdge -> record.putInt(0).putInt(edge.kind.ordinal)
                        is CallEdge -> record.putInt(1).putInt((if (edge.isVirtual) 1 else 0) + (if (edge.isDynamic) 2 else 0))
                        is TypeEdge -> record.putInt(2).putInt(edge.kind.ordinal)
                        is ControlFlowEdge -> record.putInt(3).putInt(edge.kind.ordinal)
                        is ResourceEdge -> record.putInt(4).putInt(edge.kind.ordinal)
                    }
                    val comparison = (edge as? ControlFlowEdge)?.comparison
                    record.putInt(comparison?.operator?.ordinal ?: -1).putInt(comparison?.comparandNodeId?.value ?: -1)
                    digest.update(record.array())
                }
            }
            assertEquals(baseline.legacyArcCount ?: baseline.persistedEdgeCount, arcs, "Unique adjacency pairs for ${baseline.id}")
            return EdgeCounts(logical, persisted, java.util.HexFormat.of().formatHex(digest.digest()))
        }
    }
}

private class PeakHeapSampler : Closeable {
    private val running = AtomicBoolean(true)
    private val peak = AtomicLong(0)
    private val thread = Thread({
        while (running.get() && !correctnessOnly) {
            sample()
            Thread.sleep(10)
        }
    }, "large-corpus-heap-sampler").apply {
        isDaemon = true
        start()
    }

    fun sample() {
        if (correctnessOnly) return
        val runtime = Runtime.getRuntime()
        peak.accumulateAndGet(runtime.totalMemory() - runtime.freeMemory(), ::maxOf)
    }

    fun peakBytes(): Long = peak.get()

    override fun close() {
        running.set(false)
        thread.join()
        sample()
    }
}
