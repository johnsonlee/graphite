// Generated from schema/legacy-nodes.json by schema/generate_legacy_nodes.py.
@file:Suppress("CyclomaticComplexMethod", "LongMethod") // Exhaustive catalogue dispatch.

package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.AnnotationNode
import io.johnsonlee.graphite.core.BooleanConstant
import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.ClassConstant
import io.johnsonlee.graphite.core.DoubleConstant
import io.johnsonlee.graphite.core.EnumConstant
import io.johnsonlee.graphite.core.FieldNode
import io.johnsonlee.graphite.core.FloatConstant
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.LegacyNodeTags
import io.johnsonlee.graphite.core.LocalVariable
import io.johnsonlee.graphite.core.LongConstant
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.NullConstant
import io.johnsonlee.graphite.core.ParameterNode
import io.johnsonlee.graphite.core.ResourceFileNode
import io.johnsonlee.graphite.core.ResourceValueNode
import io.johnsonlee.graphite.core.ReturnNode
import io.johnsonlee.graphite.core.StringConstant
import io.johnsonlee.graphite.core.TypeDescriptor
import java.io.DataInput
import java.io.DataOutputStream

internal fun graphNodeTagOf(node: Node): Int =
    when (node) {
        is IntConstant -> LegacyNodeTags.TAG_INT_CONSTANT
        is StringConstant -> LegacyNodeTags.TAG_STRING_CONSTANT
        is LongConstant -> LegacyNodeTags.TAG_LONG_CONSTANT
        is FloatConstant -> LegacyNodeTags.TAG_FLOAT_CONSTANT
        is DoubleConstant -> LegacyNodeTags.TAG_DOUBLE_CONSTANT
        is BooleanConstant -> LegacyNodeTags.TAG_BOOLEAN_CONSTANT
        is NullConstant -> LegacyNodeTags.TAG_NULL_CONSTANT
        is EnumConstant -> LegacyNodeTags.TAG_ENUM_CONSTANT
        is LocalVariable -> LegacyNodeTags.TAG_LOCAL_VARIABLE
        is FieldNode -> LegacyNodeTags.TAG_FIELD_NODE
        is ParameterNode -> LegacyNodeTags.TAG_PARAMETER_NODE
        is ReturnNode -> LegacyNodeTags.TAG_RETURN_NODE
        is CallSiteNode -> LegacyNodeTags.TAG_CALL_SITE_NODE
        is AnnotationNode -> LegacyNodeTags.TAG_ANNOTATION_NODE
        is ResourceValueNode -> LegacyNodeTags.TAG_RESOURCE_VALUE_NODE
        is ResourceFileNode -> LegacyNodeTags.TAG_RESOURCE_FILE_NODE
        is ClassConstant -> LegacyNodeTags.TAG_CLASS_CONSTANT
    }

internal fun collectNodeStrings(node: Node, dest: MutableSet<String>) {
    when (node) {
        is IntConstant -> Unit
        is StringConstant -> dest.add(node.value)
        is LongConstant -> Unit
        is FloatConstant -> Unit
        is DoubleConstant -> Unit
        is BooleanConstant -> Unit
        is NullConstant -> Unit
        is EnumConstant -> {
            dest.add(node.enumType.className)
            dest.add(node.enumName)
            collectGraphValueStrings(node.constructorArgs, dest)
        }
        is LocalVariable -> {
            dest.add(node.name)
            dest.add(node.type.className)
            collectGraphMethodStrings(node.method, dest)
        }
        is FieldNode -> {
            dest.add(node.descriptor.declaringClass.className)
            dest.add(node.descriptor.name)
            dest.add(node.descriptor.type.className)
        }
        is ParameterNode -> {
            dest.add(node.type.className)
            collectGraphMethodStrings(node.method, dest)
        }
        is ReturnNode -> {
            collectGraphMethodStrings(node.method, dest)
            node.actualType?.let { dest.add(it.className) }
        }
        is CallSiteNode -> {
            collectGraphMethodStrings(node.caller, dest)
            collectGraphMethodStrings(node.callee, dest)
        }
        is AnnotationNode -> {
            dest.add(node.name)
            dest.add(node.className)
            dest.add(node.memberName)
            for ((key, value) in node.values) {
                dest.add(key)
                collectGraphValueString(value, dest)
            }
        }
        is ResourceValueNode -> {
            dest.add(node.path)
            dest.add(node.key)
            dest.add(node.format)
            node.profile?.let(dest::add)
            collectGraphValueString(node.value, dest)
        }
        is ResourceFileNode -> {
            dest.add(node.path)
            dest.add(node.source)
            dest.add(node.format)
            node.profile?.let(dest::add)
        }
        is ClassConstant -> dest.add(node.value)
    }
}

