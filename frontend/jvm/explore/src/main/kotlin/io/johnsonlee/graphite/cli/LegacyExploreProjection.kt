// Generated from schema/legacy-public-nodes.json, legacy-nodes.json and legacy-edges.json.
@file:Suppress("CyclomaticComplexMethod", "LongMethod", "StringLiteralDuplication") // Static compatibility bindings.

package io.johnsonlee.graphite.cli

import io.johnsonlee.graphite.core.AnnotationNode
import io.johnsonlee.graphite.core.BooleanConstant
import io.johnsonlee.graphite.core.CallEdge
import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.ClassConstant
import io.johnsonlee.graphite.core.ControlFlowEdge
import io.johnsonlee.graphite.core.DataFlowEdge
import io.johnsonlee.graphite.core.DoubleConstant
import io.johnsonlee.graphite.core.Edge
import io.johnsonlee.graphite.core.EnumConstant
import io.johnsonlee.graphite.core.FieldNode
import io.johnsonlee.graphite.core.FloatConstant
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.LocalVariable
import io.johnsonlee.graphite.core.LongConstant
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.NullConstant
import io.johnsonlee.graphite.core.ParameterNode
import io.johnsonlee.graphite.core.ResourceEdge
import io.johnsonlee.graphite.core.ResourceFileNode
import io.johnsonlee.graphite.core.ResourceValueNode
import io.johnsonlee.graphite.core.ReturnNode
import io.johnsonlee.graphite.core.StringConstant
import io.johnsonlee.graphite.core.TypeEdge

internal fun nodeToMap(node: Node): Map<String, Any?> = when (node) {
    is CallSiteNode -> mapOf(
        "type" to "CallSiteNode",
        "id" to node.id.value,
        "caller" to node.caller.signature,
        "callee" to node.callee.signature,
        "label" to "${node.callee.declaringClass.className.substringAfterLast('.')}.${node.callee.name}",
    )
    is IntConstant -> mapOf(
        "type" to "IntConstant",
        "id" to node.id.value,
        "value" to node.value,
        "label" to node.value.toString(),
    )
    is StringConstant -> mapOf(
        "type" to "StringConstant",
        "id" to node.id.value,
        "value" to node.value,
        "label" to "\"${node.value}\"",
    )
    is LongConstant -> mapOf(
        "type" to "LongConstant",
        "id" to node.id.value,
        "value" to node.value,
        "label" to "${node.value}L",
    )
    is FloatConstant -> mapOf(
        "type" to "FloatConstant",
        "id" to node.id.value,
        "value" to node.value,
        "label" to "${node.value}f",
    )
    is DoubleConstant -> mapOf(
        "type" to "DoubleConstant",
        "id" to node.id.value,
        "value" to node.value,
        "label" to "${node.value}d",
    )
    is BooleanConstant -> mapOf(
        "type" to "BooleanConstant",
        "id" to node.id.value,
        "value" to node.value,
        "label" to node.value.toString(),
    )
    is NullConstant -> mapOf(
        "type" to "NullConstant",
        "id" to node.id.value,
        "label" to "null",
    )
    is EnumConstant -> mapOf(
        "type" to "EnumConstant",
        "id" to node.id.value,
        "enumType" to node.enumType.className,
        "enumName" to node.enumName,
        "label" to "${node.enumType.className.substringAfterLast('.')}.${node.enumName}",
    )
    is ClassConstant -> mapOf(
        "type" to "ClassConstant",
        "id" to node.id.value,
        "value" to node.value,
        "label" to "${node.typeName.substringAfterLast('.')}.class",
    )
    is LocalVariable -> mapOf(
        "type" to "LocalVariable",
        "id" to node.id.value,
        "name" to node.name,
        "varType" to node.type.className,
        "method" to node.method.signature,
        "label" to node.name,
    )
    is FieldNode -> mapOf(
        "type" to "FieldNode",
        "id" to node.id.value,
        "class" to node.descriptor.declaringClass.className,
        "name" to node.descriptor.name,
        "fieldType" to node.descriptor.type.className,
        "label" to "${node.descriptor.declaringClass.className.substringAfterLast('.')}.${node.descriptor.name}",
    )
    is ParameterNode -> mapOf(
        "type" to "ParameterNode",
        "id" to node.id.value,
        "index" to node.index,
        "paramType" to node.type.className,
        "method" to node.method.signature,
        "label" to "param#${node.index}",
    )
    is ReturnNode -> mapOf(
        "type" to "ReturnNode",
        "id" to node.id.value,
        "method" to node.method.signature,
        "label" to "return",
    )
    is ResourceFileNode -> mapOf(
        "type" to "ResourceFileNode",
        "id" to node.id.value,
        "path" to node.path,
        "source" to node.source,
        "format" to node.format,
        "profile" to node.profile,
        "label" to node.path,
    )
    is ResourceValueNode -> mapOf(
        "type" to "ResourceValueNode",
        "id" to node.id.value,
        "path" to node.path,
        "key" to node.key,
        "value" to node.value,
        "format" to node.format,
        "profile" to node.profile,
        "label" to "${node.key}=${node.value}",
    )
    is AnnotationNode -> mutableMapOf<String, Any?>(
        "type" to "AnnotationNode",
        "id" to node.id.value,
        "name" to node.name,
        "class" to node.className,
        "member" to node.memberName,
        "label" to "@${node.name.substringAfterLast('.')}",
    ).also { it.putAll(node.values) }
}

internal fun edgeToMap(edge: Edge): Map<String, Any?> = when (edge) {
    is DataFlowEdge -> mapOf(
        "from" to edge.from.value,
        "to" to edge.to.value,
        "type" to "DataFlow",
        "kind" to edge.kind.name,
    )
    is CallEdge -> mapOf(
        "from" to edge.from.value,
        "to" to edge.to.value,
        "type" to "Call",
        "virtual" to edge.isVirtual,
        "dynamic" to edge.isDynamic,
    )
    is TypeEdge -> mapOf(
        "from" to edge.from.value,
        "to" to edge.to.value,
        "type" to "Type",
        "kind" to edge.kind.name,
    )
    is ControlFlowEdge -> mapOf(
        "from" to edge.from.value,
        "to" to edge.to.value,
        "type" to "ControlFlow",
        "kind" to edge.kind.name,
    )
    is ResourceEdge -> mapOf(
        "from" to edge.from.value,
        "to" to edge.to.value,
        "type" to "Resource",
        "kind" to edge.kind.name,
    )
}
