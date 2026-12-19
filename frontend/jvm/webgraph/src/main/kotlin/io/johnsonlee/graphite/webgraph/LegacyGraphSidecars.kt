package io.johnsonlee.graphite.webgraph

import java.io.DataInputStream
import java.nio.file.Files
import java.nio.file.Path

private const val CLASS_EDGE_FIELDS = 3

private val headers = mapOf(
    DeclaredKeySummaryBuilder.FILE_NAME to (DeclaredKeySummaryBuilder.MAGIC or DeclaredKeySummaryBuilder.VERSION),
    DeclaredPresence.FILE_NAME to (DeclaredPresence.MAGIC or DeclaredPresence.VERSION)
)

/** Unsealed directories cannot establish ownership from an optional file name alone. */
internal fun checkLegacySidecars(dir: Path, names: Set<String>) {
    require(ForwardProperties.read(dir, "graphclass") == it.unimi.dsi.webgraph.BVGraph::class.java.name)
    val nodes = requireNotNull(ForwardProperties.read(dir, "nodes")).toInt()
    require(nodes >= 0 && Files.size(dir.resolve(NODE_OFFSETS_FILE)) == NODE_OFFSET_DATA_START + nodes.toLong() * Long.SIZE_BYTES)
    require(ForwardProperties.read(dir, "arcs")?.toLong() == Files.size(dir.resolve(GraphStore.LABELS_FILE)))
    val identities = setOf(StringTable.CONTENT_IDENTITY_FILE_NAME, CALL_SITE_STRING_CONTENT_IDENTITY_FILE)
    if (names.any { it in identities }) checkLegacyIdentities(dir)
    for (name in names - identities) {
        val path = dir.resolve(name)
        when (name) {
            "graph.resources" -> PersistedResourceStore.validate(dir)
            AnalysisCompletenessStore.FILE_NAME -> checkTrailer(path, AnalysisCompletenessStore.MAGIC or AnalysisCompletenessStore.VERSION)
            LABEL_PREFIX_FILE -> checkPrefix(dir, path)
            GraphStore.CALL_SITE_ORDINALS_FILE -> checkOrdinals(dir, path)
            GraphStore.BRANCH_DEFINITIONS_FILE -> checkBranchDefinitions(path)
            else -> checkHeader(path, name)
        }
    }
}

private fun checkOrdinals(dir: Path, path: Path) {
    val binding = requireNotNull(readCallSiteOrdinalBinding(dir.resolve(GraphStore.METADATA_FILE)))
    // The writer repairs an empty, interrupted ordinal file only when graph.metadata records its binding.
    if (Files.size(path) != 0L) require(CallSiteOrdinals.load(path, binding) !== CallSiteOrdinals.EMPTY)
}

private fun checkBranchDefinitions(path: Path) {
    DataInputStream(Files.newInputStream(path).buffered()).use { input ->
        require(input.readInt() == (NodeSerializer.MAGIC_BRANCHDEFS or NodeSerializer.BRANCH_DEFINITIONS_VERSION))
        val length = input.readInt()
        require(length > 0 && length.toLong() + NodeSerializer.BRANCH_DEFINITIONS_PREAMBLE_BYTES == Files.size(path))
        val digest = input.readNBytes(NodeSerializer.DIGEST_BYTES)
        val hash = java.security.MessageDigest.getInstance(NodeSerializer.DIGEST_ALGORITHM)
        java.security.DigestInputStream(input, hash).transferTo(java.io.OutputStream.nullOutputStream())
        require(digest.contentEquals(hash.digest()))
    }
}

/** Older writers can leave a valid sidecar for a previous layout. Verify its own trailer without inflating it. */
private fun checkTrailer(path: Path, header: Int) {
    val size = Files.size(path)
    val payload = size - NodeSerializer.DIGEST_BYTES
    require(payload > Int.SIZE_BYTES + NodeSerializer.DIGEST_BYTES)
    DataInputStream(Files.newInputStream(path)).use { input ->
        require(input.readInt() == header)
        input.skipNBytes(payload - Int.SIZE_BYTES)
        val trailer = input.readNBytes(NodeSerializer.DIGEST_BYTES)
        require(java.util.HexFormat.of().formatHex(trailer) == GraphManifest.describe(path, payload).sha256)
    }
}

private fun checkHeader(path: Path, name: String) {
    require(Files.size(path) >= 2L * Int.SIZE_BYTES) { "Truncated graph file: $path" }
    DataInputStream(Files.newInputStream(path)).use { input ->
        when (name) {
            GraphStore.COMPARISONS_FILE -> {
                NodeSerializer.readHeader(input, NodeSerializer.MAGIC_COMPARISONS)
                input.skipRows(Long.SIZE_BYTES + 2 * Int.SIZE_BYTES)
                require(input.read() == -1)
            }
            "graph.classoverview" -> {
                NodeSerializer.readHeader(input, ClassOverviewStore.MAGIC_CLASS_OVERVIEW)
                require(input.readInt() >= 0)
                input.skipRows(2 * Int.SIZE_BYTES)
                input.skipRows(CLASS_EDGE_FIELDS * Int.SIZE_BYTES)
                require(input.read() == -1)
            }
            DeclaredTypeStore.FILE_NAME -> require(
                GraphManifest.describe(path).sha256.equals(ForwardProperties.read(path.parent, DeclaredTypeStore.BINDING_KEY), true))
            else -> checkTrailer(path, requireNotNull(headers[name]))
        }
    }
}

private fun checkPrefix(dir: Path, path: Path) {
    DataInputStream(Files.newInputStream(path).buffered()).use { input ->
        require(input.readInt() == 0)
        var previous = 0
        repeat(requireNotNull(ForwardProperties.read(dir, "nodes")).toInt()) {
            val current = input.readInt()
            require(current >= previous)
            previous = current
        }
        require(input.read() == -1 && previous.toLong() == Files.size(dir.resolve(GraphStore.LABELS_FILE)))
    }
}

private fun DataInputStream.skipRows(width: Int) {
    val count = readInt()
    require(count >= 0)
    skipNBytes(count.toLong() * width)
}
