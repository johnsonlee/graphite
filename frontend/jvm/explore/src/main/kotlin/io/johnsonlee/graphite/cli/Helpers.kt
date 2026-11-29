package io.johnsonlee.graphite.cli

import io.johnsonlee.graphite.core.AnnotationNode
import io.johnsonlee.graphite.core.BooleanConstant
import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.ClassConstant
import io.johnsonlee.graphite.core.ConstantNode
import io.johnsonlee.graphite.core.DoubleConstant
import io.johnsonlee.graphite.core.EnumConstant
import io.johnsonlee.graphite.core.FieldNode
import io.johnsonlee.graphite.core.FloatConstant
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.LocalVariable
import io.johnsonlee.graphite.core.LongConstant
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.NullConstant
import io.johnsonlee.graphite.core.ParameterNode
import io.johnsonlee.graphite.core.ResourceFileNode
import io.johnsonlee.graphite.core.ResourceValueNode
import io.johnsonlee.graphite.core.ReturnNode
import io.johnsonlee.graphite.core.StringConstant
import io.johnsonlee.graphite.cypher.DeclaredTypeProperties
import io.johnsonlee.graphite.graph.Graph

internal fun formatNode(node: Node): String =
    when (node) {
        is CallSiteNode ->
            "CallSite[${node.id}] ${node.caller.declaringClass.simpleName}.${node.caller.name} -> " +
                "${node.callee.declaringClass.simpleName}.${node.callee.name}"
        is IntConstant, is LongConstant, is FloatConstant, is DoubleConstant, is BooleanConstant ->
            "${node.javaClass.simpleName}[${node.id}] = ${(node as ConstantNode).value}"
        is StringConstant -> "StringConstant[${node.id}] = \"${node.value}\""
        is EnumConstant -> "EnumConstant[${node.id}] = ${node.enumType.simpleName}.${node.enumName}"
        is NullConstant -> "NullConstant[${node.id}]"
        is ClassConstant -> "ClassConstant[${node.id}] = ${node.typeName}.class"
        is ResourceFileNode -> "ResourceFile[${node.id}] ${node.path} (${node.source})"
        is ResourceValueNode -> "ResourceValue[${node.id}] ${node.path}#${node.key} = ${node.value}"
        is FieldNode ->
            "Field[${node.id}] ${node.descriptor.declaringClass.simpleName}.${node.descriptor.name}: ${node.descriptor.type.simpleName}"
        is ParameterNode -> "Parameter[${node.id}] ${node.method.name}#${node.index}: ${node.type.simpleName}"
        is ReturnNode -> "Return[${node.id}] ${node.method.name}"
        is LocalVariable -> "Local[${node.id}] ${node.name}: ${node.type.simpleName}"
        is AnnotationNode ->
            "Annotation[${node.id}] @${node.name.substringAfterLast('.')} on " +
                "${node.className.substringAfterLast('.')}.${node.memberName}"
    }

internal fun nodeToMap(node: Node, graph: Graph?): Map<String, Any?> {
    val properties = nodeToMap(node)
    val declared = DeclaredTypeProperties.nodeProperties(node, graph)
    return if (declared.isEmpty()) properties else properties + declared
}
