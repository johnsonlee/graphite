package io.johnsonlee.graphite.webgraph

import com.sun.jna.Native
import com.sun.jna.Platform
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.graph.UnsupportedGraphEncodingException
import java.io.File
import java.io.IOException
import java.nio.file.Files
import java.nio.file.Path
import java.util.HexFormat
import java.util.concurrent.TimeUnit
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNull

class DirectoryGenerationTest {
    private val wire = HexFormat.of().parseHex("47524eff4744495201000102030405060708090a0b0c0d0e0f")
    private val child = ".graphite-gen-000102030405060708090a0b0c0d0e0f"

    @Test fun carrierSelectsTheOneDeclaredFlatGeneration() {
        val root = Files.createTempDirectory("directory-generation-selector")
        try {
            val file = root.resolve(GraphStore.NODE_DATA_FILE)
            assertNull(DirectoryGeneration.read(root))
            V3Fixture.write(root.resolve(child))
            DirectoryGeneration.fromToken(ByteArray(16) { it.toByte() }).write(file)
            assertContentEquals(wire, Files.readAllBytes(file))
            val generation = requireNotNull(DirectoryGeneration.read(root))
            assertEquals(child, generation.child)
            assertEquals(root.resolve(child), generation.locate(root))
            assertFailsWith<UnsupportedGraphEncodingException> { readGraphNodeDataHeader(root) }
            GraphStore.openDataset(root).use { snapshot ->
                assertEquals(V3Fixture.dataset().inventory, requireNotNull(snapshot.facts).inventory)
            }
        } finally {
            deleteFactDirectory(root)
        }
    }

    private fun checkGraph(path: Path, value: Int) = GraphStore.openDataset(path).use {
        assertEquals(value, (it.graph.node(NodeId(0)) as IntConstant).value)
        val facts = requireNotNull(it.facts)
        assertEquals(5, facts.records(facts.inventory.single().definition.id).count())
    }

    private fun writeGraph(path: Path, value: Int) {
        val model = DefaultGraph.Builder().apply { addNode(IntConstant(NodeId(0), value)) }.build()
        val facts = V3Fixture.dataset()
        GraphStore.save(model, facts, path, producerNodeScope = facts.baseBinding)
    }

    @Test fun flatPreparationKeepsAReadableAndCommittedUpdatesSelectExactlyOneGeneration() {
        val dir = Files.createTempDirectory("graph-publication-transition")
        try {
            val target = dir.resolve("live")
            val source = dir.resolve("source")
            writeGraph(target, 1)
            writeGraph(source, 2)
            GraphStore.openDataset(target).use { a ->
                publishBuildGraph(target) { stage ->
                    copyGraphEntries(source, stage)
                    checkGraph(target, 1)
                    assertNull(DirectoryGeneration.read(target))
                }
                checkGraph(target, 2)
                assertEquals(1, (a.graph.node(NodeId(0)) as IntConstant).value)
                assertFailsWith<IllegalArgumentException> { GraphStore.save(a.graph, target) }
            }
            val first = requireNotNull(DirectoryGeneration.read(target)).child
            GraphStore.openDataset(target).use { b ->
                GraphStore.save(b.graph, target)
                assertEquals(first, DirectoryGeneration.read(target)?.child)
                publishBuildGraph(target) { copyGraphEntries(source, it) }
                kotlin.test.assertNotEquals(first, DirectoryGeneration.read(target)?.child)
                assertEquals(2, (b.graph.node(NodeId(0)) as IntConstant).value)
            }
        } finally {
            deleteFactDirectory(dir)
        }
    }

    @Test fun cancelledPreparationPreservesFlatDataAndUnrecognizedControls() {
        val dir = Files.createTempDirectory("graph-publication-interrupted")
        try {
            val target = dir.resolve("live")
            writeGraph(target, 1)
            val old = Files.readAllBytes(target.resolve(GraphStore.NODE_DATA_FILE))
            assertFailsWith<IOException> {
                publishBuildGraph(target) { stage ->
                    Files.writeString(stage.resolve("foreign-note"), "keep")
                    throw IOException("interrupted before commit")
                }
            }
            assertContentEquals(old, Files.readAllBytes(target.resolve(GraphStore.NODE_DATA_FILE)))
            checkGraph(target, 1)
            val foreign = Files.list(target).use { items ->
                items.filter { Files.isRegularFile(it.resolve("foreign-note")) }.findFirst().orElseThrow()
            }
            assertEquals("keep", Files.readString(foreign.resolve("foreign-note")))
            val source = dir.resolve("next")
            writeGraph(source, 2)
            publishBuildGraph(target) { copyGraphEntries(source, it) }
            checkGraph(target, 2)
            assertEquals("keep", Files.readString(foreign.resolve("foreign-note")))
            Files.writeString(target.resolve(DirectoryWriterLock.NAME), "malformed control")
            assertFailsWith<IllegalArgumentException> { publishBuildGraph(target) { error("must reject before writing") } }
            assertEquals("malformed control", Files.readString(target.resolve(DirectoryWriterLock.NAME)))
        } finally {
            deleteFactDirectory(dir)
        }
    }

