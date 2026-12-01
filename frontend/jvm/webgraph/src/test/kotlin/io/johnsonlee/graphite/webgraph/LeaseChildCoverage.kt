package io.johnsonlee.graphite.webgraph

import java.lang.management.ManagementFactory
import java.nio.file.Files
import java.nio.file.Path
import java.security.MessageDigest

/** Reuses this worker's Kover agent, but never lets two JVMs write the same binary report. */
internal class LeaseChildCoverage private constructor(val arguments: List<String>, private val report: Path?) {
    fun requireReport() {
        report?.let { check(Files.isRegularFile(it) && Files.size(it) > 0) { "Missing child Kover report: $it" } }
    }

    companion object {
        fun prepare(mode: String): LeaseChildCoverage {
            require(mode in setOf("managed", "fallback", "provider"))
            val agents = ManagementFactory.getRuntimeMXBean().inputArguments.filter {
                it.startsWith("-javaagent:") && "kover" in it.substringBefore('=')
            }
            if (agents.isEmpty()) return LeaseChildCoverage(emptyList(), null)
            val agent = agents.single().split('=', limit = 2)
            check(agent.size == 2) { "Kover agent has no configuration file" }
            check(agent[1].startsWith("file:")) { "Unexpected Kover agent configuration format" }
            val config = Files.readAllLines(Path.of(agent[1].removePrefix("file:")))
            val original = config.single { it.startsWith("report.file=") }
            val parentReport = Path.of(original.removePrefix("report.file="))
            check(parentReport.isAbsolute) { "Kover report path must be absolute" }
            val report = parentReport.resolveSibling("lease-mount-$mode.ic")
            val childConfig = report.resolveSibling("lease-mount-$mode.args")
            Files.deleteIfExists(report)
            Files.deleteIfExists(childConfig)
            Files.write(childConfig, config.map { if (it == original) "report.file=$report" else it })
            return LeaseChildCoverage(listOf("${agent[0]}=file:$childConfig"), report)
        }

        // Match the actual loaded class bytes, not a source-name assertion. The native
        // merger still checks the complete original class inventory across all producers.
        fun classReceipts(): List<String> = listOf("GraphLeaseRoots", "GraphLeaseRootsKt").map { name ->
            val resource = "/io/johnsonlee/graphite/webgraph/$name.class"
            val bytes = checkNotNull(GraphLeaseRoots::class.java.getResourceAsStream(resource)).use { it.readAllBytes() }
            val sha = MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) }
            "lease-class:$name:$sha"
        }
    }
}
