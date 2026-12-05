// Generated from schema/legacy-nodes.json by schema/generate_legacy_nodes.py.
// Private spill binding v1; not the persisted graph.nodedata layout.
package io.johnsonlee.graphite.graph

import io.johnsonlee.graphite.core.AnnotationNode
import io.johnsonlee.graphite.core.BooleanConstant
import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.ClassConstant
import io.johnsonlee.graphite.core.DoubleConstant
import io.johnsonlee.graphite.core.EnumConstant
import io.johnsonlee.graphite.core.FieldDescriptor
import io.johnsonlee.graphite.core.FieldNode
import io.johnsonlee.graphite.core.FloatConstant
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.LegacyNodeTags
import io.johnsonlee.graphite.core.LocalVariable
import io.johnsonlee.graphite.core.LongConstant
import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.NullConstant
import io.johnsonlee.graphite.core.ParameterNode
import io.johnsonlee.graphite.core.ResourceFileNode
import io.johnsonlee.graphite.core.ResourceValueNode
import io.johnsonlee.graphite.core.ReturnNode
import io.johnsonlee.graphite.core.StringConstant
import io.johnsonlee.graphite.core.TypeDescriptor
import io.johnsonlee.graphite.graph.MmapGraphBuilder.Companion.readAnyValue
import io.johnsonlee.graphite.graph.MmapGraphBuilder.Companion.readMethodDescriptor
import io.johnsonlee.graphite.graph.MmapGraphBuilder.Companion.readString
import io.johnsonlee.graphite.graph.MmapGraphBuilder.Companion.readTypeDescriptor
import io.johnsonlee.graphite.graph.MmapGraphBuilder.Companion.writeString
import java.io.DataInput
import java.io.DataOutput

@Suppress("CyclomaticComplexMethod", "LongMethod") // One straight-line case per schema kind.
internal fun readSpillNode(s: DataInput, nodeMethods: List<MethodDescriptor>, nodeTypes: List<TypeDescriptor>): Node {
    val id = NodeId(s.readInt())
    return when (val tag = s.readByte().toInt()) {
        LegacyNodeTags.TAG_INT_CONSTANT -> IntConstant(
            id = id,
            value = s.readInt())
        LegacyNodeTags.TAG_STRING_CONSTANT -> StringConstant(
            id = id,
            value = readString(s))
        LegacyNodeTags.TAG_LONG_CONSTANT -> LongConstant(
            id = id,
            value = s.readLong())
        LegacyNodeTags.TAG_FLOAT_CONSTANT -> FloatConstant(
            id = id,
            value = s.readFloat())
        LegacyNodeTags.TAG_DOUBLE_CONSTANT -> DoubleConstant(
            id = id,
            value = s.readDouble())
        LegacyNodeTags.TAG_BOOLEAN_CONSTANT -> BooleanConstant(
            id = id,
            value = s.readBoolean())
        LegacyNodeTags.TAG_NULL_CONSTANT -> NullConstant(
            id = id)
        LegacyNodeTags.TAG_ENUM_CONSTANT -> EnumConstant(
            id = id,
            enumType = readTypeDescriptor(s, nodeTypes),
            enumName = readString(s),
            constructorArgs = (0 until s.readInt()).map { readAnyValue(s, nodeTypes) })
        LegacyNodeTags.TAG_LOCAL_VARIABLE -> LocalVariable(
            id = id,
            name = readString(s),
            type = readTypeDescriptor(s, nodeTypes),
            method = readMethodDescriptor(s, nodeMethods))
        LegacyNodeTags.TAG_FIELD_NODE -> FieldNode(
            id = id,
            descriptor = FieldDescriptor(readTypeDescriptor(s, nodeTypes), readString(s), readTypeDescriptor(s, nodeTypes)),
            isStatic = s.readBoolean())
        LegacyNodeTags.TAG_PARAMETER_NODE -> ParameterNode(
            id = id,
            index = s.readInt(),
            type = readTypeDescriptor(s, nodeTypes),
            method = readMethodDescriptor(s, nodeMethods))
        LegacyNodeTags.TAG_RETURN_NODE -> ReturnNode(
            id = id,
            method = readMethodDescriptor(s, nodeMethods),
            actualType = if (s.readBoolean()) readTypeDescriptor(s, nodeTypes) else null)
        LegacyNodeTags.TAG_CALL_SITE_NODE -> CallSiteNode(
            id = id,
            caller = readMethodDescriptor(s, nodeMethods),
            callee = readMethodDescriptor(s, nodeMethods),
            lineNumber = s.readInt().takeUnless { it == -1 },
            receiver = s.readInt().takeUnless { it == -1 }?.let(::NodeId),
            arguments = (0 until s.readInt()).map { NodeId(s.readInt()) },
            ordinal = s.readInt().takeUnless { it == Int.MIN_VALUE },
            origin = s.readInt().takeUnless { it == -1 }?.let(::NodeId))
        LegacyNodeTags.TAG_ANNOTATION_NODE -> AnnotationNode(
            id = id,
            name = readString(s),
            className = readString(s),
            memberName = readString(s),
            values = readSpillAttributes(s, nodeTypes))
        LegacyNodeTags.TAG_RESOURCE_VALUE_NODE -> ResourceValueNode(
            id = id,
            path = readString(s),
            key = readString(s),
            value = readAnyValue(s, nodeTypes),
            format = readString(s),
            profile = if (s.readBoolean()) readString(s) else null)
        LegacyNodeTags.TAG_RESOURCE_FILE_NODE -> ResourceFileNode(
            id = id,
            path = readString(s),
            source = readString(s),
            format = readString(s),
            profile = if (s.readBoolean()) readString(s) else null)
        LegacyNodeTags.TAG_CLASS_CONSTANT -> ClassConstant(
            id = id,
            value = readString(s))
        else -> error("Unknown node type tag: $tag")
    }
}

