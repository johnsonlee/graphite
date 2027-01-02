package io.johnsonlee.graphite.bytecode

import com.google.gson.JsonParseException
import com.google.gson.JsonParser
import io.johnsonlee.graphite.graph.MemberTypeKey
import java.nio.file.Files
import java.nio.file.Path

/** R8/ProGuard names keyed by the exact owner and signature present in the DEX. */
internal class ProguardMapping private constructor(
    private val classes: Map<String, String>,
    private val members: Map<MemberTypeKey, String>
) {
    fun originalType(descriptor: String): String = classes[descriptor] ?: descriptor

    fun originalClass(name: String): String =
        classes[classDescriptor(name)]?.let { it.substring(1, it.lastIndex).replace('/', '.') } ?: name

    fun originalMember(owner: String, name: String, descriptor: String): String =
        members[MemberTypeKey(owner, name, descriptor)] ?: name

    companion object {
        fun read(path: Path): ProguardMapping {
            require(Files.isRegularFile(path) && Files.isReadable(path)) { "--mapping requires a readable file: $path" }
            val reader = MappingReader()
            Files.newBufferedReader(path).useLines { lines ->
                lines.forEachIndexed { index, line ->
                    try {
                        reader.accept(line.removePrefix("\uFEFF").trim())
                    } catch (error: IllegalArgumentException) {
                        throw IllegalArgumentException("Invalid --mapping $path at line ${index + 1}: ${error.message}", error)
                    }
                }
            }
            require(reader.classes.isNotEmpty()) { "No class mappings in --mapping $path" }
            return ProguardMapping(reader.classes, reader.indexMembers())
        }
    }
}

private const val RESIDUAL_SIGNATURE = "com.android.tools.r8.residualsignature"
private val classLine = Regex("""([^\s:;\[()]+)\s+->\s+([^\s:;\[()]+):""")
private val memberLine = Regex(
    """(?:(?<range>\d+:\d+):)?(?<type>[^\s:()]+)\s+(?<original>[^\s:()]+)""" +
        """(?:\((?<parameters>[^()]*)\)(?::(?<line>\d+)(?::(?<end>\d+))?)?)?\s+->\s+(?<name>[^\s:()]+)"""
)
private val objectDescriptor = Regex("L[^;]+;")
private val primitives = mapOf(
    "void" to "V", "boolean" to "Z", "byte" to "B", "char" to "C", "short" to "S",
    "int" to "I", "long" to "J", "float" to "F", "double" to "D"
)

/** A single pass over the text. Resolve forward references after all class names are known. */
private class MappingReader {
    val classes = HashMap<String, String>()
    private val obfuscated = HashMap<String, String>()
    private val records = HashMap<String, MutableMap<MemberTypeKey, Member>>()
    private var owner: String? = null
    private var pending: Member? = null

    fun accept(line: String) {
        when {
            line.isEmpty() -> return
            line.startsWith('#') -> if (RESIDUAL_SIGNATURE in line && line.drop(1).trimStart().startsWith('{')) {
                residualSignature(line.drop(1))
            }
            line.endsWith(':') -> {
                flush()
                val (source, target) = requireNotNull(classLine.matchEntire(line)) { "expected a class mapping" }.destructured
                val from = classDescriptor(source)
                val to = classDescriptor(target)
                val previousSource = classes.putIfAbsent(to, from)
                val previousTarget = obfuscated.putIfAbsent(from, to)
                require(previousSource == null || previousSource == from) { "conflicting class mappings for $target" }
                require(previousTarget == null || previousTarget == to) { "conflicting class mappings for $source" }
                owner = to
            }
            else -> acceptMember(line)
        }
    }

