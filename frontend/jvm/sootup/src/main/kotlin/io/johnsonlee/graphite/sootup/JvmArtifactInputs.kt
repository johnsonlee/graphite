package io.johnsonlee.graphite.sootup

import io.johnsonlee.graphite.schema.DefinitionId
import io.johnsonlee.graphite.schema.FactDefinition
import io.johnsonlee.graphite.schema.FactEmitter
import io.johnsonlee.graphite.schema.FactRecord
import io.johnsonlee.graphite.schema.FactRole
import io.johnsonlee.graphite.schema.FactType
import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.schema.InputContentDigest
import io.johnsonlee.graphite.schema.RecordRef
import java.nio.file.Files
import java.nio.file.Path

private const val DOMAIN = "domain"
private const val SHA256 = "sha256"
private const val ALGORITHM = "algorithm"
private const val INPUT = "input"

internal object JvmArtifacts {
    private val text = FactRole(FactType.Scalar.STRING, true)
    val content = FactDefinition(DefinitionId("graphite.jvm", "ArtifactContent", "1"),
        "file-bytes-v1 hashes original bytes. " +
            "jvm-directory-tree-v1 hashes regular files sorted by relative path, " +
            "each framed as UTF-8 slash path, NUL, decimal size, NUL and bytes.",
        mapOf(DOMAIN to text, ALGORITHM to text, SHA256 to text),
        identity = listOf(DOMAIN, ALGORITHM, SHA256))
    val origin = FactDefinition(DefinitionId("graphite.jvm", "ResolutionInputOrigin", "1"),
        "One selected input in a resolution view. A zip-class-prefix is a derived class directory. " +
            "A ZIP ordinal is the zero-based central directory position. The input records resolution order.",
        mapOf(INPUT to FactRole(FactType.RecordRef(JvmDeclarations.input.id), true),
            "content" to FactRole(FactType.RecordRef(content.id), true), "kind" to text,
            "container" to FactRole(FactType.RecordRef(content.id), false), "member_path" to FactRole(FactType.Scalar.STRING, false),
            "zip_ordinal" to FactRole(FactType.Scalar.U32, false)),
        identity = listOf(INPUT), dependencies = setOf(content.id, JvmDeclarations.input.id))
}

internal class JvmArtifactInputs(private val emitter: FactEmitter, private val primaryPath: Path) {
    data class Content(val domain: String, val digest: String)
    private val paths = mutableMapOf<Path, Content>()
    private val records = mutableMapOf<Content, RecordRef>()
    val primary = content(primaryPath)

    fun content(path: Path): Content = paths.getOrPut(path.toAbsolutePath().normalize()) {
        Content(if (Files.isDirectory(path)) "jvm-directory-tree-v1" else "file-bytes-v1", InputContentDigest.sha256(path))
    }

    fun record(content: Content): RecordRef = records.getOrPut(content) {
        val reference = RecordRef(emitter.scope, JvmArtifacts.content.id, "${content.domain}:${content.digest}")
        emitter.expect(reference.definition, 1u)
        emitter.emit(FactRecord(reference, mapOf(DOMAIN to FactValue.Text(content.domain),
            ALGORITHM to FactValue.Text(SHA256), SHA256 to FactValue.Text(content.digest))))
        reference
    }

    fun origin(input: RecordRef, path: Path, member: InputMember?) {
        val reference = RecordRef(emitter.scope, JvmArtifacts.origin.id, input.id)
        val primaryInput = path.toAbsolutePath().normalize() == primaryPath.toAbsolutePath().normalize()
        emitter.emit(FactRecord(reference, buildMap {
            put(INPUT, FactValue.Ref(input))
            put("content", FactValue.Ref(record(content(path))))
            put("kind", FactValue.Text(member?.kind ?: if (primaryInput) "primary" else "external"))
            if (member != null) {
                put("container", FactValue.Ref(record(primary)))
                put("member_path", FactValue.Text(member.name))
                member.ordinal?.let { put("zip_ordinal", FactValue.U32(it.toUInt())) }
            }
        }))
    }
}
