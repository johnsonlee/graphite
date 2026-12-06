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
    private var forkBefore: ForkCpu? = null
    private val ticksPerSecond = environment["GRAPHITE_PHASE_CLK_TCK"]?.toLongOrNull()?.takeIf { it > 0 }
    private data class ForkCpu(val startTicks: Long, val userTicks: Long, val systemTicks: Long)
    private var reset = false

    private fun <T> observe(name: String, read: () -> T): T? = try {
        read()
    } catch (e: Exception) {
        issues[name] = e.message ?: e.javaClass.simpleName
        null
    }

    private fun forkCpu(): ForkCpu {
        val fields = Files.readString(proc.resolve("stat")).substringAfterLast(')').trim().split(Regex("\\s+"))
        return ForkCpu(fields[19].toLong(), fields[11].toLong(), fields[12].toLong()).also {
            require(it.startTicks >= 0 && it.userTicks >= 0 && it.systemTicks >= 0)
        }
    }

    private fun bytes(lines: List<String>, key: String): Long {
        val value = lines.single { it.startsWith("$key:") }.substringAfter(':').trim().split(Regex("\\s+"))
        require(value.size == 2 && value[1] == "kB")
        return Math.multiplyExact(value[0].toLong().also { require(it >= 0) }, 1024L)
    }

    private fun rssSnapshot(lines: List<String>) =
        listOf("VmRSS", "RssAnon", "RssFile", "RssShmem").associateWith { bytes(lines, it) }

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
        sample["pidStartTicks"] = observe("pidIdentity") { forkCpu().startTicks }
        sample["javaHome"] = System.getProperty("java.home")
        sample["javaRuntimeVersion"] = System.getProperty("java.runtime.version")
        sample["javaExecutable"] = observe("javaExecutable") { Path.of(System.getProperty("java.home"), "bin", "java").toRealPath().toString() }
        sample["bootId"] = observe("bootId") { Files.readString(procRoot.resolve("sys/kernel/random/boot_id")).trim() }
        sample["cgroup"] = leaf?.toString()
        sample["executionValid"] = false
        sample["status"] = "started"
        persist()
        forkBefore = observe("forkCpuStart", ::forkCpu)
        sample["forkCpuBefore"] = forkBefore
        sample["ticksPerSecond"] = ticksPerSecond
        sample["forkProcessCpuScope"] = "JMH fork process, all threads, excluding descendants"
        sample["rssBeginBytes"] = observe("rssBeginBreakdown") { rssSnapshot(Files.readAllLines(proc.resolve("status"))) }
        before = observe("cpuStart", ::cpu)
        reset = observe("rssReset") { Files.writeString(proc.resolve("clear_refs"), "5"); true } == true
        sample["beginMonotonicNs"] = System.nanoTime()
    }

    fun finish(valid: Boolean) = finish(valid) {}

    fun finish(valid: Boolean, verifySavedOutput: () -> Unit) {
        sample["endMonotonicNs"] = System.nanoTime()
        val forkAfter = observe("forkCpuEnd", ::forkCpu)
        val after = observe("cpuEnd", ::cpu)
        val sameProcess = forkBefore != null && forkBefore?.startTicks == forkAfter?.startTicks
        val status = observe("rssStatus") {
            require(sameProcess) { "No matching fork identity" }
            Files.readAllLines(proc.resolve("status"))
        }
        val peak = observe("rssEnd") {
            require(reset && status != null) { "No matching VmHWM reset" }
            bytes(status, "VmHWM")
        }
        sample["rssEndBytes"] = status?.let { observe("rssEndBreakdown") { rssSnapshot(it) } }
        sample["forkCpuAfter"] = forkAfter
        sample["forkProcessCpuSeconds"] = observe("forkCpuDelta") {
            val first = requireNotNull(forkBefore)
            val last = requireNotNull(forkAfter)
            require(sameProcess) { "Fork identity changed" }
            val hz = requireNotNull(ticksPerSecond) { "No kernel clock tick frequency" }
            val user = last.userTicks - first.userTicks
            val system = last.systemTicks - first.systemTicks
            require(user >= 0 && system >= 0) { "Fork CPU counters regressed" }
            Math.addExact(user, system).toDouble() / hz
        }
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
        try {
            if (valid) verifySavedOutput()
            sample["executionValid"] = valid
        } finally {
            // A failed check leaves executionValid false and still fails the JMH arm.
            persist()
        }
    }
}
