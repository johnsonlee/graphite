package io.johnsonlee.graphite.cli

import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.input.FoldPlan
import io.johnsonlee.graphite.input.FoldReport
import io.johnsonlee.graphite.input.LoaderConfig
import io.johnsonlee.graphite.sootup.JavaProjectLoader
import io.johnsonlee.graphite.webgraph.FactBuildSession
import io.johnsonlee.graphite.webgraph.GraphStore
import java.nio.file.Files
import java.nio.file.Path
import java.util.concurrent.Callable
import picocli.CommandLine.Command
import picocli.CommandLine.Option
import picocli.CommandLine.Parameters

@Command(name = "build", description = ["Build graph from JAR/WAR/AAR/APK/directory and save to disk"])
class BuildCommand : Callable<Int> {

    @Parameters(index = "0", description = ["Input JAR, WAR, AAR, APK, or class directory"]) lateinit var input: Path

    @Option(names = ["-o", "--output"], description = ["Output directory for saved graph"], required = true) lateinit var output: Path

    @Option(names = ["--include"], description = ["Package prefixes to include (comma-separated)"], split = ",")
    var includePackages: List<String> = emptyList()

    @Option(names = ["--exclude"], description = ["Package prefixes to exclude (comma-separated)"], split = ",")
    var excludePackages: List<String> = emptyList()

    @Option(
        names = ["--include-libs"],
        description = ["Include library JARs from WEB-INF/lib, BOOT-INF/lib or AAR libs/, or Android platform classes for APK inputs"])
    var includeLibs: Boolean = false

    @Option(
        names = ["--android-sdk"],
        description =
            [
                "Android SDK root for APK inputs.",
                "When omitted, search order is:",
                "1) ANDROID_HOME, 2) ANDROID_SDK_ROOT.",
                "3) Default roots for the current OS:",
                "   macOS: ~/Library/Android/sdk, /opt/homebrew/share/android-commandlinetools, " +
                    "/usr/local/share/android-commandlinetools.",
                "   Linux: ~/Android/Sdk, ~/android-sdk, /opt/android-sdk, " + "/usr/local/android-sdk, /usr/lib/android-sdk.",
                "   Windows: %%USERPROFILE%%\\AppData\\Local\\Android\\Sdk.",
                "4) SDK roots inferred from adb, emulator, or sdkmanager on PATH."])
    var androidSdk: Path? = null

    @Option(names = ["--lib-filter"], description = ["Only load JARs matching these patterns (comma-separated)"], split = ",")
    var libFilters: List<String> = emptyList()

    @Option(
        names = ["--dependency-artifacts"],
        description =
            [
                "Library JARs (glob patterns on the file name, comma-separated) whose method bodies are analysed although",
                "they are not application code: needs --include-libs. A library outside this scope resolves types only."],
        split = ",")
    var dependencyArtifacts: List<String> = emptyList()

    @Option(
        names = ["--dependency-packages"],
        description = ["Library class prefixes (comma-separated) whose method bodies are analysed; needs --include-libs"],
        split = ",")
    var dependencyPackages: List<String> = emptyList()

    @Option(
        names = ["--dependency-reachable"],
        paramLabel = "N",
        description =
            [
                "Analyse the library classes the application's calls reach, and the classes those reach, up to N",
                "classes (needs --include-libs; not with --dependency-artifacts/--dependency-packages). A class",
                "reached past the budget is NOT_EXPANDED in the completeness evidence."])
    var dependencyReachable: Int? = null

    @Option(
        names = ["--dependency-roots"],
        description =
            [
                "Application class prefixes (comma-separated) whose calls seed --dependency-reachable, followed through the",
                "application methods they reach; all of them when omitted"],
        split = ",")
    var dependencyRoots: List<String> = emptyList()

    @Option(
        names = ["--fold"],
        description =
            [
                "JSON or YAML file of call-site patterns to fold to constants while the graph is built",
                "('version: 1', 'folds: [{match: {CallSite: {callee_class: pkg.Cls, callee_name: m}},",
                "args: {0: {StringConstant: {value: key}}}, value: false}]'). Every matching call",
                "becomes its value, the branches that test it fold and the side they rule out is",
                "removed before any node exists. A 'select: <Cypher returning CallSite nodes>' rule",
                "names the calls by a query, which the graphite CLI resolves on a graph built without",
                "rules before this build runs. Rules scoped to another frontend are skipped. What each rule did is",
                "written to <output>/${FoldConfig.REPORT_FILE} in the same shape."])
    var foldFile: Path? = null

    @Option(names = ["--fold-strict"], description = ["Fail when a fold rule matches no call"]) var foldStrict: Boolean = false

    @Option(
        names = ["--interprocedural"],
        description =
            [
                "Link every call to its callee's body: DATAFLOW from each argument to the callee's ParameterNode and",
                "from its ReturnNode to the call's result (every override, on a virtual call). The graphite CLI turns",
                "it on for the graph it runs 'select' fold rules on, so a query can follow a key through helpers."])
    var interprocedural: Boolean = false

    @Option(names = ["-v", "--verbose"], description = ["Enable verbose output"]) var verbose: Boolean = false

    override fun call(): Int =
        if (!Files.exists(input)) {
            commandError("Input does not exist: $input")
        } else {
            runCliCommand(verbose) { buildGraph() }
        }

    private fun buildGraph(): Int {
        val folds = foldFile?.let(FoldConfig::load) ?: emptyList()
        var foldReport: FoldReport? = null
        val config =
            LoaderConfig(
                includePackages = includePackages,
                excludePackages = excludePackages,
                includeLibraries = includeLibs,
                libraryFilters = libFilters,
                androidSdk = androidSdk,
                interproceduralDataflow = interprocedural,
                dependencyBodies = dependencyBodyScope(dependencyArtifacts, dependencyPackages, dependencyReachable, dependencyRoots),
                folding = folds.takeIf { it.isNotEmpty() }?.let { FoldPlan(it) { report -> foldReport = report } },
                verbose = if (verbose) { msg -> System.err.println(msg) } else null)
        val refused = foldFile?.let { FoldConfig.unresolved(it, folds) ?: FoldConfig.stale(it, folds, input, config) }
        return if (refused != null) {
            commandError(refused)
        } else {
            loadAndSave(config) { foldReport }
        }
    }

    private fun loadAndSave(config: LoaderConfig, report: () -> FoldReport?): Int {
        System.err.println("Loading bytecode from: $input")
        return GraphStore.newFactSession().use { session ->
            val version = GraphiteVersionProvider().version.single().removePrefix("graphite ")
            val graph = JavaProjectLoader(config).loadFacts(input, session, version, foldFile?.let(InputDigest::sha256))
            (graph as java.io.Closeable).use {
                val nodeCount = graph.nodes(Node::class.java).count()
                System.err.println("Graph built: $nodeCount nodes")
                completeBuild(graph, session, report())
            }
        }
    }

    private fun completeBuild(graph: io.johnsonlee.graphite.graph.Graph, session: FactBuildSession, report: FoldReport?): Int {
        if (report != null) FoldConfig.summary(report).forEach(System.err::println)
        return if (foldStrict && report != null && report.unmatched.isNotEmpty()) {
            commandError(
                "--fold-strict: ${report.unmatched.size} rule(s) matched no call; " +
                    "see the warnings above for the nearest calls and fix the rule or drop it")
        } else {
            System.err.println("Saving to: $output")
            GraphStore.saveBuild(graph, session, output, report?.let(FoldConfig::render))
            System.err.println("Done.")
            0
        }
    }
}
