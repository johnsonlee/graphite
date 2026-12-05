package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.core.TypeDescriptor
import io.johnsonlee.graphite.core.LegacyNodeTags
import io.johnsonlee.graphite.core.jvmMethodDescriptor
import io.johnsonlee.graphite.core.jvmTypeDescriptor
import io.johnsonlee.graphite.graph.MemberTypeKey

/**
 * A query property consumes its own values; physical framing follows generated [LegacyQueryFrame.checkNodeFields].
 * The scalar projections are checked against the generated public accessor over the complete historical codec catalogue
 * by QueryUsedDependenciesTest; these helpers do not define an alternative persisted layout or public property schema.
 */
internal fun MappedGraphContext.readSelectedProperty(
    frames: LegacyPhysicalFrames, offset: Long, property: String, check: () -> Unit, fallback: () -> Any?
): Any? {
    val input = ByteBufferDataInput(mappedNodeData, offset.toInt())
    val header = frames.validate(offset, input, nodeDataVersion, null, check, member = null)
    frames.checkTag(offset, header.second)
    val reader = SelectedPropertyReader(this, header.first, offset.toInt() + NODE_HEADER_BYTES, frames.end(offset), check)
    return reader.read(header.second, property, fallback)
}

internal fun MappedGraphContext.readSelectedCallee(
    frames: LegacyPhysicalFrames, offset: Long, check: () -> Unit
): MethodDescriptor? {
    val input = ByteBufferDataInput(mappedNodeData, offset.toInt())
    val header = frames.validate(offset, input, nodeDataVersion, null, check, member = null)
    frames.checkTag(offset, header.second)
    if (header.second != LegacyNodeTags.TAG_CALL_SITE_NODE) return null
    return SelectedPropertyReader(this, header.first, offset.toInt() + NODE_HEADER_BYTES, frames.end(offset), check).callee()
}

internal fun MappedGraphContext.readSelectedKeys(
    frames: LegacyPhysicalFrames, offset: Long, fixed: List<String>, declared: List<String>, check: () -> Unit
): List<String> {
    val header = frames.validate(offset, ByteBufferDataInput(mappedNodeData, offset.toInt()), nodeDataVersion, null, check, member = null)
    frames.checkTag(offset, header.second)
    return SelectedPropertyReader(this, header.first, offset.toInt() + NODE_HEADER_BYTES, frames.end(offset), check)
        .keys(header.second, fixed, declared)
}

private const val THREE_STRING_FIELDS = 3
private const val CLASS_PROPERTY = "class"
private const val METHOD_PROPERTY = "method"
private const val FORMAT_PROPERTY = "format"
private const val PROFILE_PROPERTY = "profile"

private fun MappedGraphContext.stringAt(position: Int, index: Int): String =
    stringTable.get(mappedNodeData.getInt(position + index * Int.SIZE_BYTES))

