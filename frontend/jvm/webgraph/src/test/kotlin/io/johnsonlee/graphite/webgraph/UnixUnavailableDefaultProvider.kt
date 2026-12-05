package io.johnsonlee.graphite.webgraph

import java.net.URI
import java.nio.channels.SeekableByteChannel
import java.nio.file.AccessMode
import java.nio.file.CopyOption
import java.nio.file.DirectoryStream
import java.nio.file.FileStore
import java.nio.file.FileSystem
import java.nio.file.LinkOption
import java.nio.file.OpenOption
import java.nio.file.Path
import java.nio.file.PathMatcher
import java.nio.file.WatchService
import java.nio.file.attribute.BasicFileAttributes
import java.nio.file.attribute.FileAttribute
import java.nio.file.attribute.FileAttributeView
import java.nio.file.attribute.UserPrincipalLookupService
import java.nio.file.spi.FileSystemProvider

/** A real default provider with basic/POSIX IO, but no optional Unix attribute view. */
class UnixUnavailableDefaultProvider(private val delegate: FileSystemProvider) : FileSystemProvider() {
    private val filesystem = RestrictedFileSystem(delegate.getFileSystem(URI.create("file:///")), this)
    private fun unwrap(path: Path) = (path as RestrictedPath).native
    private fun wrap(path: Path) = RestrictedPath(path, filesystem)

    override fun getScheme(): String = delegate.scheme
    override fun getFileSystem(uri: URI): FileSystem = filesystem
    override fun getPath(uri: URI): Path = wrap(delegate.getPath(uri))
    override fun newFileSystem(uri: URI, env: MutableMap<String, *>): FileSystem =
        throw UnsupportedOperationException("Default filesystem already exists")
    override fun newByteChannel(path: Path, options: MutableSet<out OpenOption>, vararg attrs: FileAttribute<*>): SeekableByteChannel =
        delegate.newByteChannel(unwrap(path), options, *attrs)
    override fun newDirectoryStream(dir: Path, filter: DirectoryStream.Filter<in Path>): DirectoryStream<Path> {
        val stream = delegate.newDirectoryStream(unwrap(dir)) { filter.accept(wrap(it)) }
        return object : DirectoryStream<Path> {
            override fun close() = stream.close()
            override fun iterator(): MutableIterator<Path> {
                val iterator = stream.iterator()
                return object : MutableIterator<Path> {
                    override fun hasNext(): Boolean = iterator.hasNext()
                    override fun next(): Path = wrap(iterator.next())
                    override fun remove() = iterator.remove()
                }
            }
        }
    }
    override fun createDirectory(dir: Path, vararg attrs: FileAttribute<*>) = delegate.createDirectory(unwrap(dir), *attrs)
    override fun delete(path: Path) = delegate.delete(unwrap(path))
    override fun copy(source: Path, target: Path, vararg options: CopyOption) =
        delegate.copy(unwrap(source), unwrap(target), *options)
    override fun move(source: Path, target: Path, vararg options: CopyOption) =
        delegate.move(unwrap(source), unwrap(target), *options)
    override fun isSameFile(path: Path, path2: Path): Boolean = delegate.isSameFile(unwrap(path), unwrap(path2))
    override fun isHidden(path: Path): Boolean = delegate.isHidden(unwrap(path))
    override fun getFileStore(path: Path): FileStore = delegate.getFileStore(unwrap(path))
    override fun checkAccess(path: Path, vararg modes: AccessMode) = delegate.checkAccess(unwrap(path), *modes)
    override fun <V : FileAttributeView> getFileAttributeView(path: Path, type: Class<V>, vararg options: LinkOption): V? =
        delegate.getFileAttributeView(unwrap(path), type, *options)
    override fun <A : BasicFileAttributes> readAttributes(path: Path, type: Class<A>, vararg options: LinkOption): A =
        delegate.readAttributes(unwrap(path), type, *options)
    override fun readAttributes(path: Path, attributes: String, vararg options: LinkOption): MutableMap<String, Any> {
        requireSupported(attributes)
        return delegate.readAttributes(unwrap(path), attributes, *options)
    }
    override fun setAttribute(path: Path, attribute: String, value: Any, vararg options: LinkOption) {
        requireSupported(attribute)
        delegate.setAttribute(unwrap(path), attribute, value, *options)
    }
    private fun requireSupported(attributes: String) {
        if (attributes.substringBefore(':') == "unix") throw UnsupportedOperationException("Unix attribute view is unavailable")
    }
}

