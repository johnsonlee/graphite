package io.johnsonlee.graphite.webgraph

import com.sun.jna.Platform
import org.junit.Assume.assumeTrue
import java.nio.file.FileSystems
import java.nio.file.Files
import java.nio.file.Path
import java.util.concurrent.CompletableFuture
import java.util.concurrent.TimeUnit
import kotlin.test.Test
import kotlin.test.assertEquals

class LeaseDefaultProviderTest {
    @Test fun unsupportedUnixViewFallsBackToUsablePrivateLeaseWithoutChangingExistingFiles() {
        assumeTrue(Platform.isLinux())
        val coverage = LeaseChildCoverage.prepare("provider")
        val cp = System.getProperty("graphite.lease.test.classpath") ?: System.getProperty("java.class.path")
        val java = Path.of(System.getProperty("java.home"), "bin", "java").toString()
        val child = ProcessBuilder(listOf(java, "-Xmx128m", "-XX:+ExitOnOutOfMemoryError",
            "-Djava.nio.file.spi.DefaultFileSystemProvider=${UnixUnavailableDefaultProvider::class.java.name}") +
            coverage.arguments + listOf("-cp", cp, LeaseDefaultProviderProcess::class.java.name))
            .redirectErrorStream(true).start()
        try {
            val output = CompletableFuture.supplyAsync { child.inputReader().readText() }
            check(child.waitFor(30, TimeUnit.SECONDS)) { "Default provider child timed out" }
            val text = output.get(5, TimeUnit.SECONDS)
            assertEquals(0, child.exitValue(), text)
            assertEquals(1, text.lineSequence().count { it == "verified:provider" }, text)
            LeaseChildCoverage.classReceipts().forEach { receipt ->
                assertEquals(1, text.lineSequence().count { it == receipt }, text)
            }
            coverage.requireReport()
        } finally {
            if (child.isAlive) child.destroyForcibly()
            check(child.waitFor(5, TimeUnit.SECONDS)) { "Default provider child did not terminate" }
        }
    }
}

internal object LeaseDefaultProviderProcess {
    @JvmStatic fun main(args: Array<String>) {
        check(args.isEmpty())
        val filesystem = FileSystems.getDefault()
        check(filesystem.provider() is UnixUnavailableDefaultProvider)
        val parent = Files.createTempDirectory("graphite-default-provider-").toRealPath()
        try {
            check(parent.fileSystem === filesystem)
            check(Files.getFileStore(parent).type().lowercase() in setOf("ext4", "xfs", "btrfs", "tmpfs"))
            val canary = Files.writeString(parent.resolve("existing"), "preserve this file")
            check(Files.readAttributes(canary, "basic:size")["size"] == Files.size(canary))
            val error = runCatching { Files.readAttributes(parent, "unix:uid,dev,ino,mode,nlink") }.exceptionOrNull()
            check(error is UnsupportedOperationException && error.message == "Unix attribute view is unavailable")
            check("unix" !in filesystem.supportedFileAttributeViews())
            val root = GraphLeaseRoots.create(parent)
            check(root.parent == parent && root.fileSystem === filesystem)
            check(root.fileName.toString().startsWith(".graphite-lease-"))
            val payload = Files.writeString(root.resolve("payload"), "usable fallback")
            check(Files.readString(payload) == "usable fallback")
            GraphLeaseRoots.remove(root)
            check(Files.notExists(root))
            check(Files.readString(canary) == "preserve this file")
            check(Files.list(parent).use { it.toList() } == listOf(canary))
            LeaseChildCoverage.classReceipts().forEach(::println)
            println("verified:provider")
        } finally {
            deleteFactDirectory(parent)
        }
    }
}
