package io.johnsonlee.graphite.webgraph

import com.sun.jna.Function
import com.sun.jna.Native
import com.sun.jna.NativeLibrary
import com.sun.jna.Platform
import com.sun.jna.Pointer
import com.sun.jna.WString
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.schema.DefinitionId
import io.johnsonlee.graphite.schema.FactDataset
import io.johnsonlee.graphite.schema.FactValue
import org.junit.Assume.assumeTrue
import com.sun.nio.file.ExtendedOpenOption
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.IOException
import java.nio.file.AccessDeniedException
import java.nio.file.AtomicMoveNotSupportedException
import java.nio.file.FileSystems
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.StandardCopyOption.ATOMIC_MOVE
import java.nio.file.StandardCopyOption.REPLACE_EXISTING
import java.nio.file.StandardOpenOption.READ
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNotEquals
import kotlin.test.assertNotNull
import kotlin.test.assertTrue

class WindowsFileIdentityTest {
    @Test
    fun acquiredHandleIsReleasedOnceEvenWhenIdentificationFails() {
        var opens = 0
        var closes = 0
        val key = WindowsFileId(1, 2, 3)
        val handle = Pointer.createConstant(17L)
        val path = Path.of("test")
        val calls = object : WindowsIdentityCalls {
            override fun open(path: Path) = handle.also { opens++ }
            override fun identify(handle: Pointer, directory: Boolean): WindowsFileId {
                if (!directory) throw IOException("Unexpected file type")
                return key
            }
            override fun close(handle: Pointer) { closes++ }
        }
        val owner = WindowsIdentity.pin(path, true, calls)
        assertEquals(key, owner.id)
        assertEquals(0, closes)
        owner.close()
        owner.close()
        assertEquals(1, closes)
        assertFailsWith<IOException> { WindowsIdentity.pin(path, false, calls) }
        assertEquals(2, opens)
        assertEquals(2, closes)
    }

    @Test
    fun failedIdentificationRetainsItsCauseWhenCleanupAlsoFails() {
        val identification = IOException("identity unavailable")
        val cleanup = IOException("close failed")
        var closes = 0
        val calls = object : WindowsIdentityCalls {
            override fun open(path: Path) = Pointer.createConstant(17L)
            override fun identify(handle: Pointer, directory: Boolean): WindowsFileId = throw identification
            override fun close(handle: Pointer) {
                closes++
                throw cleanup
            }
        }
        val failure = assertFailsWith<IOException> { WindowsIdentity.pin(Path.of("test"), true, calls) }
        assertEquals(identification, failure)
        assertEquals(listOf(cleanup), failure.suppressed.toList())
        assertEquals(1, closes)
    }

    @Test
    fun missingPathReportsCreateFileFailureWithPathAndWin32Code() {
        assumeTrue("Requires the Windows kernel file-identity API", Platform.isWindows())
        val root = Files.createTempDirectory("windows-missing-identity")
        try {
            val missing = root.resolve("missing")
            val failure = assertFailsWith<IOException> { WindowsIdentity.pin(missing, false).use { it.id } }
            val prefix = Regex.escape("CreateFileW($missing) failed (Win32 error ")
            assertTrue(Regex("${prefix}[1-9][0-9]*\\)").matches(failure.message.orEmpty()), failure.message)
        } finally {
            Files.delete(root)
        }
    }

    @Test
    fun fileRejectedAsDirectoryRetainsContentsAndCanBePinnedAsFile() {
        assumeTrue("Requires the Windows kernel file-identity API", Platform.isWindows())
        val file = Files.createTempFile("windows-file-identity", ".txt")
        try {
            Files.writeString(file, "original graph content")
            val original = WindowsIdentity.pin(file, false).use { it.id }
            val failure = assertFailsWith<IOException> { WindowsIdentity.pin(file, true).use { it.id } }
            assertEquals("Unexpected file type while verifying graph identity", failure.message)
            assertEquals(original, WindowsIdentity.pin(file, false).use { it.id })
            assertEquals("original graph content", Files.readString(file))
        } finally {
            Files.delete(file)
        }
    }

