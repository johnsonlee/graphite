package io.johnsonlee.graphite.webgraph

import com.sun.jna.Platform
import org.junit.Assume.assumeTrue
import java.nio.file.Files
import java.nio.file.Path
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue

class LeaseArenaPublicationTest {
    @Test
    fun losingArenaPublicationPreservesTheWinnerAndRemovesOnlyItsPrivateStage() {
        assumeTrue(Platform.isLinux() || Platform.isMac())
        val parent = Files.createTempDirectory("graphite-arena-collision-").toRealPath()
        try {
            assumeTrue(Files.getFileStore(parent).type().lowercase() in setOf("apfs", "ext4", "xfs", "btrfs", "tmpfs"))
            val root = GraphLeaseRoots.create(parent)
            try {
                val session = root.parent
                assertTrue(session.fileName.toString().startsWith("session-"))
                val arena = session.parent
                val arenaMarker = Files.readAllBytes(arena.resolve(".owner-v1")).toList()
                val payload = Files.writeString(root.resolve("payload"), "winner must survive")
                val before = Files.list(parent).use { it.toList().toSet() }

                // Enter at the publication boundary with a winner already present.
                // This deterministically exercises the real native no-replace failure,
                // without depending on two processes reaching a scheduler barrier.
                val publish = GraphLeaseRoots::class.java.getDeclaredMethod(
                    "initializeArena", Path::class.java, Integer.TYPE
                ).apply { isAccessible = true }
                publish.invoke(GraphLeaseRoots, arena, LeaseFileLock.effectiveUid())

                assertEquals(before, Files.list(parent).use { it.toList().toSet() })
                assertEquals(arenaMarker, Files.readAllBytes(arena.resolve(".owner-v1")).toList())
                assertEquals("winner must survive", Files.readString(payload))
                assertNull(LeaseFileLock.tryAcquire(session.resolve(".owner-v1"))?.use { true })
            } finally {
                GraphLeaseRoots.remove(root)
            }
            assertTrue(Files.notExists(root))
        } finally {
            deleteFactDirectory(parent)
        }
    }
}