    private fun acceptMember(line: String) {
        val clazz = requireNotNull(owner) { "member before class mapping" }
        val groups = requireNotNull(memberLine.matchEntire(line)) { "expected a field or method mapping" }.groups
        val range = groups["range"]?.value
        val name = requireNotNull(groups["name"]).value
        val original = requireNotNull(groups["original"]).value
        val parameters = groups["parameters"]?.value
        require(parameters != null || range == null) { "line range on a field" }
        val result = descriptor(requireNotNull(groups["type"]).value, parameters != null)
        val signature = when {
            parameters == null -> result
            parameters.isBlank() -> "()$result"
            else -> parameters.split(',').joinToString("", "(", ")$result") { descriptor(it.trim(), false) }
        }
        // Inline callers have a single source line. Equal ranges alone can also occur on
        // independent overloads. In a stack only the outermost frame names the DEX method.
        val caller = range != null && groups["line"] != null && groups["end"] == null
        if (!caller || range != pending?.range || name != pending?.name) flush()
        pending = Member(MemberTypeKey(clazz, original, signature), name, range)
    }

    private fun residualSignature(comment: String) {
        val metadata = try {
            JsonParser.parseString(comment).asJsonObject
        } catch (error: JsonParseException) {
            throw IllegalArgumentException("invalid R8 residual signature", error)
        }
        val id = metadata["id"] ?: return
        if (!id.isJsonPrimitive || id.asString != RESIDUAL_SIGNATURE) return
        val member = requireNotNull(pending) { "residual signature without a member" }
        val signature = metadata["signature"]
        require(signature != null && signature.isJsonPrimitive && signature.asJsonPrimitive.isString) { "missing residual signature" }
        require(signature.asString.isNotBlank() && signature.asString.startsWith('(') == member.original.descriptor.startsWith('(')) {
            "invalid residual signature for ${member.original.name}"
        }
        member.residual = signature.asString
    }

    private fun flush() {
        val member = pending ?: return
        // R8 may attach the residual signature only to the first of many ranges.
        val declarations = records.getOrPut(member.original.owner) { HashMap() }
        if (member.residual != null) declarations[member.original] = member else declarations.putIfAbsent(member.original, member)
        pending = null
    }

    fun indexMembers(): Map<MemberTypeKey, String> {
        flush()
        val result = HashMap<MemberTypeKey, String>()
        for (declarations in records.values) {
            val names = HashMap<MemberTypeKey, String>()
            for ((source, member) in declarations) {
                val descriptor = member.residual ?: objectDescriptor.replace(source.descriptor) { obfuscated[it.value] ?: it.value }
                val key = MemberTypeKey(source.owner, member.name, descriptor)
                val name = source.name.substringAfterLast('.')
                // A mapping with several possible originals cannot identify one from the DEX alone.
                names.merge(key, name) { old, new -> if (old == new) old else member.name }
            }
            addDistinctNames(names, result)
        }
        return result
    }

    // R8 can remove parameters from different overloads, leaving the same prototype under
    // distinct DEX names. Never combine their definitions or callers into a single graph node.
    private fun addDistinctNames(names: MutableMap<MemberTypeKey, String>, result: MutableMap<MemberTypeKey, String>) {
        val bySignature = HashMap<MemberTypeKey, MemberTypeKey>()
        val conflicts = ArrayDeque<MemberTypeKey>()
        for ((key, name) in names) {
            val previous = bySignature.putIfAbsent(key.copy(name = name), key) ?: continue
            conflicts.add(previous)
            conflicts.add(key)
        }
        while (conflicts.isNotEmpty()) {
            val key = conflicts.removeFirst()
            if (names.remove(key) != null) bySignature[key]?.let { conflicts.add(it) }
        }
        for ((key, name) in names) if (key.name != name) result[key] = name
    }

    private class Member(val original: MemberTypeKey, val name: String, val range: String?, var residual: String? = null)

    private fun descriptor(type: String, allowVoid: Boolean): String {
        val name = type.substringBefore('[')
        val arrays = type.substring(name.length)
        val prefix = "[".repeat(arrays.length / 2)
        require(name.isNotEmpty() && arrays == "[]".repeat(prefix.length) && (name != "void" || allowVoid && arrays.isEmpty())) {
            "invalid type '$type'"
        }
        return prefix + (primitives[name] ?: classDescriptor(name))
    }
}
