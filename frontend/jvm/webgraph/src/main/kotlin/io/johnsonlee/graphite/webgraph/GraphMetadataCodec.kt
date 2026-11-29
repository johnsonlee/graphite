package io.johnsonlee.graphite.webgraph

import java.io.DataInput
import java.io.DataOutputStream
import java.io.EOFException

/** Collect all unique strings from metadata. */
internal fun collectGraphMetadataStrings(metadata: GraphMetadata, dest: MutableSet<String>) {
    LegacyMetadataLayout.collect(metadata, dest)
}

internal fun writeGraphMetadata(metadata: GraphMetadata, dos: DataOutputStream, strings: StringTable) {
    LegacyMetadataLayout.write(metadata, dos, strings)
}

/**
 * Append the synthetic identity section to `graph.metadata`, after the trailer: readers that predate it stop at the trailer and never
 * see it. Nothing is written when there is no identity to record, so a
 * graph without synthetic members persists byte-identically to one saved before the section existed.
 *
 * Layout: `int32 header = NodeSerializer.MAGIC_SYNTHETIC_IDENTITIES | NodeSerializer.SYNTHETIC_IDENTITIES_VERSION`, `int32 count`, then
 * per entry `int32 memberStringIndex` and [NodeSerializer.FINGERPRINT_BYTES] raw bytes.
 */
internal fun writeGraphSyntheticIdentities(metadata: GraphMetadata, dos: DataOutputStream, strings: StringTable) {
    if (metadata.syntheticIdentities.isEmpty()) return
    dos.writeInt(NodeSerializer.MAGIC_SYNTHETIC_IDENTITIES or NodeSerializer.SYNTHETIC_IDENTITIES_VERSION)
    dos.writeInt(metadata.syntheticIdentities.size)
    // Sorted so the file does not depend on the builder's map order.
    for ((member, fingerprint) in metadata.syntheticIdentities.toSortedMap()) {
        dos.writeInt(strings.indexOf(member))
        dos.write(decodeGraphFingerprint(fingerprint))
    }
}

/**
 * Read the optional sections that follow the fixed metadata sections in any order: the trailer that binds `graph.metadata` to its
 * sidecar and the synthetic identities. Reading stops at end of file or at the first header that is neither.
 */
internal fun readGraphMetadataOptionalSections(dis: DataInput, strings: StringTable, metadata: GraphMetadata): GraphMetadata =
    LegacyMetadataLayout.optional(dis, strings, metadata)

internal fun readTrailerDigest(dis: DataInput): ByteArray? =
    try {
        ByteArray(NodeSerializer.DIGEST_BYTES).also(dis::readFully)
    } catch (_: EOFException) {
        null
    }

internal fun readOptionalHeader(dis: DataInput): Int? =
    try {
        dis.readInt()
    } catch (_: EOFException) {
        null
    }

/**
 * The section's entries, or `null` when the file ends inside it or its count is not a count. The entries are read in one block and
 * decoded on first use: the metadata is loaded on the first branch-scope access of a mapped graph, which a large corpus holds to a time
 * budget, and a corpus has tens of thousands of entries whose strings nothing may ever look up.
 */
internal fun readSyntheticIdentities(dis: DataInput, strings: StringTable): Map<String, String>? =
    try {
        val count = dis.readInt()
        if (count < 0 || count > NodeSerializer.MAX_SYNTHETIC_IDENTITIES) {
            null
        } else {
            LazySyntheticIdentities(
                count, ByteArray(count * LegacyMetadataLayout.SYNTHETIC_ENTRY_BYTES).also(dis::readFully), strings)
        }
    } catch (_: EOFException) {
        null
    }

internal fun encodeGraphFingerprint(bytes: ByteArray): String {
    val chars = CharArray(bytes.size * 2)
    for (index in bytes.indices) {
        val value = bytes[index].toInt() and BYTE_MASK
        chars[index * 2] = NodeSerializer.HEX_DIGITS[value ushr NodeSerializer.NIBBLE_BITS]
        chars[index * 2 + 1] = NodeSerializer.HEX_DIGITS[value and NodeSerializer.NIBBLE_MASK]
    }
    return String(chars)
}

internal fun decodeGraphFingerprint(hex: String): ByteArray {
    require(hex.length == NodeSerializer.FINGERPRINT_BYTES * 2) {
        "Expected ${NodeSerializer.FINGERPRINT_BYTES * 2} hex digits, got '$hex'"
    }
    return ByteArray(NodeSerializer.FINGERPRINT_BYTES) { index ->
        val high = Character.digit(hex[index * 2], NodeSerializer.HEX_RADIX)
        val low = Character.digit(hex[index * 2 + 1], NodeSerializer.HEX_RADIX)
        require(high >= 0 && low >= 0) { "Not a hex fingerprint: '$hex'" }
        ((high shl NodeSerializer.HEX_DIGIT_BITS) or low).toByte()
    }
}

internal fun readGraphMetadata(dis: DataInput, strings: StringTable): GraphMetadata = LegacyMetadataLayout.read(dis, strings)

internal fun readGraphMetadataMethodCount(dis: DataInput): Int = LegacyMetadataLayout.methodCount(dis)