private class SelectedPropertyReader(
    private val context: MappedGraphContext,
    private val nodeId: Int,
    private var position: Int,
    private val end: Long,
    private val check: () -> Unit
) {
    private fun int(): Int = context.mappedNodeData.getInt(position).also { position += Int.SIZE_BYTES }
    private fun string(): String = context.stringTable.get(int())
    private fun skipMethod() {
        position += 2 * Int.SIZE_BYTES
        val count = int().coerceAtLeast(0)
        position += (count + 1) * Int.SIZE_BYTES
    }
    private fun methodProperty(descriptor: Boolean = false): String {
        val owner = if (descriptor) { position += Int.SIZE_BYTES; "" } else string()
        val name = if (descriptor) { position += Int.SIZE_BYTES; "" } else string()
        val parameters = (0 until int()).map { string() }
        return if (descriptor) jvmMethodDescriptor(parameters, string())
            else "$owner.$name(${parameters.joinToString(",")})"
    }
    private fun value(selected: Boolean, annotation: Boolean = false): Any? {
        val input = ByteBufferDataInput(context.mappedNodeData, position)
        return if (selected) {
            val value = if (annotation) readGraphAnnotationValue(input, context.stringTable, context.nodeDataVersion)
                else readGraphValue(input, context.stringTable, context.nodeDataVersion)
            value.also { position = input.currentPosition }
        } else {
            val frame = LegacyQueryFrame(input, position.toLong(), end, context.nodeDataVersion, null, null, check)
            if (annotation && context.nodeDataVersion == NodeSerializer.LEGACY_FORMAT_VERSION) frame.stringId()
            else frame.value()
            position = frame.position.toInt()
            null
        }
    }

    fun read(tag: Int, property: String, fallback: () -> Any?): Any? = when {
        (property == "generic_type" || property == "type_info") &&
            tag in setOf(LegacyNodeTags.TAG_FIELD_NODE, LegacyNodeTags.TAG_PARAMETER_NODE, LegacyNodeTags.TAG_RETURN_NODE) ->
            declaration(tag, property)
        property == "type" && tag !in setOf(
            LegacyNodeTags.TAG_LOCAL_VARIABLE, LegacyNodeTags.TAG_FIELD_NODE,
            LegacyNodeTags.TAG_PARAMETER_NODE, LegacyNodeTags.TAG_ANNOTATION_NODE) -> nodeClassForTag(tag)?.simpleName
        else -> when (tag) {
            LegacyNodeTags.TAG_CALL_SITE_NODE -> call(property, fallback)
            LegacyNodeTags.TAG_ANNOTATION_NODE -> annotation(property)
            LegacyNodeTags.TAG_FIELD_NODE -> field(property, fallback)
            LegacyNodeTags.TAG_LOCAL_VARIABLE -> local(property, fallback)
            LegacyNodeTags.TAG_PARAMETER_NODE -> parameter(property, fallback)
            LegacyNodeTags.TAG_RETURN_NODE -> returnNode(property, fallback)
            LegacyNodeTags.TAG_ENUM_CONSTANT -> enumNode(property, fallback)
            LegacyNodeTags.TAG_RESOURCE_VALUE_NODE -> resourceValue(property, fallback)
            LegacyNodeTags.TAG_RESOURCE_FILE_NODE -> resourceFile(property, fallback)
            else -> fallback()
        }
    }

    private fun declaration(tag: Int, property: String?): Any? {
        val table = context.declaredTypeTable.value
        if (table.types.isEmpty()) return if (property == null) false else null
        val typeId = when (tag) {
            LegacyNodeTags.TAG_FIELD_NODE -> table.fields[MemberTypeKey(string(), string(), jvmTypeDescriptor(string()))]
            LegacyNodeTags.TAG_PARAMETER_NODE -> {
                val index = int()
                position += Int.SIZE_BYTES // Erased parameter type is not part of the method's declaration key.
                table.methods[methodKey()]?.parameterTypes?.getOrNull(index)
            }
            else -> table.methods[methodKey()]?.returnType
        }
        return when {
            property == null -> typeId != null
            typeId == null -> null
            property == "generic_type" -> table.render(typeId)
            else -> table.info(typeId)
        }
    }

    fun keys(tag: Int, fixed: List<String>, declared: List<String>): List<String> = when (tag) {
        LegacyNodeTags.TAG_ANNOTATION_NODE -> {
            val keys = fixed.toMutableSet()
            position += THREE_STRING_FIELDS * Int.SIZE_BYTES
            repeat(int().coerceAtLeast(0)) {
                check()
                keys.add(string())
                value(false, annotation = true)
            }
            keys.toList()
        }
        LegacyNodeTags.TAG_FIELD_NODE, LegacyNodeTags.TAG_PARAMETER_NODE, LegacyNodeTags.TAG_RETURN_NODE ->
            if (declaration(tag, null) == true) fixed + declared else fixed
        else -> fixed
    }

    fun callee(): MethodDescriptor {
        skipMethod()
        val owner = TypeDescriptor(string())
        val name = string()
        val parameters = (0 until int()).map { TypeDescriptor(string()) }
        return MethodDescriptor(owner, name, parameters, TypeDescriptor(string()))
    }

    private fun methodKey(): MemberTypeKey {
        val owner = string()
        val name = string()
        val parameters = (0 until int()).map { string() }
        return MemberTypeKey(owner, name, jvmMethodDescriptor(parameters, string()))
    }

    private fun field(property: String, fallback: () -> Any?): Any? = when (property) {
        CLASS_PROPERTY -> context.stringAt(position, 0)
        "name" -> context.stringAt(position, 1)
        "type" -> context.stringAt(position, 2)
        "static" -> context.mappedNodeData.get(position + THREE_STRING_FIELDS * Int.SIZE_BYTES).toInt() != 0
        else -> fallback()
    }

    private fun local(property: String, fallback: () -> Any?): Any? = when (property) {
        "name" -> context.stringAt(position, 0)
        "type" -> context.stringAt(position, 1)
        METHOD_PROPERTY -> { position += 2 * Int.SIZE_BYTES; methodProperty() }
        else -> fallback()
    }

    private fun parameter(property: String, fallback: () -> Any?): Any? = when (property) {
        "index" -> int()
        "type" -> context.stringAt(position, 1)
        METHOD_PROPERTY -> { position += 2 * Int.SIZE_BYTES; methodProperty() }
        else -> fallback()
    }

    private fun returnNode(property: String, fallback: () -> Any?): Any? = when (property) {
        METHOD_PROPERTY -> methodProperty()
        "actual_type" -> {
            skipMethod()
            val present = context.mappedNodeData.get(position++).toInt() != 0
            if (present) string() else null
        }
        else -> fallback()
    }

    private fun enumNode(property: String, fallback: () -> Any?): Any? = when (property) {
        "enum_type" -> context.stringAt(position, 0)
        "name" -> context.stringAt(position, 1)
        "value" -> { position += 2 * Int.SIZE_BYTES; if (int() > 0) value(true) else null }
        else -> fallback()
    }

    private fun resourceValue(property: String, fallback: () -> Any?): Any? = when (property) {
        "path" -> context.stringAt(position, 0)
        "key" -> context.stringAt(position, 1)
        "value" -> { position += 2 * Int.SIZE_BYTES; value(true) }
        FORMAT_PROPERTY, PROFILE_PROPERTY -> {
            position += 2 * Int.SIZE_BYTES
            value(false)
            if (property == FORMAT_PROPERTY) string() else {
                position += Int.SIZE_BYTES
                if (context.mappedNodeData.get(position++).toInt() != 0) string() else null
            }
        }
        else -> fallback()
    }

    private fun resourceFile(property: String, fallback: () -> Any?): Any? = when (property) {
        "path" -> context.stringAt(position, 0)
        "source" -> context.stringAt(position, 1)
        FORMAT_PROPERTY -> context.stringAt(position, 2)
        PROFILE_PROPERTY -> {
            position += THREE_STRING_FIELDS * Int.SIZE_BYTES
            if (context.mappedNodeData.get(position++).toInt() != 0) string() else null
        }
        else -> fallback()
    }

    private fun call(property: String, fallback: () -> Any?): Any? = when {
        property == "type" -> "CallSiteNode"
        property == "ordinal" -> context.callSiteOrdinals.value[nodeId]
        property == "line" -> {
            skipMethod()
            skipMethod()
            int().takeUnless { it == -1 }
        }
        property.startsWith("caller_") || property.startsWith("callee_") -> {
            if (property.startsWith("callee_")) skipMethod()
            when (property.substringAfter('_')) {
                CLASS_PROPERTY -> context.stringAt(position, 0)
                "name" -> context.stringAt(position, 1)
                "signature" -> methodProperty()
                "descriptor" -> methodProperty(descriptor = true)
                else -> fallback()
            }
        }
        else -> fallback()
    }

    private fun annotation(property: String): Any? = when (property) {
        "name" -> context.stringAt(position, 0)
        CLASS_PROPERTY -> context.stringAt(position, 1)
        "member" -> context.stringAt(position, 2)
        else -> {
            position += THREE_STRING_FIELDS * Int.SIZE_BYTES
            val count = int().coerceAtLeast(0)
            val values = if (property == "values") linkedMapOf<String, Any?>() else null
            var selectedOffset: Int? = null
            repeat(count) {
                check()
                val key = string()
                if (key == property) selectedOffset = position
                val item = value(values != null, annotation = true)
                if (values != null) values[key] = item
            }
            if (values != null) values.toString() else {
                val selected = selectedOffset?.let { position = it; value(true, annotation = true) }
                selected ?: if (property == "type") "AnnotationNode" else null
            }
        }
    }
}
