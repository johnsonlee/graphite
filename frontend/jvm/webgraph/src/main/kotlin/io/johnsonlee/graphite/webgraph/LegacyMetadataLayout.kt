// Generated from schema/legacy-metadata.json by schema/generate_legacy_nodes.py.
@file:Suppress("LongMethod", "MagicNumber") // Direct wire operations in catalogue order.

package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.BranchComparison
import io.johnsonlee.graphite.core.ComparisonOp
import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.TypeDescriptor
import java.io.DataInput
import java.io.DataOutputStream
import java.nio.ByteBuffer

internal object LegacyMetadataLayout {
    fun collect(metadata: GraphMetadata, dest: MutableSet<String>) {
        for (item0 in metadata.methods.values) {
            collectGraphMethodStrings(item0, dest)
        }
        for (item0 in metadata.supertypes.entries) {
            dest.add(item0.key)
            for (item1 in item0.value) {
                dest.add(item1.className)
            }
        }
        for (item0 in metadata.subtypes.entries) {
            dest.add(item0.key)
            for (item1 in item0.value) {
                dest.add(item1.className)
            }
        }
        for (item0 in metadata.enumValues.entries) {
            dest.add(item0.key)
            for (item1 in item0.value) {
                collectGraphValueString(item1, dest)
            }
        }
        for (item0 in metadata.classOrigins.entries) {
            dest.add(item0.key)
            dest.add(item0.value)
        }
        for (item0 in metadata.artifactDependencies.entries) {
            dest.add(item0.key)
            for (item1 in item0.value.entries) {
                dest.add(item1.key)
            }
        }
        for (item0 in metadata.memberAnnotations.entries) {
            dest.add(item0.key)
            for (item1 in item0.value.entries) {
                dest.add(item1.key)
                for (item2 in item1.value.entries) {
                    dest.add(item2.key)
                    collectGraphValueString(item2.value, dest)
                }
            }
        }
        for (item0 in metadata.branchScopes) {
            collectGraphMethodStrings(item0.method, dest)
        }
        for (item0 in metadata.syntheticIdentities.entries) {
            dest.add(item0.key)
        }
    }

    fun write(metadata: GraphMetadata, dos: DataOutputStream, strings: StringTable) {
        NodeSerializer.writeHeader(dos, NodeSerializer.MAGIC_METADATA)
        dos.writeInt(metadata.methods.values.size)
        for (item0 in metadata.methods.values) {
            writeGraphMethodDescriptor(dos, item0, strings)
        }
        dos.writeInt(metadata.supertypes.entries.size)
        for (item0 in metadata.supertypes.entries) {
            dos.writeInt(strings.indexOf(item0.key))
            dos.writeInt(item0.value.size)
            for (item1 in item0.value) {
                dos.writeInt(strings.indexOf(item1.className))
            }
        }
        dos.writeInt(metadata.subtypes.entries.size)
        for (item0 in metadata.subtypes.entries) {
            dos.writeInt(strings.indexOf(item0.key))
            dos.writeInt(item0.value.size)
            for (item1 in item0.value) {
                dos.writeInt(strings.indexOf(item1.className))
            }
        }
        dos.writeInt(metadata.enumValues.entries.size)
        for (item0 in metadata.enumValues.entries) {
            dos.writeInt(strings.indexOf(item0.key))
            dos.writeInt(item0.value.size)
            for (item1 in item0.value) {
                writeGraphValue(dos, item1, strings)
            }
        }
        dos.writeInt(metadata.classOrigins.entries.size)
        for (item0 in metadata.classOrigins.entries) {
            dos.writeInt(strings.indexOf(item0.key))
            dos.writeInt(strings.indexOf(item0.value))
        }
        dos.writeInt(metadata.artifactDependencies.entries.size)
        for (item0 in metadata.artifactDependencies.entries) {
            dos.writeInt(strings.indexOf(item0.key))
            dos.writeInt(item0.value.entries.size)
            for (item1 in item0.value.entries) {
                dos.writeInt(strings.indexOf(item1.key))
                dos.writeInt(item1.value)
            }
        }
        dos.writeInt(metadata.memberAnnotations.entries.size)
        for (item0 in metadata.memberAnnotations.entries) {
            dos.writeInt(strings.indexOf(item0.key))
            dos.writeInt(item0.value.entries.size)
            for (item1 in item0.value.entries) {
                dos.writeInt(strings.indexOf(item1.key))
                dos.writeInt(item1.value.entries.size)
                for (item2 in item1.value.entries) {
                    dos.writeInt(strings.indexOf(item2.key))
                    writeGraphValue(dos, item2.value, strings)
                }
            }
        }
        dos.writeInt(metadata.branchScopes.size)
        for (item0 in metadata.branchScopes) {
            dos.writeInt(item0.conditionNodeId)
            writeGraphMethodDescriptor(dos, item0.method, strings)
            dos.writeInt(item0.comparison.operator.ordinal)
            dos.writeInt(item0.comparison.comparandNodeId.value)
            dos.writeInt(item0.trueBranchNodeIds.size)
            for (item1 in item0.trueBranchNodeIds) {
                dos.writeInt(item1)
            }
            dos.writeInt(item0.falseBranchNodeIds.size)
            for (item1 in item0.falseBranchNodeIds) {
                dos.writeInt(item1)
            }
        }
    }

