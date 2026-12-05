package io.johnsonlee.graphite.webgraph

import com.sun.jna.Platform
import org.junit.Assume.assumeTrue
import java.lang.reflect.InvocationTargetException
import java.nio.file.AccessDeniedException
import java.nio.file.Files
import java.nio.file.NoSuchFileException
import java.nio.file.Path
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertSame
import kotlin.test.assertTrue

class LeaseAdmissionRaceTest {
    private fun withParent(block: (Path) -> Unit) {
        assumeTrue(Platform.isLinux() || Platform.isMac())
        val parent = Files.createTempDirectory("graphite-admission-race-").toRealPath()
        try {
            assumeTrue(Files.getFileStore(parent).type().lowercase() in setOf("apfs", "ext4", "xfs", "btrfs", "tmpfs"))
            block(parent)
        } finally { deleteFactDirectory(parent) }
    }

    private fun reclaim(session: Path, acquire: (Path) -> LeaseFileLock?) {
        val method = GraphLeaseRoots::class.java.getDeclaredMethod(
            "reclaim", Path::class.java, String::class.java, Integer.TYPE, Function1::class.java
        ).apply { isAccessible = true }
        method.invoke(GraphLeaseRoots, session, session.fileName.toString().removePrefix("session-"),
            LeaseFileLock.effectiveUid(), acquire)
    }

    @Test
    fun peerRetirementBetweenAuthenticationAndNativeOpenIsAnAbsentCandidate() = withParent { parent ->
        for (replace in listOf(false, true)) {
            val root = GraphLeaseRoots.create(parent)
            val session = root.parent
            assertTrue(session.fileName.toString().startsWith("session-"))
            var admitted = false
            reclaim(session) { marker ->
                admitted = true
                assertEquals(session.resolve(".owner-v1"), marker)
                // Run the actual owner's close at the pre-lock boundary, not a timed race.
                GraphLeaseRoots.remove(root)
                if (replace) Files.writeString(Files.createDirectory(session).resolve("foreign"), "retain")
                val missing = assertFailsWith<NoSuchFileException> { LeaseFileLock.tryAcquire(marker) }
                assertEquals(marker.toString(), missing.file)
                throw missing
            }
            assertTrue(admitted, "the candidate was authenticated before its owner retired it")
            assertTrue(Files.notExists(root))
            if (replace) assertEquals("retain", Files.readString(session.resolve("foreign")))
            else assertTrue(Files.notExists(session))
        }
    }

    @Test
    fun nonmissingAdmissionErrorsPropagateWithoutDeletingTheLiveLease() = withParent { parent ->
        val root = GraphLeaseRoots.create(parent)
        val payload = Files.writeString(root.resolve("payload"), "live")
        try {
            val denied = AccessDeniedException(root.parent.resolve(".owner-v1").toString())
            val error = assertFailsWith<InvocationTargetException> { reclaim(root.parent) { throw denied } }
            assertSame(denied, error.cause)
            assertEquals("live", Files.readString(payload))
        } finally { GraphLeaseRoots.remove(root) }
    }
}