    @Test
    fun nativeDeviceWithoutFileInformationIsRejectedWithoutBreakingRegularFileIdentity() {
        assumeTrue("Requires the Windows kernel file-identity API", Platform.isWindows())
        val file = Files.createTempFile("windows-identity-after-device", ".txt")
        try {
            Files.writeString(file, "preserve regular file")
            val before = WindowsIdentity.pin(file, false).use { it.id }
            // WindowsPathParser rejects GLOBALROOT. Open the actual NT device with
            // its raw native name; identify/close still use the production kernel calls.
            val kernel = NativeLibrary.getInstance("kernel32")
            val readAttributes = 0x80
            val shareReadWriteDelete = 7
            val openExisting = 3
            val handle = kernel.getFunction("CreateFileW", Function.ALT_CONVENTION).invokePointer(arrayOf(
                WString("""\\?\GLOBALROOT\Device\Null"""), readAttributes, shareReadWriteDelete,
                null, openExisting, 0, null
            ))
            val invalid32 = Native.POINTER_SIZE == Int.SIZE_BYTES && Pointer.nativeValue(handle).toInt() == -1
            assertTrue(handle != null && handle != Pointer.createConstant(-1L) && !invalid32,
                "Native Null device open failed: ${Native.getLastError()}")
            var transferred = false
            var closes = 0
            try {
                val calls = object : WindowsIdentityCalls by KernelFileIdentity {
                    override fun open(path: Path): Pointer {
                        assertEquals(file, path)
                        transferred = true
                        return handle
                    }
                    override fun close(handle: Pointer) {
                        KernelFileIdentity.close(handle)
                        closes++
                    }
                }
                val failure = assertFailsWith<IOException> { WindowsIdentity.pin(file, false, calls).use { it.id } }
                val prefix = Regex.escape("GetFileInformationByHandleEx failed (Win32 error ")
                assertTrue(Regex("${prefix}[1-9][0-9]*\\)").matches(failure.message.orEmpty()), failure.message)
                assertEquals(1, closes)
                assertTrue(failure.suppressed.isEmpty(), "The original native failure must not hide a cleanup failure")
            } finally {
                if (!transferred) KernelFileIdentity.close(handle)
            }
            assertEquals(before, WindowsIdentity.pin(file, false).use { it.id })
            assertEquals("preserve regular file", Files.readString(file))
        } finally {
            Files.delete(file)
        }
    }

    private fun saveGeneration(path: Path, value: Int) {
        val graph = DefaultGraph.Builder().apply { addNode(IntConstant(NodeId(0), value)) }.build()
        val source = V3Fixture.dataset()
        val facts = object : FactDataset by source {
            override fun records(family: DefinitionId) = source.records(family).map {
                it.copy(roles = mapOf("text" to FactValue.Text("$value/${it.reference.id}")))
            }
        }
        GraphStore.save(graph, facts, path, producerNodeScope = source.baseBinding)
    }

    private fun checkGeneration(snapshot: GraphDatasetSnapshot, value: Int) {
        assertEquals(value, (snapshot.graph.node(NodeId(0)) as IntConstant).value)
        val facts = assertNotNull(snapshot.facts)
        val family = facts.inventory.single()
        val ids = listOf("direct", "empty", "batched", "derived", "cycle")
        assertEquals(ids.size.toULong(), family.count)
        assertEquals(ids.map { it to FactValue.Text("$value/$it") },
            facts.records(family.definition.id).map { it.reference.id to it.roles["text"] }.toList())
    }

    private fun checkDirectoryReplacement(mode: GraphStore.LoadMode) {
        val root = Files.createTempDirectory("windows-retained-generation")
        try {
            val target = root.resolve("target")
            val staged = root.resolve("staged")
            saveGeneration(target, 1)
            saveGeneration(staged, 2)
            GraphStore.openDataset(target, mode).use { retained ->
                val rename = ExclusiveGraphRename.current()
                rename.move(target, root.resolve("retired"))
                rename.move(staged, target)
                GraphStore.openDataset(target, mode).use { current ->
                    checkGeneration(retained, 1)
                    checkGeneration(current, 2)
                }
            }
        } finally {
            deleteFactDirectory(root)
        }
    }

