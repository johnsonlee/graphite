package io.johnsonlee.graphite.webgraph

import com.sun.jna.Platform
import java.io.IOException
import java.io.UncheckedIOException
import java.nio.file.FileSystems
import java.nio.file.Files
import java.nio.file.LinkOption.NOFOLLOW_LINKS
import java.nio.file.Path
import java.nio.file.NoSuchFileException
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
        val supportedOs = Platform.isLinux() || Platform.isMac()
        val supportedCpu = Platform.is64Bit() && (Platform.isIntel() || Platform.isARM())
        if (!supportedOs || !supportedCpu || parent.fileSystem != FileSystems.getDefault()) {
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
        try {
            if (allocation == null || identity(root) == allocation.identity) {
                // Check live allocations before any payload unlink, not just at session retirement.
                if (Platform.isLinux() && root.fileSystem === FileSystems.getDefault() && hasNestedLeaseMount(root)) {
                    reportOnce("Kept a lease with a nested or unverifiable mount: $root")
                } else {
                    deleteFactDirectory(root)
                }
            }
        } finally {
            allocation?.session?.let { session ->
                if (--session.count == 0) release(session)
            }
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
        if (Files.notExists(arena, NOFOLLOW_LINKS)) initializeArena(arena, uid)
        if (!validMarker(arena, "arena", uid)) throw IOException("Unrecognized lease arena $arena")
        Files.newDirectoryStream(arena).use { children ->
            for (child in children) reclaimSessionIfRecognized(child, uid)
        }
        return publishSession(arena, uid)
    }

    private fun initializeArena(arena: Path, uid: Int) {
        // Two JVMs may initialize simultaneously. The kernel only publishes one complete arena.
        val stage = Files.createTempDirectory(arena.parent, ".graphite-arena-init-", privateDir)
        try {
            writeMarker(stage, "arena", uid)
            try { ExclusiveGraphRename.current().move(stage, arena) }
            catch (error: IOException) { if (Files.notExists(arena, NOFOLLOW_LINKS)) throw error }
        } finally {
            if (Files.exists(stage, NOFOLLOW_LINKS)) deleteFactDirectory(stage)
        }
    }

    private fun reclaimSessionIfRecognized(child: Path, uid: Int) {
        val id = sessionId(child) ?: return
        try { reclaim(child, id, uid, LeaseFileLock::tryAcquire) }
        catch (error: IOException) { reportOnce("Kept lease session: $child (${error.message})") }
        catch (error: UncheckedIOException) { reportOnce("Kept lease session: $child (${error.message})") }
    }

    private fun publishSession(arena: Path, uid: Int): Session {
        val id = UUID.randomUUID().toString()
        val stage = Files.createTempDirectory(arena, ".init-", privateDir)
        val target = arena.resolve("session-$id")
        try {
            writeMarker(stage, id, uid)
            val lock = LeaseFileLock.tryAcquire(stage.resolve(MARKER)) ?: throw IOException("New lease lock is busy")
            var transferred = false
            try {
                ExclusiveGraphRename.current().move(stage, target)
                return Session(target, id, lock).also { transferred = true }
            } finally {
                if (!transferred) lock.close()
            }
        } finally {
            if (Files.exists(stage, NOFOLLOW_LINKS)) deleteFactDirectory(stage)
        }
    }

    private fun reclaim(path: Path, id: String, uid: Int, acquire: (Path) -> LeaseFileLock?) {
        val admitted = try {
            if (!validMarker(path, id, uid)) null else {
                val original = identity(path)
                acquire(path.resolve(MARKER))?.let { original to it }
            }
        } catch (_: NoSuchFileException) {
            // A peer can retire this candidate between discovery and lock acquisition.
            // No ownership was acquired; leave any replacement untouched.
            null
        }
        val (original, lock) = admitted ?: return
        lock.use {
            if (validMarker(path, id, uid) && identity(path) == original) finish(path, id, uid)
        }
    }

    private fun finish(path: Path, id: String, uid: Int) {
        if (!validMarker(path, id, uid)) return
        val original = identity(path)
        val retired = path.resolveSibling("retired-$id")
        if (path != retired) ExclusiveGraphRename.current().move(path, retired)
        if (validMarker(retired, id, uid) && identity(retired) == original && retireAllocations(retired, id, uid)) {
            // A kill after this unlink can leave an empty retired directory, never graph bytes.
            Files.delete(retired.resolve(MARKER))
            Files.delete(retired)
        }
    }

    private fun retireAllocations(retired: Path, id: String, uid: Int): Boolean =
        Files.newDirectoryStream(retired).use { files ->
            val children = files.asSequence().filter { it.fileName.toString() != MARKER }.iterator()
            val inspectMounts = children.hasNext() && Platform.isLinux()
            if (inspectMounts && hasNestedLeaseMount(retired)) {
                reportOnce("Kept a lease with a nested or unverifiable mount: $retired")
                return@use false
            }
            var complete = true
            for (child in children) {
                if (!retireAllocation(child, id, uid)) complete = false
            }
            complete
        }

    private fun retireAllocation(path: Path, id: String, uid: Int): Boolean {
        if (!validAllocation(path, id, uid)) {
            reportOnce("Kept unrecognized lease entry: $path")
            return false
        }
        Files.newDirectoryStream(path).use { entries ->
            entries.filter { it.fileName.toString() != MARKER }.forEach(::deleteFactDirectory)
        }
        Files.delete(path.resolve(MARKER))
        Files.delete(path)
        return true
    }

    private fun validAllocation(path: Path, session: String, uid: Int): Boolean {
        val name = path.fileName.toString()
        val id = name.removePrefix("lease-")
        val registered = name != id && runCatching { UUID.fromString(id).toString() }.getOrNull() == id &&
            validMarker(path, "$session/$id", uid)
        if (!registered) return false
        val recognizedEntries = Files.newDirectoryStream(path).use { entries ->
            entries.all { it.fileName.toString() in setOf(MARKER, "generation", "query") }
        }
        return recognizedEntries && sameDeviceAllocation(path, uid)
    }

    private fun trustedParent(path: Path, uid: Int): Boolean = generateSequence(path) { it.parent }.all {
        val a = attrs(it)
        val mode = a.getValue("mode") as Int
        Files.isDirectory(it, NOFOLLOW_LINKS) && (a["uid"] == uid || a["uid"] == 0) &&
            (mode and GROUP_OTHER_WRITE == 0 || mode and STICKY != 0)
    }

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

private fun sessionId(path: Path): String? {
    val name = path.fileName.toString()
    if (!name.startsWith("session-") && !name.startsWith("retired-")) return null
    val id = name.substringAfter('-')
    return runCatching { UUID.fromString(id).toString() }.getOrNull()?.takeIf { it == id }
}

private fun sameDeviceAllocation(path: Path, uid: Int): Boolean {
    val device = attrs(path).getValue("dev")
    return Files.walk(path).use { entries ->
        entries.allMatch { entry ->
            val a = attrs(entry)
            a["dev"] == device && (Files.isRegularFile(entry, NOFOLLOW_LINKS) ||
                Files.isDirectory(entry, NOFOLLOW_LINKS) && a["uid"] == uid)
        }
    }
}

private fun attrs(path: Path) = Files.readAttributes(path, "unix:uid,dev,ino,mode,nlink", NOFOLLOW_LINKS)
private fun identity(path: Path) = attrs(path).let { "${it["dev"]}:${it["ino"]}" }

private const val MAX_MOUNTINFO_BYTES = 4_194_304
private const val MOUNTINFO_PREFIX_FIELDS = 6
private const val MOUNTINFO_MOUNT_POINT_INDEX = 4

/** Covers existing bind mounts on Linux. Concurrent mount changes by the owner or an administrator are outside the lease contract. */
internal fun hasNestedLeaseMount(root: Path, mountInfo: Path = Path.of("/proc/self/mountinfo")): Boolean {
    val bytes = Files.newInputStream(mountInfo).use { it.readNBytes(MAX_MOUNTINFO_BYTES + 1) }
    // Compare the mountinfo field in its own encoding rather than parsing paths supplied by other mounts.
    val path = root.toString()
    if (bytes.size > MAX_MOUNTINFO_BYTES || bytes.isEmpty() || '\uFFFD' in path) return true
    val escaped = path.replace("\\", "\\134").replace(" ", "\\040").replace("\t", "\\011").replace("\n", "\\012")
    return bytes.toString(Charsets.UTF_8).lineSequence().filter(String::isNotEmpty).any { line ->
        val mount = line.split(' ', limit = MOUNTINFO_PREFIX_FIELDS).getOrNull(MOUNTINFO_MOUNT_POINT_INDEX)
        mount == null || mount == escaped || mount.startsWith("$escaped/")
    }
}
