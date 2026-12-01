package io.johnsonlee.graphite.webgraph

import com.sun.jna.Platform
import org.junit.Assume.assumeTrue
import java.io.UncheckedIOException
import java.nio.file.AccessDeniedException
import java.nio.file.Files
import java.nio.file.LinkOption.NOFOLLOW_LINKS
import java.nio.file.Path
import java.nio.file.attribute.PosixFilePermissions
import java.util.UUID
import java.util.concurrent.CompletableFuture
import java.util.concurrent.TimeUnit
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

/** Uses a pipe for readiness. The holder only exits after a command or an actual forced process termination. */
internal object LeaseHolderProcess {
    @JvmStatic fun main(args: Array<String>) {
        val roots = List(args[1].toInt()) {
            val root = GraphLeaseRoots.create(Path.of(args[0]))
            Files.writeString(Files.createDirectory(root.resolve("query")).resolve("payload"), "held")
            root
        }
        println(roots.joinToString("|"))
        System.out.flush()
        System.`in`.read()
        roots.forEach(GraphLeaseRoots::remove)
    }
}

class GraphLeaseRecoveryTest {
    private fun withParent(test: (Path) -> Unit) {
        assumeTrue(Platform.isLinux() || Platform.isMac())
        val parent = Files.createTempDirectory("graphite-recovery-test-").toRealPath()
        try {
            assumeTrue(Files.getFileStore(parent).type().lowercase() in setOf("apfs", "ext4", "xfs", "btrfs", "tmpfs"))
            test(parent)
        } finally { deleteFactDirectory(parent) }
    }

    private fun holder(parent: Path, count: Int, test: (Process, List<Path>) -> Unit) {
        val cp = System.getProperty("graphite.lease.test.classpath") ?: System.getProperty("java.class.path")
        val java = Path.of(System.getProperty("java.home"), "bin", "java").toString()
        val child = ProcessBuilder(java, "-Xmx128m", "-XX:+ExitOnOutOfMemoryError", "-cp", cp,
            LeaseHolderProcess::class.java.name, parent.toString(), count.toString())
            .redirectError(ProcessBuilder.Redirect.INHERIT).start()
        try {
            val line = CompletableFuture.supplyAsync { child.inputReader().readLine() }.get(15, TimeUnit.SECONDS)
            val roots = requireNotNull(line).split('|').map { Path.of(it) }
            assertEquals(count, roots.size)
            assertTrue(roots.all { it.parent.fileName.toString().startsWith("session-") })
            test(child, roots)
        } finally {
            child.destroyForcibly()
            assertTrue(child.waitFor(15, TimeUnit.SECONDS))
        }
    }

    private fun scan(parent: Path) {
        val root = GraphLeaseRoots.create(parent)
        GraphLeaseRoots.remove(root)
    }

    @Test fun foreignArenaFallsBackWithoutClaimingItsContents() = withParent { parent ->
        val arena = Files.createDirectory(parent.resolve(".graphite-leases-v1-${LeaseFileLock.effectiveUid()}"))
        val canary = Files.writeString(arena.resolve("foreign"), "keep")
        val root = GraphLeaseRoots.create(parent)
        try {
            assertEquals(parent, root.parent)
            Files.writeString(root.resolve("payload"), "fallback")
            assertEquals("fallback", Files.readString(root.resolve("payload")))
        } finally {
            GraphLeaseRoots.remove(root)
        }
        assertTrue(Files.notExists(root, NOFOLLOW_LINKS))
        assertEquals(listOf(canary), Files.list(arena).use { it.toList() })
        assertEquals("keep", Files.readString(canary))
    }

    @Test fun retirementCollisionRetainsBothDirectoriesAndReleasesTheSessionLockForRetry() = withParent { parent ->
        val root = GraphLeaseRoots.create(parent)
        val session = root.parent
        val id = session.fileName.toString().removePrefix("session-")
        val retired = Files.createDirectory(session.resolveSibling("retired-$id"))
        val canary = Files.writeString(retired.resolve("foreign"), "keep")
        val marker = session.resolve(".owner-v1")
        assertNull(LeaseFileLock.tryAcquire(marker)?.use { true })
        GraphLeaseRoots.remove(root)
        assertTrue(Files.notExists(root, NOFOLLOW_LINKS))
        assertNotNull(LeaseFileLock.tryAcquire(marker)).close()
        scan(parent)
        assertTrue(Files.isRegularFile(marker, NOFOLLOW_LINKS))
        assertEquals("keep", Files.readString(canary))
        Files.delete(canary)
        Files.delete(retired)
        scan(parent)
        assertTrue(Files.notExists(session, NOFOLLOW_LINKS))
        assertTrue(Files.notExists(retired, NOFOLLOW_LINKS))
    }

