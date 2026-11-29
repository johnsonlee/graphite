package io.johnsonlee.graphite.webgraph

import com.google.gson.GsonBuilder
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.StandardCopyOption

/** The trusted SingleShot iteration runs inside the actual analysis/save JVM fork. */
internal class BuildPhaseResources(
    private val output: Path,
    private val procRoot: Path,
    private val environment: Map<String, String>,
    private val mountType: ((Path) -> String)?
) {
    constructor(output: Path) : this(output, Path.of("/proc"), System.getenv(), null)

    private val pid = ProcessHandle.current().pid()
    private val proc = procRoot.resolve(pid.toString())
    private val leaf = environment["GRAPHITE_PHASE_LEAF"]?.let(Path::of)
    private val sample = linkedMapOf<String, Any?>(
        "stage" to "build-save-real64", "pid" to pid,
        "boundary" to "JMH iteration setup through completed usable save and mapped verification",
        "cpuScope" to "dedicated JMH fork and descendants", "rssScope" to "JMH fork process",
        "performanceAcceptance" to false
    )
    private val issues = linkedMapOf<String, String>()
    private var before: Map<String, Long>? = null
    private var startTicks: Long? = null
    private var reset = false

    private fun <T> observe(name: String, read: () -> T): T? = try {
        read()
    } catch (e: Exception) {
        issues[name] = e.message ?: e.javaClass.simpleName
        null
    }

    private fun identity(): Long = Files.readString(proc.resolve("stat"))
        .substringAfterLast(')').trim().split(Regex("\\s+"))[19].toLong()

    private fun cpu(): Map<String, Long> {
        val group = requireNotNull(leaf) { environment["GRAPHITE_PHASE_ERROR"] ?: "No delegated Linux CPU cgroup" }
        val root = requireNotNull(environment["GRAPHITE_PHASE_ROOT"]) { "No controller-owned fork cgroup root" }
        require(group == Path.of(root).resolve("fork-$pid") && (mountType?.invoke(group) ?: Files.getFileStore(group).type()) == "cgroup2") {
            "Not the dedicated cgroup for this fork"
        }
        val members = Files.readAllLines(group.resolve("cgroup.procs"))
        val launcher = ProcessHandle.current().parent().orElseThrow().pid()
        require(pid.toString() in members && launcher.toString() !in members) { "Missing fork or shared launcher cgroup" }
        return Files.readAllLines(group.resolve("cpu.stat")).associate { line ->
            val (key, value) = line.split(' ')
            key to value.toLong()
        }.also { require("user_usec" in it && "system_usec" in it) }
    }

    private fun persist() = try {
        sample["issues"] = issues
        val tmp = output.resolveSibling("${output.fileName}.tmp")
        Files.writeString(tmp, GsonBuilder().serializeNulls().create().toJson(sample))
        Files.move(tmp, output, StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
        Unit
    } catch (e: Exception) {
        System.err.println("Could not write phase resources at $output: ${e.message}")
    }

    fun begin() {
        startTicks = observe("pidIdentity", ::identity)
        sample["javaHome"] = System.getProperty("java.home")
        sample["javaRuntimeVersion"] = System.getProperty("java.runtime.version")
        sample["javaExecutable"] = observe("javaExecutable") { Path.of(System.getProperty("java.home"), "bin", "java").toRealPath().toString() }
        sample["pidStartTicks"] = startTicks
        sample["bootId"] = observe("bootId") { Files.readString(procRoot.resolve("sys/kernel/random/boot_id")).trim() }
        sample["cgroup"] = leaf?.toString()
        sample["executionValid"] = false
        sample["status"] = "started"
        persist()
        before = observe("cpuStart", ::cpu)
        reset = observe("rssReset") { Files.writeString(proc.resolve("clear_refs"), "5"); true } == true
        sample["beginMonotonicNs"] = System.nanoTime()
    }

    fun finish(valid: Boolean) {
        sample["endMonotonicNs"] = System.nanoTime()
        val peak = observe("rssEnd") {
            require(reset && startTicks != null && identity() == startTicks) { "No matching VmHWM reset" }
            val entry = Files.readAllLines(proc.resolve("status")).single { it.startsWith("VmHWM:") }
            val fields = entry.substringAfter(':').trim().split(Regex("\\s+"))
            require(fields.size == 2 && fields[1] == "kB")
            Math.multiplyExact(fields[0].toLong(), 1024L)
        }
        val after = observe("cpuEnd", ::cpu)
        val old = before
        sample["cpuBefore"] = old
        sample["cpuAfter"] = after
        sample["cpuSeconds"] = if (old != null && after != null) observe("cpuDelta") {
            val delta = listOf("user_usec", "system_usec").sumOf { key ->
                (after.getValue(key) - old.getValue(key)).also { require(it >= 0) }
            }
            delta / 1_000_000.0
        } else null
        sample["peakProcessRssBytes"] = peak
        sample["status"] = "finished"
        sample["executionValid"] = valid
        persist()
    }
}