    @Test fun failedProducerRetainsUnrecognizedFilesAndReclaimsOnlyOwnedManifest() {
        val dir = Files.createTempDirectory("graph-producer-rejection")
        try {
            val target = dir.resolve("live")
            writeGraph(target, 1)
            lateinit var unknown: Path
            val unrelated = assertFailsWith<IllegalArgumentException> {
                publishBuildGraph(target) { stage -> unknown = Files.writeString(stage.resolve("note"), "keep") }
            }
            assertEquals("Unrelated file in new graph generation", unrelated.message)
            assertEquals("keep", Files.readString(unknown))
            val source = dir.resolve("source")
            writeGraph(source, 2)
            lateinit var invalid: Path
            val failure = assertFailsWith<IllegalArgumentException> {
                publishBuildGraph(target) { stage ->
                    invalid = stage
                    copyGraphEntries(source, stage)
                    val manifest = Files.createDirectories(stage.resolve("META-INF")).resolve("graphite.manifest")
                    Files.writeString(manifest, "owned")
                    Files.writeString(stage.resolve(FACT_CATALOG_SEAL), "invalid")
                }
            }
            assertEquals("Fact catalogue digest mismatch", failure.message)
            kotlin.test.assertTrue(Files.notExists(invalid))
            checkGraph(target, 1)
            assertEquals("keep", Files.readString(unknown))
        } finally {
            deleteFactDirectory(dir)
        }
    }

    private fun physicalInventory(root: Path): Map<String, FactSeal?> =
        Files.walk(root).use { paths ->
            paths.skip(1).toList().associate { path ->
                root.relativize(path).joinToString("/") to if (Files.isDirectory(path)) null else factSeal(path)
            }
        }

    @Test fun flatGraphWithAbandonedPreparationAndAttachmentsCanBeResavedAndRebuilt() {
        val dir = Files.createTempDirectory("graph-generation-crash-state")
        try {
            val target = System.getenv("GRAPHITE_JVM_CARRIER_FIXTURE_OUT")?.let(Path::of) ?: dir.resolve("flat")
            require(Files.notExists(target)) { "Fixture output already exists: $target" }
            writeGraph(target, 1)
            // Crash state before the atomic move: an incomplete child and a pending carrier are still public files.
            val attachment = Files.createDirectories(target.resolve(child).resolve("empty"))
            val note = Files.writeString(attachment.parent.resolve("foreign-note"), "original attachment")
            val pending = Files.write(target.resolve(".graphite-carrier-abandoned.tmp"), wire)
            val original = physicalInventory(target)
            GraphStore.openDataset(target).use { current ->
                GraphStore.save(current.graph, target)
                assertEquals(original, physicalInventory(target))
                val copy = dir.resolve("saved")
                GraphStore.save(current.graph, copy)
                assertEquals(original, physicalInventory(copy))
                checkGraph(copy, 1)
            }
            val source = dir.resolve("source")
            writeGraph(source, 2)
            publishBuildGraph(target) { copyGraphEntries(source, it) }
            checkGraph(target, 2)
            val generation = requireNotNull(DirectoryGeneration.read(target)).locate(target)
            V3Fixture.check(generation, expectedVersion = COMPACT_RECORD_CATALOG_VERSION)
            assertEquals("original attachment", Files.readString(note))
            kotlin.test.assertTrue(Files.isDirectory(attachment))
            assertContentEquals(wire, Files.readAllBytes(pending))
        } finally {
            deleteFactDirectory(dir)
        }
    }