    fun methodCount(dis: DataInput): Int {
        NodeSerializer.readHeader(dis, NodeSerializer.MAGIC_METADATA)
        return dis.readInt()
    }

    fun read(dis: DataInput, strings: StringTable): GraphMetadata {
        val formatVersion = NodeSerializer.readHeader(dis, NodeSerializer.MAGIC_METADATA)
        val methods = mutableMapOf<String, MethodDescriptor>()
        repeat(dis.readInt()) {
            val method = readGraphMethodDescriptor(dis, strings)
            methods[method.identity] = method
        }
        val supertypes = mutableMapOf<String, Set<TypeDescriptor>>()
        repeat(dis.readInt()) {
            val type = strings.get(dis.readInt())
            val types = (0 until dis.readInt()).map { TypeDescriptor(strings.get(dis.readInt())) }.toSet()
            supertypes[type] = types
        }
        val subtypes = mutableMapOf<String, Set<TypeDescriptor>>()
        repeat(dis.readInt()) {
            val type = strings.get(dis.readInt())
            val types = (0 until dis.readInt()).map { TypeDescriptor(strings.get(dis.readInt())) }.toSet()
            subtypes[type] = types
        }
        val enumValues = mutableMapOf<String, List<Any?>>()
        repeat(dis.readInt()) {
            val key = strings.get(dis.readInt())
            val values = (0 until dis.readInt()).map { readGraphValue(dis, strings, formatVersion) }
            enumValues[key] = values
        }
        val classOrigins = mutableMapOf<String, String>()
        if (formatVersion >= 3) {
            repeat(dis.readInt()) {
                val className = strings.get(dis.readInt())
                val origin = strings.get(dis.readInt())
                classOrigins[className] = origin
            }
        }
        val artifactDependencies = mutableMapOf<String, Map<String, Int>>()
        if (formatVersion >= 3) {
            repeat(dis.readInt()) {
                val artifact = strings.get(dis.readInt())
                val dependencies = mutableMapOf<String, Int>()
                repeat(dis.readInt()) {
                    val artifact = strings.get(dis.readInt())
                    val weight = dis.readInt()
                    dependencies[artifact] = weight
                }
                artifactDependencies[artifact] = dependencies
            }
        }
        val memberAnnotations = mutableMapOf<String, Map<String, Map<String, Any?>>>()
        repeat(dis.readInt()) {
            val memberKey = strings.get(dis.readInt())
            val annotations = mutableMapOf<String, Map<String, Any?>>()
            repeat(dis.readInt()) {
                val annotationType = strings.get(dis.readInt())
                val attributes = mutableMapOf<String, Any?>()
                repeat(dis.readInt()) {
                    val key = strings.get(dis.readInt())
                    val value = readGraphAnnotationValue(dis, strings, formatVersion)
                    attributes[key] = value
                }
                annotations[annotationType] = attributes
            }
            memberAnnotations[memberKey] = annotations
        }
        val branchScopes = (0 until dis.readInt()).map {
            val condition = dis.readInt()
            val method = readGraphMethodDescriptor(dis, strings)
            val operator = ComparisonOp.entries[dis.readInt()]
            val comparand = dis.readInt()
            val trueBranch = IntArray(dis.readInt()) { dis.readInt() }
            val falseBranch = IntArray(dis.readInt()) { dis.readInt() }
            BranchScopeData(condition, method, BranchComparison(operator, NodeId(comparand)), trueBranch, falseBranch)
        }
        return GraphMetadata(
            methods = methods,
            supertypes = supertypes,
            subtypes = subtypes,
            enumValues = enumValues,
            classOrigins = classOrigins,
            artifactDependencies = artifactDependencies,
            memberAnnotations = memberAnnotations,
            branchScopes = branchScopes,
        )
    }

    fun optional(dis: DataInput, strings: StringTable, metadata: GraphMetadata): GraphMetadata {
        var branchDefinitionDigest: ByteArray? = null
        var syntheticIdentities: Map<String, String> = emptyMap()
        var callSiteOrdinalDigest: ByteArray? = null
        var more = true
        while (more) {
            more = when (readOptionalHeader(dis)) {
                0x47525801 -> {
                    branchDefinitionDigest = readTrailerDigest(dis)
                    branchDefinitionDigest != null
                }
                0x47525301 -> {
                    val loaded = readSyntheticIdentities(dis, strings)
                    if (loaded != null) syntheticIdentities = loaded
                    loaded != null
                }
                0x47524202 -> {
                    callSiteOrdinalDigest = readTrailerDigest(dis)
                    callSiteOrdinalDigest != null
                }
                else -> false
            }
        }
        return metadata.copy(
            branchDefinitionDigest = branchDefinitionDigest,
            syntheticIdentities = syntheticIdentities,
            callSiteOrdinalDigest = callSiteOrdinalDigest,
        )
    }

    const val SYNTHETIC_ENTRY_BYTES = Int.SIZE_BYTES + NodeSerializer.FINGERPRINT_BYTES

    fun decodeIdentities(count: Int, records: ByteArray, strings: StringTable): Map<String, String> {
        val buffer = ByteBuffer.wrap(records)
        val fingerprint = ByteArray(NodeSerializer.FINGERPRINT_BYTES)
        val result = LinkedHashMap<String, String>(count * 2)
        repeat(count) {
            val member = strings.get(buffer.int)
            buffer.get(fingerprint)
            result[member] = encodeGraphFingerprint(fingerprint)
        }
        return result
    }
}
