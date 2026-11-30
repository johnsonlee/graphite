package io.johnsonlee.graphite.webgraph

import com.sun.jna.Platform
import java.io.IOException
import java.io.UncheckedIOException
import java.nio.file.FileSystems
import java.nio.file.Files
import java.nio.file.LinkOption.NOFOLLOW_LINKS
import java.nio.file.Path
import java.nio.file.attribute.PosixFilePermissions
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap

/** Reclaims only generations created in Graphite's authenticated, local, same-UID lease namespace. */
internal object GraphLeaseRoots {
    private const val MARKER = ".owner-v1"
    private const val PRIVATE_DIR = 448 // 0700
    private const val PRIVATE_FILE = 384 // 0600
    private const val PERMISSIONS = 511 // 0777
    private const val GROUP_OTHER_WRITE = 18 // 0022
    private const val STICKY = 512 // 01000
    private val privateDir = PosixFilePermissions.asFileAttribute(PosixFilePermissions.fromString("rwx------"))
    private val privateFile = PosixFilePermissions.asFileAttribute(PosixFilePermissions.fromString("rw-------"))
    private val supportedStores = setOf("apfs", "ext4", "xfs", "btrfs", "tmpfs")
    private val sessions = mutableMapOf<Path, Session>()
    private val allocations = mutableMapOf<Path, Allocation>()
    private val reported = ConcurrentHashMap.newKeySet<String>()

    private data class Session(val path: Path, val id: String, val lock: LeaseFileLock, var count: Int = 0)
    private data class Allocation(val session: Session, val identity: String)

    // Serializes this JVM's first-open scan and reference counts. Other processes only contend on their session locks.
    @Synchronized fun create(parent: Path): Path {
        val plain = { Files.createTempDirectory(parent, ".graphite-lease-") }
        if ((!Platform.isLinux() && !Platform.isMac()) || !Platform.is64Bit() ||
            (!Platform.isIntel() && !Platform.isARM()) || parent.fileSystem != FileSystems.getDefault()) {
            reportOnce("Lease crash recovery unavailable on this platform or provider")
            return plain()
        }
        val path = try {
            createManaged(parent.toRealPath())
        } catch (error: IOException) {
            reportOnce("Lease crash recovery unavailable in $parent: ${error.message}")
            null
        } catch (error: UnsupportedOperationException) {
            reportOnce("Lease crash recovery unavailable in $parent: ${error.message}")
            null
        }
        return path ?: plain()
    }

    private fun createManaged(parent: Path): Path? {
        val uid = LeaseFileLock.effectiveUid()
        if (Files.getFileStore(parent).type().lowercase() !in supportedStores || !trustedParent(parent, uid)) {
            reportOnce("Lease crash recovery unavailable on this filesystem or parent: $parent")
            return null
        }
        val arena = parent.resolve(".graphite-leases-v1-$uid")
        val session = sessions[arena] ?: newSession(arena, uid).also { sessions[arena] = it }
        val id = UUID.randomUUID().toString()
        try {
            val root = Files.createDirectory(session.path.resolve("lease-$id"), privateDir)
            // No payload is exposed until its registration is complete.
            writeMarker(root, "${session.id}/$id", uid)
            allocations[root] = Allocation(session, identity(root))
            session.count++
            return root
        } finally {
            if (session.count == 0) release(session)
        }
    }

    @Synchronized fun remove(root: Path) {
        val allocation = allocations.remove(root)
        if (allocation == null) {
            deleteFactDirectory(root)
            return
        }
        val session = allocation.session
        try {
            if (identity(root) == allocation.identity) deleteFactDirectory(root)
        } finally {
            if (--session.count == 0) release(session)
        }
    }

    private fun release(session: Session) {
        sessions.remove(session.path.parent)
        session.lock.use {
            try { finish(session.path, session.id, LeaseFileLock.effectiveUid()) }
            catch (error: IOException) { reportOnce("Kept lease after close: ${error.message}") }
            catch (error: UncheckedIOException) { reportOnce("Kept lease after close: ${error.message}") }
        }
    }