    @Test fun captureReselectsOnlyAfterObservedCarrierSwitch() {
        val dir = Files.createTempDirectory("graph-publication-race")
        try {
            val target = dir.resolve("live")
            writeGraph(target, 1)
            val carrier = DirectoryGeneration.fromToken(ByteArray(16) { it.toByte() })
            val next = target.resolve(carrier.child)
            writeGraph(next, 2)
            val seen = mutableListOf<Path>()
            val selected = DirectoryGeneration.capture(target) { path ->
                seen += listOf(path)
                if (path == target) {
                    carrier.write(target.resolve(GraphStore.NODE_DATA_FILE))
                    throw IOException("flat capture interrupted")
                }
                path
            }
            assertEquals(next, selected)
            assertEquals(listOf(target, next), seen)
            checkGraph(target, 2)
            var attempts = 0
            val error = assertFailsWith<IOException> {
                DirectoryGeneration.capture(target) { attempts++; throw IOException("unchanged generation failed") }
            }
            assertEquals("unchanged generation failed", error.message)
            assertEquals(1, attempts)
            assertInterruptedCaptureDoesNotRetry(target)
        } finally {
            deleteFactDirectory(dir)
        }
    }

    private fun assertInterruptedCaptureDoesNotRetry(target: Path) {
        val interrupted = IllegalArgumentException("capture interrupted")
        var interruptedAttempts = 0
        try {
            val errorWhileInterrupted = assertFailsWith<IllegalArgumentException> {
                DirectoryGeneration.capture(target) {
                    interruptedAttempts++
                    Files.delete(target.resolve(GraphStore.NODE_DATA_FILE))
                    Thread.currentThread().interrupt()
                    throw interrupted
                }
            }
            kotlin.test.assertSame(interrupted, errorWhileInterrupted)
        } finally {
            Thread.interrupted()
        }
        assertEquals(1, interruptedAttempts)
    }

    @Test fun physicalCopyAndSealPreserveInterprocessWriterExclusion() {
        val root = Files.createTempDirectory("directory-physical-writer-lock")
        try {
            val target = Files.createDirectory(root.resolve("graph"))
            val marker = "graphite.directory-writer/1\n".toByteArray(Charsets.US_ASCII)
            val sample = Files.writeString(target.resolve("physical-input"), "unfamiliar physical bytes")
            DirectoryWriterLock.withLock(target) { control, _ ->
                val destination = Files.createDirectory(root.resolve("copy"))
                verifiedGenerationCopy(target, destination)
                assertContentEquals(Files.readAllBytes(sample), Files.readAllBytes(destination.resolve(sample.fileName)))
                if (Platform.isWindows()) {
                    val path = requireNotNull(control)
                    assertEquals(28L, Files.size(path))
                    assertContentEquals(marker, Files.readAllBytes(destination.resolve(DirectoryWriterLock.NAME)))
                    val expected = FactSeal(28, factDigest().digest(marker).factHex())
                    assertEquals(expected, factSeal(path))
                    assertEquals(expected, factSeal(destination.resolve(DirectoryWriterLock.NAME)))
                } else assertNull(control)
                assertBusy(target)
                assertWriterProbe(target, root.resolve("while-locked"), "busy")
            }
            assertHeldByOtherProcess(target)
            assertWriterProbe(target, root.resolve("after-release"), "acquired")
            if (Platform.isWindows()) assertEquals(28L, Files.size(target.resolve(DirectoryWriterLock.NAME)))
        } finally {
            deleteFactDirectory(root)
        }
    }

    @Test fun competingLockInstallationPreservesTheExistingMarker() {
        val root = Files.createTempDirectory("graph-marker-install")
        try {
            val path = Files.writeString(root.resolve(DirectoryWriterLock.NAME), "foreign marker")
            val identity = DirectoryWriterLock.fileKey(path, false)
            DirectoryWriterLock.install(root)
            assertEquals(identity, DirectoryWriterLock.fileKey(path, false))
            assertEquals("foreign marker", Files.readString(path))
            assertEquals(listOf(path), Files.list(root).use { it.toList() })
            val invalid = assertFailsWith<IllegalArgumentException> {
                DirectoryWriterLock.withLock(root) { _, _ -> error("invalid marker accepted") }
            }
            assertEquals("Invalid graph writer lock", invalid.message)
        } finally {
            deleteFactDirectory(root)
        }
    }

    private fun assertBusy(target: Path) {
        val error = assertFailsWith<IOException> { DirectoryWriterLock.withLock(target) { _, _ -> error("two writers") } }
        assertEquals("Another publisher owns $target", error.message)
    }