    // This fixture's future header and relative name exercise the commit primitive only.
    private fun writeTestCarrier(path: Path) {
        DataOutputStream(Files.newOutputStream(path)).use { out ->
            out.writeInt(NodeSerializer.MAGIC_NODEDATA or 0xff)
            out.writeUTF("generation-b")
        }
    }

    private fun checkRetainedAcrossFileReplacement(mode: GraphStore.LoadMode) {
        val root = Files.createTempDirectory("atomic-carrier-snapshot")
        try {
            val target = root.resolve("target")
            val slot = target.resolve(GraphStore.NODE_DATA_FILE)
            val staged = root.resolve("staged")
            saveGeneration(target, 1)
            saveGeneration(staged, 2)
            assertEquals(NodeSerializer.FORMAT_VERSION, readGraphNodeDataHeader(target).first)
            GraphStore.openDataset(target, mode).use { retained ->
                ExclusiveGraphRename.current().move(staged, target.resolve("generation-b"))
                val pending = root.resolve("complete-carrier")
                writeTestCarrier(pending)
                Files.move(pending, slot, ATOMIC_MOVE, REPLACE_EXISTING)
                checkGeneration(retained, 1)
                val child = DataInputStream(Files.newInputStream(slot)).use { input ->
                    assertEquals(NodeSerializer.MAGIC_NODEDATA or 0xff, input.readInt())
                    val name = input.readUTF()
                    assertEquals("generation-b", name)
                    assertEquals(-1, input.read())
                    target.resolve(name)
                }
                GraphStore.openDataset(child, mode).use { checkGeneration(it, 2) }
                assertFalse(Files.exists(pending))
            }
        } finally {
            deleteFactDirectory(root)
        }
    }

    @Test
    fun atomicCarrierReplacementKeepsEagerFactSnapshot() =
        checkRetainedAcrossFileReplacement(GraphStore.LoadMode.EAGER)

    @Test
    fun atomicCarrierReplacementKeepsMappedFactSnapshot() =
        checkRetainedAcrossFileReplacement(GraphStore.LoadMode.MAPPED)

    private fun tryCarrierReplacement(
        pending: Path, slot: Path, original: ByteArray, carrier: ByteArray
    ): Boolean = try {
        Files.move(pending, slot, ATOMIC_MOVE, REPLACE_EXISTING)
        true
    } catch (denied: AccessDeniedException) {
        if (!Platform.isWindows()) throw denied
        assertEquals(pending.toString(), denied.file)
        assertEquals(slot.toString(), denied.otherFile)
        assertContentEquals(original, Files.readAllBytes(slot))
        assertContentEquals(carrier, Files.readAllBytes(pending))
        false
    }

    @Test
    fun ordinaryOpenStreamReadsOriginalBytesAcrossCarrierReplacementOrExplicitDenial() {
        val root = Files.createTempDirectory("atomic-carrier-open-stream")
        try {
            val target = root.resolve("target")
            saveGeneration(target, 1)
            val slot = target.resolve(GraphStore.NODE_DATA_FILE)
            val pending = root.resolve("complete-carrier")
            writeTestCarrier(pending)
            val original = Files.readAllBytes(slot)
            val carrier = Files.readAllBytes(pending)
            val replaced = Files.newInputStream(slot).use { oldHandle ->
                val moved = tryCarrierReplacement(pending, slot, original, carrier)
                assertContentEquals(original, oldHandle.readAllBytes())
                moved
            }
            println("Ordinary open-stream carrier replacement: " + if (replaced) "succeeded" else "access denied")
            if (!replaced) {
                GraphStore.openDataset(target).use { checkGeneration(it, 1) }
                Files.move(pending, slot, ATOMIC_MOVE, REPLACE_EXISTING)
            }
            assertContentEquals(carrier, Files.readAllBytes(slot))
            assertFalse(Files.exists(pending))
        } finally {
            deleteFactDirectory(root)
        }
    }