private fun readSpillAttributes(s: DataInput, nodeTypes: List<TypeDescriptor>): Map<String, Any?> {
    val count = s.readInt()
    val result = mutableMapOf<String, Any?>()
    repeat(count) {
        val key = readString(s)
        result[key] = readAnyValue(s, nodeTypes)
    }
    return result
}

@Suppress("CyclomaticComplexMethod", "LongMethod") // One straight-line case per schema kind.
internal fun MmapGraphBuilder.writeSpillNode(dos: DataOutput, node: Node) {
    dos.writeInt(node.id.value)
    when (node) {
        is IntConstant -> {
            dos.writeByte(LegacyNodeTags.TAG_INT_CONSTANT)
            dos.writeInt(node.value)
        }
        is StringConstant -> {
            dos.writeByte(LegacyNodeTags.TAG_STRING_CONSTANT)
            writeString(dos, node.value)
        }
        is LongConstant -> {
            dos.writeByte(LegacyNodeTags.TAG_LONG_CONSTANT)
            dos.writeLong(node.value)
        }
        is FloatConstant -> {
            dos.writeByte(LegacyNodeTags.TAG_FLOAT_CONSTANT)
            dos.writeFloat(node.value)
        }
        is DoubleConstant -> {
            dos.writeByte(LegacyNodeTags.TAG_DOUBLE_CONSTANT)
            dos.writeDouble(node.value)
        }
        is BooleanConstant -> {
            dos.writeByte(LegacyNodeTags.TAG_BOOLEAN_CONSTANT)
            dos.writeBoolean(node.value)
        }
        is NullConstant -> {
            dos.writeByte(LegacyNodeTags.TAG_NULL_CONSTANT)
        }
        is EnumConstant -> {
            dos.writeByte(LegacyNodeTags.TAG_ENUM_CONSTANT)
            writeTypeDescriptor(dos, node.enumType)
            writeString(dos, node.enumName)
            dos.writeInt(node.constructorArgs.size)
            for (value in node.constructorArgs) writeAnyValue(dos, value)
        }
        is LocalVariable -> {
            dos.writeByte(LegacyNodeTags.TAG_LOCAL_VARIABLE)
            writeString(dos, node.name)
            writeTypeDescriptor(dos, node.type)
            writeMethodDescriptor(dos, node.method)
        }
        is FieldNode -> {
            dos.writeByte(LegacyNodeTags.TAG_FIELD_NODE)
            writeTypeDescriptor(dos, node.descriptor.declaringClass)
            writeString(dos, node.descriptor.name)
            writeTypeDescriptor(dos, node.descriptor.type)
            dos.writeBoolean(node.isStatic)
        }
        is ParameterNode -> {
            dos.writeByte(LegacyNodeTags.TAG_PARAMETER_NODE)
            dos.writeInt(node.index)
            writeTypeDescriptor(dos, node.type)
            writeMethodDescriptor(dos, node.method)
        }
        is ReturnNode -> {
            dos.writeByte(LegacyNodeTags.TAG_RETURN_NODE)
            writeMethodDescriptor(dos, node.method)
            dos.writeBoolean(node.actualType != null)
            if (node.actualType != null) writeTypeDescriptor(dos, node.actualType)
        }
        is CallSiteNode -> {
            dos.writeByte(LegacyNodeTags.TAG_CALL_SITE_NODE)
            writeMethodDescriptor(dos, node.caller)
            writeMethodDescriptor(dos, node.callee)
            dos.writeInt(node.lineNumber ?: -1)
            dos.writeInt(node.receiver?.value ?: -1)
            dos.writeInt(node.arguments.size)
            for (id in node.arguments) dos.writeInt(id.value)
            dos.writeInt(node.ordinal ?: Int.MIN_VALUE)
            dos.writeInt(node.origin?.value ?: -1)
        }
        is AnnotationNode -> {
            dos.writeByte(LegacyNodeTags.TAG_ANNOTATION_NODE)
            writeString(dos, node.name)
            writeString(dos, node.className)
            writeString(dos, node.memberName)
            dos.writeInt(node.values.size)
            for ((key, value) in node.values) {
                writeString(dos, key)
                writeAnyValue(dos, value)
            }
        }
        is ResourceValueNode -> {
            dos.writeByte(LegacyNodeTags.TAG_RESOURCE_VALUE_NODE)
            writeString(dos, node.path)
            writeString(dos, node.key)
            writeAnyValue(dos, node.value)
            writeString(dos, node.format)
            dos.writeBoolean(node.profile != null)
            if (node.profile != null) writeString(dos, node.profile)
        }
        is ResourceFileNode -> {
            dos.writeByte(LegacyNodeTags.TAG_RESOURCE_FILE_NODE)
            writeString(dos, node.path)
            writeString(dos, node.source)
            writeString(dos, node.format)
            dos.writeBoolean(node.profile != null)
            if (node.profile != null) writeString(dos, node.profile)
        }
        is ClassConstant -> {
            dos.writeByte(LegacyNodeTags.TAG_CLASS_CONSTANT)
            writeString(dos, node.value)
        }
    }
}