internal fun writeGraphNode(dos: DataOutputStream, node: Node, strings: StringTable): Int {
    dos.writeInt(node.id.value)
    val tag = graphNodeTagOf(node)
    dos.writeByte(tag)
    when (node) {
        is IntConstant -> dos.writeInt(node.value)
        is StringConstant -> dos.writeInt(strings.indexOf(node.value))
        is LongConstant -> dos.writeLong(node.value)
        is FloatConstant -> dos.writeFloat(node.value)
        is DoubleConstant -> dos.writeDouble(node.value)
        is BooleanConstant -> dos.writeBoolean(node.value)
        is NullConstant -> Unit
        is EnumConstant -> {
            dos.writeInt(strings.indexOf(node.enumType.className))
            dos.writeInt(strings.indexOf(node.enumName))
            dos.writeInt(node.constructorArgs.size)
            for (arg in node.constructorArgs) writeGraphValue(dos, arg, strings)
        }
        is LocalVariable -> {
            dos.writeInt(strings.indexOf(node.name))
            dos.writeInt(strings.indexOf(node.type.className))
            writeGraphMethodDescriptor(dos, node.method, strings)
        }
        is FieldNode -> {
            writeFieldDescriptor(dos, node.descriptor, strings)
            dos.writeBoolean(node.isStatic)
        }
        is ParameterNode -> {
            dos.writeInt(node.index)
            dos.writeInt(strings.indexOf(node.type.className))
            writeGraphMethodDescriptor(dos, node.method, strings)
        }
        is ReturnNode -> {
            writeGraphMethodDescriptor(dos, node.method, strings)
            writeOptionalString(dos, node.actualType?.className, strings)
        }
        is CallSiteNode -> {
            writeGraphMethodDescriptor(dos, node.caller, strings)
            writeGraphMethodDescriptor(dos, node.callee, strings)
            dos.writeInt(node.lineNumber ?: -1)
            dos.writeInt(node.receiver?.value ?: -1)
            dos.writeInt(node.arguments.size)
            for (id in node.arguments) dos.writeInt(id.value)
        }
        is AnnotationNode -> {
            dos.writeInt(strings.indexOf(node.name))
            dos.writeInt(strings.indexOf(node.className))
            dos.writeInt(strings.indexOf(node.memberName))
            writeAnnotationValues(dos, node.values, strings)
        }
        is ResourceValueNode -> {
            dos.writeInt(strings.indexOf(node.path))
            dos.writeInt(strings.indexOf(node.key))
            writeGraphValue(dos, node.value, strings)
            dos.writeInt(strings.indexOf(node.format))
            writeOptionalString(dos, node.profile, strings)
        }
        is ResourceFileNode -> {
            dos.writeInt(strings.indexOf(node.path))
            dos.writeInt(strings.indexOf(node.source))
            dos.writeInt(strings.indexOf(node.format))
            writeOptionalString(dos, node.profile, strings)
        }
        is ClassConstant -> dos.writeInt(strings.indexOf(node.value))
    }
    return tag
}