    @Test
    fun deniedWindowsCarrierReplacementPreservesBothFiles() {
        assumeTrue("Requires Windows delete sharing", Platform.isWindows())
        val root = Files.createTempDirectory("atomic-carrier-sharing")
        try {
            val target = root.resolve("target")
            saveGeneration(target, 1)
            val slot = target.resolve(GraphStore.NODE_DATA_FILE)
            val pending = root.resolve("complete-carrier")
            writeTestCarrier(pending)
            val original = Files.readAllBytes(slot)
            val carrier = Files.readAllBytes(pending)
            Files.newByteChannel(slot, setOf(READ, ExtendedOpenOption.NOSHARE_DELETE)).use {
                assertFailsWith<IOException> { Files.move(pending, slot, ATOMIC_MOVE, REPLACE_EXISTING) }
                assertContentEquals(original, Files.readAllBytes(slot))
                assertContentEquals(carrier, Files.readAllBytes(pending))
            }
            GraphStore.openDataset(target).use { snapshot -> checkGeneration(snapshot, 1) }
            Files.move(pending, slot, ATOMIC_MOVE, REPLACE_EXISTING)
            assertContentEquals(carrier, Files.readAllBytes(slot))
        } finally {
            deleteFactDirectory(root)
        }
    }

    @Test
    fun unsupportedAtomicCarrierReplacementLeavesOriginalGenerationReadable() {
        val root = Files.createTempDirectory("atomic-carrier-unsupported")
        try {
            val target = root.resolve("target")
            saveGeneration(target, 1)
            val slot = target.resolve(GraphStore.NODE_DATA_FILE)
            val original = Files.readAllBytes(slot)
            FileSystems.newFileSystem(root.resolve("separate.zip"), mapOf("create" to "true")).use { archive ->
                val pending = archive.getPath("/complete-carrier")
                writeTestCarrier(pending)
                val carrier = Files.readAllBytes(pending)
                assertFailsWith<AtomicMoveNotSupportedException> { Files.move(pending, slot, ATOMIC_MOVE, REPLACE_EXISTING) }
                assertContentEquals(original, Files.readAllBytes(slot))
                assertContentEquals(carrier, Files.readAllBytes(pending))
            }
            GraphStore.openDataset(target).use { checkGeneration(it, 1) }
        } finally {
            deleteFactDirectory(root)
        }
    }

    @Test
    fun retainedDatasetReadsItsGenerationAfterTwoExclusiveDirectoryRenames() {
        assumeTrue("Requires native directory rename", Platform.isWindows() || Platform.isMac() || Platform.isLinux())
        for (mode in listOf(GraphStore.LoadMode.EAGER, GraphStore.LoadMode.MAPPED)) checkDirectoryReplacement(mode)
    }

    @Test
    fun sameSourceQualifiedSaveChecksTheDirectoryObjectEvenWhenAllFilesAreHardLinks() {
        assumeTrue("Requires the Windows kernel file-identity API", Platform.isWindows())
        val root = Files.createTempDirectory("windows-source-identity")
        try {
            val path = root.resolve("graph")
            V3Fixture.write(path)
            val twin = Files.createDirectory(root.resolve("twin"))
            Files.list(path).use { entries -> entries.forEach { Files.createLink(twin.resolve(it.fileName), it) } }
            val original = WindowsIdentity.pin(path, true).use { it.id }
            assertNotEquals(original, WindowsIdentity.pin(twin, true).use { it.id })
            GraphStore.openDataset(path).use { snapshot ->
                GraphStore.save(snapshot.graph, path)
                assertFailsWith<IllegalArgumentException> { GraphStore.save(snapshot.graph, twin) }
                assertEquals(original, WindowsIdentity.pin(path, true).use { it.id })
            }
            V3Fixture.check(path)
        } finally {
            deleteFactDirectory(root)
        }
    }
}