    private fun startProbe(target: Path, vararg arguments: String): ProcessBuilder {
        val classpath = listOf(DirectoryWriterProcess::class.java, DirectoryWriterLock::class.java, Unit::class.java, Native::class.java)
            .map { Path.of(it.protectionDomain.codeSource.location.toURI()) }.distinct().joinToString(File.pathSeparator)
        val java = Path.of(System.getProperty("java.home"), "bin", if (Platform.isWindows()) "java.exe" else "java")
        return ProcessBuilder(
            java.toString(), "-Xmx128m", "-cp", classpath, DirectoryWriterProcess::class.java.name, target.toString(), *arguments
        )
    }

    private fun assertHeldByOtherProcess(target: Path) {
        val process = startProbe(target, "hold").redirectError(ProcessBuilder.Redirect.INHERIT).start()
        try {
            val ready = java.util.concurrent.CompletableFuture.supplyAsync { process.inputReader().readLine() }
            assertEquals("writer:acquired", ready.get(30, TimeUnit.SECONDS))
            assertBusy(target)
            process.outputStream.close()
            check(process.waitFor(5, TimeUnit.SECONDS))
            assertEquals(0, process.exitValue())
        } finally {
            if (process.isAlive) process.destroyForcibly()
            check(process.waitFor(5, TimeUnit.SECONDS))
        }
    }

    private fun assertWriterProbe(target: Path, log: Path, expected: String) {
        val process = startProbe(target).redirectErrorStream(true).redirectOutput(log.toFile()).start()
        try {
            check(process.waitFor(30, TimeUnit.SECONDS)) { "Writer lock probe timed out" }
            val result = Files.readAllLines(log)
            assertEquals(0, process.exitValue(), result.joinToString("\n"))
            assertEquals(listOf("writer:$expected"), result.filter { it.startsWith("writer:") })
        } finally {
            if (process.isAlive) process.destroyForcibly()
            check(process.waitFor(5, TimeUnit.SECONDS)) { "Writer lock probe did not terminate" }
        }
    }

    @Test fun missingNestedAndMalformedCarriersNeverFallBackToLegacyFiles() {
        val root = Files.createTempDirectory("directory-generation-errors")
        try {
            val slot = root.resolve(GraphStore.NODE_DATA_FILE)
            for (bad in listOf(wire.copyOf(24), wire + byteArrayOf(0), wire.clone().apply { this[8] = 2 })) {
                Files.write(slot, bad)
                assertFailsWith<IOException> { DirectoryGeneration.read(root) }
            }
            Files.write(slot, wire)
            val selected = requireNotNull(DirectoryGeneration.read(root))
            assertFailsWith<IOException> { selected.locate(root) }
            val impostor = Files.writeString(root.resolve(child), "retain")
            assertEquals("Generation is not a regular directory: $impostor", assertFailsWith<IOException> {
                GraphStore.openDataset(root).close()
            }.message)
            assertEquals("retain", Files.readString(impostor))
            Files.delete(impostor)
            val nested = Files.createDirectory(root.resolve(child))
            Files.write(nested.resolve(GraphStore.NODE_DATA_FILE), wire)
            assertFailsWith<IOException> { selected.locate(root) }
            val nodeFile = nested.resolve(GraphStore.NODE_DATA_FILE)
            val flat = HexFormat.of().parseHex("47524e0300000000")
            for (length in 4 until flat.size) {
                Files.write(nodeFile, flat.copyOf(length))
                assertFailsWith<IOException> { selected.locate(root) }
            }
            Files.write(nodeFile, flat)
            assertEquals(nested, selected.locate(root))
            val external = Files.write(root.resolve("external-node-data"), flat)
            Files.delete(nodeFile)
            Files.createSymbolicLink(nodeFile, external)
            assertFailsWith<IOException> { selected.locate(root) }
            assertContentEquals(flat, Files.readAllBytes(external))
        } finally {
            deleteFactDirectory(root)
        }
    }
}


/** Probe OS exclusion from a second process, independently of Java's in-process overlap table. */
internal object DirectoryWriterProcess {
    @JvmStatic fun main(args: Array<String>) {
        val target = Path.of(args.first())
        try {
            DirectoryWriterLock.withLock(target) { _, _ ->
                println("writer:acquired")
                if (args.getOrNull(1) == "hold") check(System.`in`.read() == -1)
            }
        } catch (failure: IOException) {
            if (failure.message != "Another publisher owns $target") throw failure
            println("writer:busy")
        }
    }
}
