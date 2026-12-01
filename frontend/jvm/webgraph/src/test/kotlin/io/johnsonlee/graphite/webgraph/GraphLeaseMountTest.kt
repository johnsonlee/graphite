package io.johnsonlee.graphite.webgraph

import com.sun.jna.Platform
import org.junit.Assume.assumeTrue
import java.nio.file.Files
import java.nio.file.Path
import java.util.concurrent.CompletableFuture
import java.util.concurrent.TimeUnit
import kotlin.test.Test
import kotlin.test.assertEquals

/** Real bind mounts are confined to a private child mount namespace, never the test worker's namespace. */
class GraphLeaseMountTest {
    @Test fun liveManagedClosePreservesMountedDataAndLaterReclaims() = runNamespace("managed")

    @Test fun liveFallbackClosePreservesMountedDataAndLaterRemoves() = runNamespace("fallback")

    private fun runNamespace(mode: String) {
        assumeTrue(Platform.isLinux())
        assumeTrue("Enable the real namespace lifecycle explicitly", System.getenv("GRAPHITE_NATIVE_MOUNT_TESTS") == "1")
        val cp = System.getProperty("graphite.lease.test.classpath") ?: System.getProperty("java.class.path")
        val java = Path.of(System.getProperty("java.home"), "bin", "java").toString()
        val coverage = LeaseChildCoverage.prepare(mode)
        val child = ProcessBuilder(listOf("sudo", "-n", "unshare", "--mount", "--propagation", "private",
            java, "-Xmx128m", "-XX:+ExitOnOutOfMemoryError") + coverage.arguments + listOf("-cp", cp,
            LeaseMountProcess::class.java.name, mode)).redirectErrorStream(true).start()
        try {
            val output = CompletableFuture.supplyAsync { child.inputReader().readText() }
            check(child.waitFor(30, TimeUnit.SECONDS)) { "Mount namespace child timed out" }
            val text = output.get(5, TimeUnit.SECONDS)
            assertEquals(0, child.exitValue(), text)
            assertEquals(1, text.lineSequence().count { it == "verified:$mode" }, text)
            LeaseChildCoverage.classReceipts().forEach { receipt ->
                assertEquals(1, text.lineSequence().count { it == receipt }, text)
            }
            coverage.requireReport()
        } finally {
            if (child.isAlive) child.destroyForcibly()
            check(child.waitFor(5, TimeUnit.SECONDS)) { "Mount namespace child did not terminate" }
        }
    }
}

/** Invoked only under unshare; a process exit also destroys any mount left by an unexpected failure. */
internal object LeaseMountProcess {
    @JvmStatic fun main(args: Array<String>) {
        val managed = args.single() == "managed"
        val parent = Files.createTempDirectory("graphite-live-mount-").toRealPath()
        var mounted: Path? = null
        try {
            val external = Files.createDirectory(parent.resolve("external"))
            val canary = Files.writeString(external.resolve("canary"), "outside allocation")
            if (!managed) {
                // A foreign arena deliberately selects the existing ordinary lease fallback.
                Files.createDirectory(parent.resolve(".graphite-leases-v1-${LeaseFileLock.effectiveUid()}"))
            }
            val root = GraphLeaseRoots.create(parent)
            val session = root.parent
            check(session.fileName.toString().startsWith("session-") == managed)
            val retired = session.resolveSibling(session.fileName.toString().replaceFirst("session-", "retired-"))
            val query = Files.createDirectory(root.resolve("query"))
            val movedQuery = retired.resolve(root.fileName).resolve("query")
            command("mount", "--bind", external.toString(), query.toString())
            mounted = query
            try {
                GraphLeaseRoots.remove(root)
            } finally {
                if (managed && Files.exists(movedQuery)) mounted = movedQuery
            }
            check(Files.readString(canary) == "outside allocation")
            check(Files.readString(checkNotNull(mounted).resolve("canary")) == "outside allocation")
            if (managed) {
                check(Files.isDirectory(retired))
                checkNotNull(LeaseFileLock.tryAcquire(retired.resolve(".owner-v1"))).close()
            } else {
                check(Files.isDirectory(root))
            }
            command("umount", checkNotNull(mounted).toString())
            mounted = null
            if (managed) {
                val next = GraphLeaseRoots.create(parent)
                check(Files.notExists(retired))
                GraphLeaseRoots.remove(next)
            } else {
                GraphLeaseRoots.remove(root)
                check(Files.notExists(root))
            }
            check(Files.readString(canary) == "outside allocation")
            LeaseChildCoverage.classReceipts().forEach(::println)
            println("verified:${args.single()}")
        } finally {
            // Never recursively clean up while a bind mount remains reachable.
            mounted?.let { command("umount", it.toString()) }
            deleteFactDirectory(parent)
        }
    }

    private fun command(vararg command: String) {
        val process = ProcessBuilder(*command).inheritIO().start()
        try {
            check(process.waitFor(10, TimeUnit.SECONDS)) { "Native command timed out: ${command.first()}" }
            check(process.exitValue() == 0) { "Native command failed: ${command.first()}" }
        } finally {
            if (process.isAlive) process.destroyForcibly()
            check(process.waitFor(5, TimeUnit.SECONDS)) { "Native command did not terminate" }
        }
    }
}
