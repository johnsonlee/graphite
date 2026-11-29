package io.johnsonlee.graphite.webgraph

import com.google.gson.JsonObject
import com.google.gson.JsonParser
import kotlin.test.Test
import org.junit.Rule
import org.junit.rules.TemporaryFolder
import java.nio.file.Files
import java.nio.file.Path
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class BuildPhaseResourcesTest {
    @get:Rule
    val folder = TemporaryFolder()
    private val root: Path get() = folder.root.toPath()

    private val pid = ProcessHandle.current().pid()
    private val proc get() = root.resolve(pid.toString())
    private val leaf get() = root.resolve("fork-$pid")
    private val receipt get() = root.resolve("receipt.json")

    private fun setup() {
        Files.createDirectories(proc)
        Files.createDirectories(leaf)
        val boot = root.resolve("sys/kernel/random/boot_id")
        Files.createDirectories(boot.parent)
        Files.writeString(boot, "boot-fixture\n")
        stat(19)
        Files.writeString(proc.resolve("status"), "Name: java\nVmHWM: 8 kB\n")
        Files.writeString(leaf.resolve("cgroup.procs"), "$pid\n")
        cpu(110, 210)
    }

    private fun stat(start: Long) {
        Files.writeString(proc.resolve("stat"), "$pid (some ) name) S " + "0 ".repeat(18) + "$start 0")
    }

    private fun cpu(user: Long, system: Long) =
        Files.writeString(leaf.resolve("cpu.stat"), "user_usec $user\nsystem_usec $system\n")

    private fun environment() = mapOf("GRAPHITE_PHASE_LEAF" to leaf.toString(), "GRAPHITE_PHASE_ROOT" to root.toString())

    private fun phase(env: Map<String, String> = environment(), fsType: ((Path) -> String)? = { "cgroup2" }) =
        BuildPhaseResources(receipt, root, env, fsType)

    private fun read(): JsonObject = JsonParser.parseString(Files.readString(receipt)).asJsonObject

    @Test
    fun measuresCompletedIntervalAndPublishesStartBeforeIt() {
        setup()
        val phase = phase()
        phase.begin()
        val started = read()
        assertEquals("started", started["status"].asString)
        assertFalse(started["executionValid"].asBoolean)
        assertFalse(started.has("beginMonotonicNs"))
        assertEquals("5", Files.readString(proc.resolve("clear_refs")))
        cpu(400_110, 500_210)
        phase.finish(true)
        val row = read()
        assertEquals("finished", row["status"].asString)
        assertTrue(row["executionValid"].asBoolean)
        assertEquals(pid, row["pid"].asLong)
        assertEquals(19, row["pidStartTicks"].asInt)
        assertEquals("boot-fixture", row["bootId"].asString)
        assertEquals(0.9, row["cpuSeconds"].asDouble)
        assertEquals(8192, row["peakProcessRssBytes"].asInt)
        assertTrue(row["endMonotonicNs"].asLong >= row["beginMonotonicNs"].asLong)
        assertTrue(row["issues"].asJsonObject.entrySet().isEmpty())
    }

    @Test
    fun lostPidIdentityDoesNotDiscardCpuOrReportValidExecution() {
        setup()
        val phase = phase()
        phase.begin()
        stat(20)
        cpu(200_110, 210)
        phase.finish(false)
        val row = read()
        assertFalse(row["executionValid"].asBoolean)
        assertTrue(row["peakProcessRssBytes"].isJsonNull)
        assertEquals("No matching VmHWM reset", row["issues"].asJsonObject["rssEnd"].asString)
        assertEquals(0.2, row["cpuSeconds"].asDouble)
    }

    @Test
    fun rejectsOtherForksSharedParentsAndForeignMountsWithoutLosingRss() {
        setup()
        fun reject(env: Map<String, String>, fs: ((Path) -> String)?, message: String) {
            val phase = phase(env, fs)
            phase.begin()
            phase.finish(true)
            val row = read()
            for (stage in listOf("cpuStart", "cpuEnd")) assertEquals(message, row["issues"].asJsonObject[stage].asString)
            assertTrue(row["cpuSeconds"].isJsonNull)
            assertEquals(8192, row["peakProcessRssBytes"].asInt)
        }
        reject(emptyMap(), null, "No delegated Linux CPU cgroup")
        reject(mapOf("GRAPHITE_PHASE_ERROR" to "permission denied"), null, "permission denied")
        reject(environment() - "GRAPHITE_PHASE_ROOT", null, "No controller-owned fork cgroup root")
        reject(environment() + ("GRAPHITE_PHASE_LEAF" to root.toString()), { "cgroup2" }, "Not the dedicated cgroup for this fork")
        reject(environment(), null, "Not the dedicated cgroup for this fork")
        Files.writeString(leaf.resolve("cgroup.procs"), "0\n")
        reject(environment(), { "cgroup2" }, "Missing fork or shared launcher cgroup")
        Files.writeString(leaf.resolve("cgroup.procs"), "$pid\n${ProcessHandle.current().parent().orElseThrow().pid()}\n")
        reject(environment(), { "cgroup2" }, "Missing fork or shared launcher cgroup")
    }

    @Test
    fun rejectsResetCpuCountersAndUnavailableRss() {
        setup()
        Files.createDirectory(proc.resolve("clear_refs"))
        val phase = phase()
        phase.begin()
        cpu(90, 500_210)
        phase.finish(true)
        val row = read()
        assertTrue(row["cpuSeconds"].isJsonNull)
        assertTrue(row["peakProcessRssBytes"].isJsonNull)
        for (issue in listOf("cpuDelta", "rssReset", "rssEnd")) assertTrue(row["issues"].asJsonObject.has(issue))
    }

    @Test
    fun failedReceiptWriteDoesNotClaimACompletedSample() {
        val phase = BuildPhaseResources(receipt)
        phase.begin()
        val started = Files.readString(receipt)
        assertFalse(read()["executionValid"].asBoolean)
        // The final atomic publication cannot open its temporary file.
        Files.createDirectory(receipt.resolveSibling("receipt.json.tmp"))
        phase.finish(true)
        assertEquals(started, Files.readString(receipt))
        assertEquals("started", read()["status"].asString)
    }
}