private class RestrictedFileSystem(private val native: FileSystem, private val owner: FileSystemProvider) : FileSystem() {
    override fun provider(): FileSystemProvider = owner
    override fun close() = native.close()
    override fun isOpen(): Boolean = native.isOpen
    override fun isReadOnly(): Boolean = native.isReadOnly
    override fun getSeparator(): String = native.separator
    override fun getRootDirectories(): MutableIterable<Path> = native.rootDirectories.map { RestrictedPath(it, this) }.toMutableList()
    override fun getFileStores(): MutableIterable<FileStore> = native.fileStores.toMutableList()
    override fun supportedFileAttributeViews(): MutableSet<String> = (native.supportedFileAttributeViews() - "unix").toMutableSet()
    override fun getPath(first: String, vararg more: String): Path = RestrictedPath(native.getPath(first, *more), this)
    override fun getPathMatcher(syntaxAndPattern: String): PathMatcher {
        val matcher = native.getPathMatcher(syntaxAndPattern)
        return PathMatcher { matcher.matches((it as RestrictedPath).native) }
    }
    override fun getUserPrincipalLookupService(): UserPrincipalLookupService = native.userPrincipalLookupService
    override fun newWatchService(): WatchService = native.newWatchService()
}

/** Every path-producing operation keeps Files dispatching through the selected default provider. */
private class RestrictedPath(val native: Path, private val filesystem: FileSystem) : Path by native {
    private fun wrap(path: Path) = RestrictedPath(path, filesystem)
    private fun unwrap(path: Path) = (path as RestrictedPath).native
    override fun getFileSystem(): FileSystem = filesystem
    override fun getRoot(): Path? = native.root?.let(::wrap)
    override fun getFileName(): Path? = native.fileName?.let(::wrap)
    override fun getParent(): Path? = native.parent?.let(::wrap)
    override fun getName(index: Int): Path = wrap(native.getName(index))
    override fun subpath(beginIndex: Int, endIndex: Int): Path = wrap(native.subpath(beginIndex, endIndex))
    override fun normalize(): Path = wrap(native.normalize())
    override fun resolve(other: Path): Path = wrap(native.resolve(unwrap(other)))
    override fun resolve(other: String): Path = wrap(native.resolve(other))
    override fun resolveSibling(other: Path): Path = wrap(native.resolveSibling(unwrap(other)))
    override fun resolveSibling(other: String): Path = wrap(native.resolveSibling(other))
    override fun relativize(other: Path): Path = wrap(native.relativize(unwrap(other)))
    override fun toAbsolutePath(): Path = wrap(native.toAbsolutePath())
    override fun toRealPath(vararg options: LinkOption): Path = wrap(native.toRealPath(*options))
    override fun startsWith(other: Path): Boolean = other is RestrictedPath && native.startsWith(other.native)
    override fun endsWith(other: Path): Boolean = other is RestrictedPath && native.endsWith(other.native)
    override fun compareTo(other: Path): Int = native.compareTo(unwrap(other))
    override fun iterator(): MutableIterator<Path> = native.map { wrap(it) as Path }.toMutableList().iterator()
    override fun equals(other: Any?): Boolean = other is RestrictedPath && filesystem === other.filesystem && native == other.native
    override fun hashCode(): Int = native.hashCode()
    override fun toString(): String = native.toString()
}