    private fun newSession(arena: Path, uid: Int): Session {
        if (Files.notExists(arena, NOFOLLOW_LINKS)) {
            // Two JVMs may initialize simultaneously. The kernel only publishes one complete arena.
            val stage = Files.createTempDirectory(arena.parent, ".graphite-arena-init-", privateDir)
            try {
                writeMarker(stage, "arena", uid)
                try { ExclusiveGraphRename.current().move(stage, arena) }
                catch (error: IOException) { if (Files.notExists(arena, NOFOLLOW_LINKS)) throw error }
            } finally {
                // Only our still-private initialization directory may be removed.
                if (Files.exists(stage, NOFOLLOW_LINKS)) deleteFactDirectory(stage)
            }
        }
        if (!validMarker(arena, "arena", uid)) throw IOException("Unrecognized lease arena $arena")
        Files.newDirectoryStream(arena).use { children ->
            for (child in children) {
                sessionId(child)?.let { id ->
                    try { reclaim(child, id, uid) }
                    catch (error: IOException) { reportOnce("Kept lease session: $child (${error.message})") }
                    catch (error: UncheckedIOException) { reportOnce("Kept lease session: $child (${error.message})") }
                }
            }
        }
        val id = UUID.randomUUID().toString()
        val stage = Files.createTempDirectory(arena, ".init-", privateDir)
        val target = arena.resolve("session-$id")
        try {
            writeMarker(stage, id, uid)
            val lock = LeaseFileLock.tryAcquire(stage.resolve(MARKER)) ?: throw IOException("New lease lock is busy")
            try {
                ExclusiveGraphRename.current().move(stage, target)
                return Session(target, id, lock)
            } catch (failure: Throwable) {
                lock.close()
                throw failure
            }
        } finally {
            if (Files.exists(stage, NOFOLLOW_LINKS)) deleteFactDirectory(stage)
        }
    }

    private fun sessionId(path: Path): String? {
        val name = path.fileName.toString()
        if (!name.startsWith("session-") && !name.startsWith("retired-")) return null
        val id = name.substringAfter('-')
        return runCatching { UUID.fromString(id).toString() }.getOrNull()?.takeIf { it == id }
    }

    private fun reclaim(path: Path, id: String, uid: Int) {
        if (!validMarker(path, id, uid)) return
        val original = identity(path)
        val lock = LeaseFileLock.tryAcquire(path.resolve(MARKER)) ?: return
        lock.use {
            if (validMarker(path, id, uid) && identity(path) == original) finish(path, id, uid)
        }
    }

    private fun finish(path: Path, id: String, uid: Int) {
        if (!validMarker(path, id, uid)) return
        val original = identity(path)
        val retired = path.resolveSibling("retired-$id")
        if (path != retired) ExclusiveGraphRename.current().move(path, retired)
        if (!validMarker(retired, id, uid) || identity(retired) != original) return
        val nestedMount by lazy { Platform.isLinux() && hasNestedLeaseMount(retired) }
        var residue = false
        Files.newDirectoryStream(retired).use { files ->
            for (child in files) {
                if (child.fileName.toString() == MARKER) continue
                if (nestedMount) {
                    reportOnce("Kept a lease with a nested or unverifiable mount: $retired")
                    return
                }
                if (validAllocation(child, id, uid)) {
                    Files.newDirectoryStream(child).use { entries ->
                        entries.filter { it.fileName.toString() != MARKER }.forEach(::deleteFactDirectory)
                    }
                    Files.delete(child.resolve(MARKER))
                    Files.delete(child)
                } else {
                    residue = true
                    reportOnce("Kept unrecognized lease entry: $child")
                }
            }
        }
        if (residue) return
        // A kill after this unlink can leave an empty retired directory, never graph bytes.
        Files.delete(retired.resolve(MARKER))
        Files.delete(retired)
    }