internal fun readGraphNode(
    dis: DataInput,
    strings: StringTable,
    formatVersion: Int = NodeSerializer.FORMAT_VERSION,
    ordinals: CallSiteOrdinals = CallSiteOrdinals.EMPTY
): Node {
    val id = NodeId(dis.readInt())
    return when (val tag = dis.readByte().toInt()) {
        LegacyNodeTags.TAG_INT_CONSTANT -> IntConstant(id, dis.readInt())
        LegacyNodeTags.TAG_STRING_CONSTANT -> StringConstant(id, strings.get(dis.readInt()))
        LegacyNodeTags.TAG_LONG_CONSTANT -> LongConstant(id, dis.readLong())
        LegacyNodeTags.TAG_FLOAT_CONSTANT -> FloatConstant(id, dis.readFloat())
        LegacyNodeTags.TAG_DOUBLE_CONSTANT -> DoubleConstant(id, dis.readDouble())
        LegacyNodeTags.TAG_BOOLEAN_CONSTANT -> BooleanConstant(id, dis.readBoolean())
        LegacyNodeTags.TAG_NULL_CONSTANT -> NullConstant(id)
        LegacyNodeTags.TAG_ENUM_CONSTANT -> EnumConstant(
            id,
            TypeDescriptor(strings.get(dis.readInt())),
            strings.get(dis.readInt()),
            (0 until dis.readInt()).map { readGraphValue(dis, strings, formatVersion) }
        )
        LegacyNodeTags.TAG_LOCAL_VARIABLE -> LocalVariable(
            id,
            strings.get(dis.readInt()),
            TypeDescriptor(strings.get(dis.readInt())),
            readGraphMethodDescriptor(dis, strings)
        )
        LegacyNodeTags.TAG_FIELD_NODE -> FieldNode(
            id,
            readFieldDescriptor(dis, strings),
            dis.readBoolean()
        )
        LegacyNodeTags.TAG_PARAMETER_NODE -> ParameterNode(
            id,
            dis.readInt(),
            TypeDescriptor(strings.get(dis.readInt())),
            readGraphMethodDescriptor(dis, strings)
        )
        LegacyNodeTags.TAG_RETURN_NODE -> ReturnNode(
            id,
            readGraphMethodDescriptor(dis, strings),
            if (dis.readBoolean()) TypeDescriptor(strings.get(dis.readInt())) else null
        )
        LegacyNodeTags.TAG_CALL_SITE_NODE -> callSiteWithOrdinals(
            id,
            readGraphMethodDescriptor(dis, strings),
            readGraphMethodDescriptor(dis, strings),
            dis.readInt().takeUnless { it == -1 },
            dis.readInt().takeUnless { it == -1 }?.let(::NodeId),
            (0 until dis.readInt()).map { NodeId(dis.readInt()) },
            ordinals
        )
        LegacyNodeTags.TAG_ANNOTATION_NODE -> AnnotationNode(
            id,
            strings.get(dis.readInt()),
            strings.get(dis.readInt()),
            strings.get(dis.readInt()),
            readAnnotationValues(dis, strings, formatVersion)
        )
        LegacyNodeTags.TAG_RESOURCE_VALUE_NODE -> ResourceValueNode(
            id,
            strings.get(dis.readInt()),
            strings.get(dis.readInt()),
            readGraphValue(dis, strings, formatVersion),
            strings.get(dis.readInt()),
            if (dis.readBoolean()) strings.get(dis.readInt()) else null
        )
        LegacyNodeTags.TAG_RESOURCE_FILE_NODE -> ResourceFileNode(
            id,
            strings.get(dis.readInt()),
            strings.get(dis.readInt()),
            strings.get(dis.readInt()),
            if (dis.readBoolean()) strings.get(dis.readInt()) else null
        )
        LegacyNodeTags.TAG_CLASS_CONSTANT -> ClassConstant(id, strings.get(dis.readInt()))
        else -> throw IllegalArgumentException("Unknown node tag: $tag")
    }
}