    @Test fun unreadablePayloadSurvivesCloseAndScavengingUntilPermissionsRecover() = withParent { parent ->
        assumeTrue("Permission denial requires an unprivileged owner", LeaseFileLock.effectiveUid() != 0)
        val root = GraphLeaseRoots.create(parent)
        val session = root.parent
        assertTrue(session.fileName.toString().startsWith("session-"))
        val retired = session.resolveSibling(session.fileName.toString().replaceFirst("session-", "retired-"))
        val query = Files.createDirectory(root.resolve("query"))
        val retainedQuery = retired.resolve(root.fileName).resolve("query")
        Files.writeString(query.resolve("payload"), "must survive failed cleanup")
        val readable = PosixFilePermissions.fromString("rwx------")
        try {
            Files.setPosixFilePermissions(query, PosixFilePermissions.fromString("---------"))
            val failure = assertFailsWith<UncheckedIOException> { GraphLeaseRoots.remove(root) }
            assertTrue(failure.cause is AccessDeniedException, failure.toString())
            assertTrue(Files.isDirectory(retired, NOFOLLOW_LINKS))
            assertNotNull(LeaseFileLock.tryAcquire(retired.resolve(".owner-v1"))).close()

            // A subsequent scan must still provide a usable lease, without deleting
            // the inaccessible retired generation or retaining its session lock.
            val usable = GraphLeaseRoots.create(parent)
            try {
                Files.writeString(usable.resolve("payload"), "new lease works")
                assertEquals("new lease works", Files.readString(usable.resolve("payload")))
                assertTrue(Files.isDirectory(retired, NOFOLLOW_LINKS))
                assertNotNull(LeaseFileLock.tryAcquire(retired.resolve(".owner-v1"))).close()
            } finally {
                GraphLeaseRoots.remove(usable)
            }

            Files.setPosixFilePermissions(retainedQuery, readable)
            assertEquals("must survive failed cleanup", Files.readString(retainedQuery.resolve("payload")))
            scan(parent)
            assertTrue(Files.notExists(retired, NOFOLLOW_LINKS))
        } finally {
            // Restore access even if an assertion fails, so the fixture cannot poison later tests.
            listOf(query, retainedQuery).filter { Files.exists(it, NOFOLLOW_LINKS) }.forEach {
                Files.setPosixFilePermissions(it, readable)
            }
        }
    }

    @Test fun nativeLockRefusesSymlinksAndRemainsExclusiveUntilReleased() {
        assumeTrue(Platform.isLinux() || Platform.isMac())
        assumeTrue(Platform.is64Bit() && (Platform.isARM() || Platform.isIntel()))
        val parent = Files.createTempDirectory("graphite-lock-test-")
        try {
            if (Platform.isMac()) {
                val fifo = parent.resolve("pipe")
                val process = ProcessBuilder("/usr/bin/mkfifo", fifo.toString()).start()
                assertTrue(process.waitFor(10, TimeUnit.SECONDS))
                assertEquals(0, process.exitValue())
                val failure = assertFailsWith<java.io.IOException> { LeaseFileLock.tryAcquire(fifo)?.close() }
                assertTrue(failure.message.orEmpty().startsWith("Cannot lock $fifo (errno "), failure.message)
                assertTrue(Files.readAttributes(fifo, java.nio.file.attribute.BasicFileAttributes::class.java, NOFOLLOW_LINKS).isOther)
            }
            val file = Files.createFile(parent.resolve("owner"))
            val alias = Files.createSymbolicLink(parent.resolve("alias"), file)
            assertFailsWith<java.io.IOException> { LeaseFileLock.tryAcquire(alias)?.close() }
            assertNotNull(LeaseFileLock.tryAcquire(file)).use {
                assertNull(LeaseFileLock.tryAcquire(file)?.use { true })
                // Closing the unsuccessful descriptor must leave the first lock held.
                assertNull(LeaseFileLock.tryAcquire(file)?.use { true })
            }
            assertNotNull(LeaseFileLock.tryAcquire(file)).close()
        } finally {
            deleteFactDirectory(parent)
        }
    }

