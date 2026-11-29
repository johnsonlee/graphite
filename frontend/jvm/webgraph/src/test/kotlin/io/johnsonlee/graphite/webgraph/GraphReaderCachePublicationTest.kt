package io.johnsonlee.graphite.webgraph

import com.google.common.jimfs.Configuration
import com.google.common.jimfs.Jimfs
import java.nio.file.Files
import java.nio.file.attribute.BasicFileAttributes
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class GraphReaderCachePublicationTest {
    @Test
    fun nativeDirectoryHandleRefusesToPublishIntoAReplacement() {
        val root = Files.createTempDirectory("graph-cache-handle")
        try {
            val source = Files.createDirectory(root.resolve("graph"))
            val view = Files.createDirectory(root.resolve("view"))
            val key = Files.readAttributes(source, BasicFileAttributes::class.java).fileKey()
            val id = PosixDirectoryId.read(source, key)
            val name = BACKWARD_DATA
            Files.writeString(view.resolve(name), "index")
            assertTrue(id.publish(source, view, arrayOf(name)))
            assertTrue(Files.isSameFile(source.resolve(name), view.resolve(name)))
            Files.move(source, root.resolve("displaced"))
            assertFalse(id.publish(source, view, arrayOf(name)))
            Files.createDirectory(source)
            assertFalse(id.publish(source, view, arrayOf(name)))
            assertTrue(Files.notExists(source.resolve(name)))
        } finally { deleteFactDirectory(root) }
    }

    @Test
    fun secureDirectoryPublicationChecksThePinnedDestinationAndRetainsPrivateData() {
        Jimfs.newFileSystem(Configuration.unix()).use { fs ->
            val source = Files.createDirectory(fs.getPath("/graph"))
            val view = Files.createDirectory(fs.getPath("/query"))
            val key = Files.readAttributes(source, BasicFileAttributes::class.java).fileKey()
            GraphReaderCaches.register(view, source, key, factBearing = false)
            try {
                assertFalse(GraphReaderCaches.publish(view, BACKWARD_DATA))
                Files.writeString(view.resolve(BACKWARD_DATA), "index")
                assertTrue(GraphReaderCaches.publish(view, BACKWARD_DATA))
                assertTrue(Files.isSameFile(source.resolve(BACKWARD_DATA), view.resolve(BACKWARD_DATA)))
                Files.move(source, fs.getPath("/old"))
                Files.createDirectory(source)
                assertFalse(GraphReaderCaches.publish(view, BACKWARD_DATA))
                assertTrue(Files.notExists(source.resolve(BACKWARD_DATA)))
                assertEquals("index", Files.readString(view.resolve(BACKWARD_DATA)))
            } finally { GraphReaderCaches.forget(view) }
        }
    }
}