    private fun validAllocation(path: Path, session: String, uid: Int): Boolean {
        val name = path.fileName.toString()
        if (!name.startsWith("lease-")) return false
        val id = name.removePrefix("lease-")
        if (runCatching { UUID.fromString(id).toString() }.getOrNull() != id || !validMarker(path, "$session/$id", uid)) return false
        if (!Files.newDirectoryStream(path).use { entries -> entries.all {
                it.fileName.toString() in setOf(MARKER, "generation", "query")
            } }) return false
        val device = attrs(path).getValue("dev")
        return Files.walk(path).use { entries ->
            entries.allMatch { entry ->
                val a = attrs(entry)
                a["dev"] == device && (Files.isRegularFile(entry, NOFOLLOW_LINKS) ||
                    Files.isDirectory(entry, NOFOLLOW_LINKS) && a["uid"] == uid)
            }
        }
    }

    private fun trustedParent(path: Path, uid: Int): Boolean = generateSequence(path) { it.parent }.all {
        val a = attrs(it)
        val mode = a.getValue("mode") as Int
        Files.isDirectory(it, NOFOLLOW_LINKS) && (a["uid"] == uid || a["uid"] == 0) &&
            (mode and GROUP_OTHER_WRITE == 0 || mode and STICKY != 0)
    }

    private fun attrs(path: Path) = Files.readAttributes(path, "unix:uid,dev,ino,mode,nlink", NOFOLLOW_LINKS)
    private fun identity(path: Path) = attrs(path).let { "${it["dev"]}:${it["ino"]}" }

    private fun privateEntry(path: Path, uid: Int, directory: Boolean): Boolean {
        val expectedType = if (directory) Files.isDirectory(path, NOFOLLOW_LINKS) else Files.isRegularFile(path, NOFOLLOW_LINKS)
        if (!expectedType) return false
        val a = attrs(path)
        val required = if (directory) PRIVATE_DIR else PRIVATE_FILE
        return a["uid"] == uid && (a["mode"] as Int) and PERMISSIONS == required &&
            (directory || (a["nlink"] as Number).toLong() == 1L)
    }

    private fun marker(dir: Path, label: String, uid: Int) =
        "graphite-jvm-lease/v1\n$label\n$uid\n${identity(dir)}\n${identity(dir.resolve(MARKER))}\n"

    private fun writeMarker(dir: Path, label: String, uid: Int) {
        val file = Files.createFile(dir.resolve(MARKER), privateFile)
        Files.writeString(file, marker(dir, label, uid))
    }

    private fun validMarker(dir: Path, label: String, uid: Int): Boolean {
        val file = dir.resolve(MARKER)
        if (!privateEntry(dir, uid, true) || !privateEntry(file, uid, false)) return false
        val expected = marker(dir, label, uid).toByteArray()
        return Files.newInputStream(file, NOFOLLOW_LINKS).use { it.readNBytes(expected.size + 1).contentEquals(expected) }
    }

    private fun reportOnce(message: String) {
        val category = message.substringBefore(':').substringBefore(" in ").substringBefore(" on ")
        if (reported.add(category)) System.err.println(message)
    }
}

/** Covers existing bind mounts on Linux. Concurrent mount changes by the owner or an administrator are outside the lease contract. */
internal fun hasNestedLeaseMount(root: Path, mountInfo: Path = Path.of("/proc/self/mountinfo")): Boolean {
    val limit = 4 * 1024 * 1024
    val bytes = Files.newInputStream(mountInfo).use { it.readNBytes(limit + 1) }
    if (bytes.size > limit || bytes.isEmpty()) return true
    // Compare the mountinfo field in its own encoding rather than parsing paths supplied by other mounts.
    val path = root.toString()
    if ('\uFFFD' in path) return true
    val escaped = path.replace("\\", "\\134").replace(" ", "\\040").replace("\t", "\\011").replace("\n", "\\012")
    return bytes.toString(Charsets.UTF_8).lineSequence().filter(String::isNotEmpty).any { line ->
        val mount = line.split(' ', limit = 6).getOrNull(4)
        mount == null || mount == escaped || mount.startsWith("$escaped/")
    }
}