    @Test fun otherJvmCannotTakeLiveLockAndReclaimsAfterForcedExit() = withParent { parent ->
        val legacy = Files.createDirectory(parent.resolve(".graphite-lease-historical"))
        val survivor = Files.writeString(legacy.resolve("graph"), "preserve")
        holder(parent, 1) { child, roots ->
            val live = roots.single()
            scan(parent)
            assertEquals("held", Files.readString(live.resolve("query/payload")))
            child.destroyForcibly()
            assertTrue(child.waitFor(15, TimeUnit.SECONDS))
            scan(parent)
            assertTrue(Files.notExists(live.parent, NOFOLLOW_LINKS))
            assertEquals("preserve", Files.readString(survivor))
        }
    }

    @Test fun nestedMountIsDetectedEvenWhenItsDeviceMatchesTheSource() = withParent { parent ->
        val root = parent.resolve("lease with spaces")
        val escaped = root.toString().replace(" ", "\\040")
        val mounts = parent.resolve("mountinfo")
        Files.writeString(mounts, "41 20 8:1 / / rw - ext4 /dev/a rw\n")
        assertTrue(!hasNestedLeaseMount(root, mounts))
        Files.writeString(mounts, "42 41 8:1 /elsewhere $escaped/query/data rw - ext4 /dev/a rw\n")
        assertTrue(hasNestedLeaseMount(root, mounts))
        Files.writeString(mounts, "incomplete\n")
        assertTrue(hasNestedLeaseMount(root, mounts))
    }

    @Test fun independentScavengersCanRaceOnTheSameDeadOwner() = withParent { parent ->
        holder(parent, 1) { owner, roots ->
            owner.destroyForcibly()
            assertTrue(owner.waitFor(15, TimeUnit.SECONDS))
            val start = java.util.concurrent.CountDownLatch(1)
            val scanners = List(2) {
                CompletableFuture.runAsync {
                    start.await()
                    holder(parent, 1) { child, current ->
                        assertEquals("held", Files.readString(current.single().resolve("query/payload")))
                        child.outputStream.close()
                        assertTrue(child.waitFor(15, TimeUnit.SECONDS))
                        assertEquals(0, child.exitValue())
                    }
                }
            }
            start.countDown()
            CompletableFuture.allOf(*scanners.toTypedArray()).get(30, TimeUnit.SECONDS)
            assertTrue(Files.notExists(roots.single().parent, NOFOLLOW_LINKS))
        }
    }

    @Test fun retiredSessionResumesWithItsLockAndLeavesUnprovenEntriesAlone() = withParent { parent ->
        val canary = Files.writeString(parent.resolve("canary"), "keep")
        holder(parent, 3) { child, roots ->
            val session = roots.first().parent
            val arena = session.parent
            val retired = session.resolveSibling(session.fileName.toString().replaceFirst("session-", "retired-"))
            val forged = Files.createSymbolicLink(arena.resolve("session-${UUID.randomUUID()}"), parent)
            Files.createSymbolicLink(roots[0].resolve("query/trap"), canary)
            Files.setPosixFilePermissions(roots[1].resolve(".owner-v1"), PosixFilePermissions.fromString("rw-r--r--"))
            ExclusiveGraphRename.current().move(session, retired)
            scan(parent)
            assertTrue(roots.all { Files.isRegularFile(retired.resolve(it.fileName).resolve("query/payload")) })
            child.destroyForcibly()
            assertTrue(child.waitFor(15, TimeUnit.SECONDS))
            scan(parent)
            assertTrue(Files.isSymbolicLink(forged))
            assertTrue(Files.isSymbolicLink(retired.resolve(roots[0].fileName).resolve("query/trap")))
            assertEquals("held", Files.readString(retired.resolve(roots[1].fileName).resolve("query/payload")))
            assertTrue(Files.notExists(retired.resolve(roots[2].fileName), NOFOLLOW_LINKS))
            assertEquals("keep", Files.readString(canary))
        }
    }
}
