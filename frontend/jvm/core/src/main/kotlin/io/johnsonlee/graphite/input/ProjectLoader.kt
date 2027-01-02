package io.johnsonlee.graphite.input

import io.johnsonlee.graphite.graph.Graph
import java.nio.file.Path

/**
 * Entry point for loading different project types.
 *
 * This is the core interface that different backends (SootUp, ASM, etc.)
 * implement to load bytecode and build the analysis graph.
 */
interface ProjectLoader {
    /**
     * Load a project and build the analysis graph
     */
    fun load(path: Path): Graph

    /**
     * Check if this loader can handle the given path
     */
    fun canLoad(path: Path): Boolean
}

/**
 * Configuration for project loading.
 * Backend-agnostic settings that apply to all loaders.
 */
data class LoaderConfig(
    /**
     * Whether to include library code in the analysis
     */
    val includeLibraries: Boolean = false,

    /**
     * Packages to include (empty = all)
     */
    val includePackages: List<String> = emptyList(),

    /**
     * Packages to exclude
     */
    val excludePackages: List<String> = emptyList(),

    /**
     * JAR name patterns to include from lib directories (empty = all).
     * Supports glob patterns like "modular-*", "business-*.jar"
     */
    val libraryFilters: List<String> = emptyList(),

    /**
     * Whether to run SootUp's call graph algorithm ([callGraphAlgorithm]) after the graph is
     * built. Its result is not added to the graph, whose call edges come from the call site
     * nodes, and on a large APK it holds every reachable body at once, so it is off by default.
     */
    val buildCallGraph: Boolean = false,

    /**
     * Whether to extract annotations into graph metadata/nodes.
     */
    val extractAnnotations: Boolean = true,

    /**
     * Whether to resolve lambda/method-reference dispatch across method boundaries.
     */
    val trackCrossMethodFunctionalDispatch: Boolean = true,

    /**
     * Call graph algorithm
     */
    val callGraphAlgorithm: CallGraphAlgorithm = CallGraphAlgorithm.CHA,

    /**
     * Android SDK location used when loading APK and DEX inputs.
     *
     * Must be an Android SDK root containing a platforms directory.
     */
    val androidSdk: Path? = null,

    /**
     * Calls folded to constants while the graph is built, see [FoldPlan] and [FoldRule]. `null`
     * leaves every body exactly as the frontend's default interceptors do.
     */
    val folding: FoldPlan? = null,

    /**
     * Whether to link every call to its callee's body: a `DATAFLOW` edge from each argument to
     * the callee's `ParameterNode` and from the callee's `ReturnNode` to the call's result, for
     * the declared callee and, on a virtual call, every override the view knows. Off by default,
     * so a graph is per-method dataflow joined only at call sites; `graphite build` turns it on
     * for the graph a `select` fold rule runs on, where a query must follow a value through a
     * helper's parameter and back out of its return.
     */
    val interproceduralDataflow: Boolean = false,

    /**
     * Which library classes have their method bodies analysed, see [DependencyBodyScope]. The
     * default builds no library body, as before; a declared scope needs [includeLibraries], since
     * a library's bodies can only be analysed once its classes are loaded.
     */
    val dependencyBodies: DependencyBodyScope = DependencyBodyScope.None,

    /** R8 or ProGuard mapping.txt from the same APK build, for restoring original names before analysis. */
    val mappingFile: Path? = null,

    /**
     * Verbose logging callback
     */
    val verbose: ((String) -> Unit)? = null
) {
    init {
        require(dependencyBodies == DependencyBodyScope.None || includeLibraries) {
            "dependencyBodies needs includeLibraries: a library's bodies are analysed only once its classes are loaded"
        }
    }
}

enum class CallGraphAlgorithm {
    /**
     * Class Hierarchy Analysis - fast but imprecise
     */
    CHA,

    /**
     * Rapid Type Analysis - better precision than CHA
     */
    RTA,

    /**
     * Variable Type Analysis
     */
    VTA,

    /**
     * Spark pointer analysis (most precise, slowest)
     */
    SPARK
}
