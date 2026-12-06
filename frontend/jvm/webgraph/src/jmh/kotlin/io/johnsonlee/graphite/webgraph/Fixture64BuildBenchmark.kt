package io.johnsonlee.graphite.webgraph

import org.openjdk.jmh.annotations.*
import java.nio.file.Files
import java.nio.file.Path
import java.util.concurrent.TimeUnit

/** Fresh production build/save; the benchmark controller then loads these files in the Rust server. */
@State(Scope.Benchmark)
@BenchmarkMode(Mode.SingleShotTime)
@OutputTimeUnit(TimeUnit.MILLISECONDS)
@Warmup(iterations = 0)
@Measurement(iterations = 1)
@Fork(1, jvmArgs = ["-Xmx4g"])
open class Fixture64BuildBenchmark {
    private var resources: BuildPhaseResources? = null
    private var saved = false
    private var factChecks = emptyList<LargeCorpusValidation.SavedFacts>()

    @Setup(Level.Iteration)
    fun beginResources() {
        saved = false
        factChecks = emptyList()
        resources = System.getProperty("graphite.fixture64.resourceOutput")?.let {
            BuildPhaseResources(Path.of(it)).also { observation -> observation.begin() }
        }
    }

    @TearDown(Level.Iteration)
    fun finishResources() {
        val verifySavedOutput = { factChecks.forEach { it.verify() } }
        val observation = resources
        if (observation != null) observation.finish(saved, verifySavedOutput)
        else if (saved) verifySavedOutput()
    }

    @Benchmark
    fun buildAndSaveDistinctRealGraphs(): Long {
        val output = Path.of(requireNotNull(System.getProperty("graphite.fixture64.output")))
        check(Files.notExists(output)) { "Fresh graph output must not already exist: $output" }
        factChecks = Fixture64GraphPreparation.prepare(output)
        val manifest = output.resolve("graphs.tsv")
        check(Files.isRegularFile(manifest)) { "Fixture build did not complete its manifest" }
        return Files.size(manifest).also { saved = true }
    }
}
