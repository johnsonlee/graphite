// Generated from schema/legacy-public-nodes.json and schema/legacy-nodes.json.
@file:Suppress("CyclomaticComplexMethod", "LongMethod", "StringLiteralDuplication") // Exhaustive static projections.

package io.johnsonlee.graphite.cypher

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

internal const val PUBLIC_SCALAR_ID = "id"
internal const val PUBLIC_TYPE_FALLBACK = "type"
internal const val GRAPH_ID_PROPERTY = "graphId"
internal const val ELEMENT_ID_PROPERTY = "elementId"
internal const val QUALIFIED_ID_PROPERTY = "qualifiedId"
internal const val GENERIC_TYPE_PROPERTY = "generic_type"
internal const val TYPE_INFO_PROPERTY = "type_info"

internal fun supportsDeclaredNodeProperties(node: Node): Boolean = node is FieldNode || node is ParameterNode || node is ReturnNode

internal fun supportsDeclaredNodeProperties(type: Class<out Node>): Boolean = when (type) {
    FieldNode::class.java, ParameterNode::class.java, ReturnNode::class.java -> true
    else -> false
}

// False proves fixed-key absence without decoding a node's values.
internal fun propertyMayExist(type: Class<out Node>, key: String, crossGraph: Boolean): Boolean = when {
    key == "id" || key == "type" -> true
    crossGraph && when (key) {
        "graphId",
        "elementId",
        "qualifiedId" -> true
        else -> false
    } -> true
    else -> when (type) {
        CallSiteNode::class.java -> when (key) {
            "callee_class",
            "callee_name",
            "callee_signature",
            "callee_descriptor",
            "caller_class",
            "caller_name",
            "caller_signature",
            "caller_descriptor",
            "line",
            "ordinal" -> true
            else -> false
        }
        IntConstant::class.java -> when (key) {
            "value" -> true
            else -> false
        }
        StringConstant::class.java -> when (key) {
            "value" -> true
            else -> false
        }
        LongConstant::class.java -> when (key) {
            "value" -> true
            else -> false
        }
        FloatConstant::class.java -> when (key) {
            "value" -> true
            else -> false
        }
        DoubleConstant::class.java -> when (key) {
            "value" -> true
            else -> false
        }
        BooleanConstant::class.java -> when (key) {
            "value" -> true
            else -> false
        }
        NullConstant::class.java -> when (key) {
            "value" -> true
            else -> false
        }
        EnumConstant::class.java -> when (key) {
            "value",
            "name",
            "enum_type" -> true
            else -> false
        }
        ClassConstant::class.java -> when (key) {
            "value" -> true
            else -> false
        }
        LocalVariable::class.java -> when (key) {
            "name",
            "method" -> true
            else -> false
        }
        FieldNode::class.java -> when (key) {
            "name",
            "class",
            "static",
            "generic_type",
            "type_info" -> true
            else -> false
        }
        ParameterNode::class.java -> when (key) {
            "index",
            "method",
            "generic_type",
            "type_info" -> true
            else -> false
        }
        ReturnNode::class.java -> when (key) {
            "method",
            "actual_type",
            "generic_type",
            "type_info" -> true
            else -> false
        }
        ResourceFileNode::class.java -> when (key) {
            "path",
            "source",
            "format",
            "profile" -> true
            else -> false
        }
        ResourceValueNode::class.java -> when (key) {
            "path",
            "key",
            "value",
            "format",
            "profile" -> true
            else -> false
        }
        AnnotationNode::class.java -> true
        else -> true
    }
}

// Ordered erased keys are schema metadata; only Annotation contributes dynamic keys.
internal fun publicNodePropertyNames(type: Class<out Node>): List<String>? = when (type) {
    CallSiteNode::class.java -> listOf(
        "id",
        "callee_class",
        "callee_name",
        "callee_signature",
        "callee_descriptor",
        "caller_class",
        "caller_name",
        "caller_signature",
        "caller_descriptor",
        "line",
        "ordinal",
    )
    IntConstant::class.java -> listOf(
        "id",
        "value",
    )
    StringConstant::class.java -> listOf(
        "id",
        "value",
    )
    LongConstant::class.java -> listOf(
        "id",
        "value",
    )
    FloatConstant::class.java -> listOf(
        "id",
        "value",
    )
    DoubleConstant::class.java -> listOf(
        "id",
        "value",
    )
    BooleanConstant::class.java -> listOf(
        "id",
        "value",
    )
    NullConstant::class.java -> listOf(
        "id",
        "value",
    )
    EnumConstant::class.java -> listOf(
        "id",
        "value",
        "name",
        "enum_type",
    )
    ClassConstant::class.java -> listOf(
        "id",
        "value",
    )
    LocalVariable::class.java -> listOf(
        "id",
        "name",
        "type",
        "method",
    )
    FieldNode::class.java -> listOf(
        "id",
        "name",
        "type",
        "class",
        "static",
    )
    ParameterNode::class.java -> listOf(
        "id",
        "index",
        "type",
        "method",
    )
    ReturnNode::class.java -> listOf(
        "id",
        "method",
        "actual_type",
    )
    ResourceFileNode::class.java -> listOf(
        "id",
        "path",
        "source",
        "format",
        "profile",
    )
    ResourceValueNode::class.java -> listOf(
        "id",
        "path",
        "key",
        "value",
        "format",
        "profile",
    )
    AnnotationNode::class.java -> listOf(
        "id",
        "name",
        "class",
        "member",
    )
    else -> null
}

internal val nodeLabelDescriptors = listOf(
    NodeLabelDescriptor(CallSiteNode::class.java, listOf("CallSiteNode")),
    NodeLabelDescriptor(IntConstant::class.java, listOf("IntConstant", "Constant")),
    NodeLabelDescriptor(StringConstant::class.java, listOf("StringConstant", "Constant")),
    NodeLabelDescriptor(LongConstant::class.java, listOf("LongConstant", "Constant")),
    NodeLabelDescriptor(FloatConstant::class.java, listOf("FloatConstant", "Constant")),
    NodeLabelDescriptor(DoubleConstant::class.java, listOf("DoubleConstant", "Constant")),
    NodeLabelDescriptor(BooleanConstant::class.java, listOf("BooleanConstant", "Constant")),
    NodeLabelDescriptor(NullConstant::class.java, listOf("NullConstant", "Constant")),
    NodeLabelDescriptor(EnumConstant::class.java, listOf("EnumConstant", "Constant")),
    NodeLabelDescriptor(ClassConstant::class.java, listOf("ClassConstant", "Constant")),
    NodeLabelDescriptor(LocalVariable::class.java, listOf("LocalVariable")),
    NodeLabelDescriptor(FieldNode::class.java, listOf("FieldNode")),
    NodeLabelDescriptor(ParameterNode::class.java, listOf("ParameterNode")),
    NodeLabelDescriptor(ReturnNode::class.java, listOf("ReturnNode")),
    NodeLabelDescriptor(ResourceFileNode::class.java, listOf("ResourceFileNode", "ResourceFile")),
    NodeLabelDescriptor(ResourceValueNode::class.java, listOf("ResourceValueNode", "ResourceValue", "Resource")),
    NodeLabelDescriptor(AnnotationNode::class.java, listOf("AnnotationNode", "Annotation")),
)

internal val publicNodeTypesByLabel = mapOf(
    "callsitenode" to CallSiteNode::class.java,
    "callsite" to CallSiteNode::class.java,
    "intconstant" to IntConstant::class.java,
    "stringconstant" to StringConstant::class.java,
    "longconstant" to LongConstant::class.java,
    "floatconstant" to FloatConstant::class.java,
    "doubleconstant" to DoubleConstant::class.java,
    "booleanconstant" to BooleanConstant::class.java,
    "nullconstant" to NullConstant::class.java,
    "enumconstant" to EnumConstant::class.java,
    "classconstant" to ClassConstant::class.java,
    "localvariable" to LocalVariable::class.java,
    "local" to LocalVariable::class.java,
    "fieldnode" to FieldNode::class.java,
    "field" to FieldNode::class.java,
    "parameternode" to ParameterNode::class.java,
    "parameter" to ParameterNode::class.java,
    "returnnode" to ReturnNode::class.java,
    "return" to ReturnNode::class.java,
    "resourcefilenode" to ResourceFileNode::class.java,
    "resourcefile" to ResourceFileNode::class.java,
    "resourcevaluenode" to ResourceValueNode::class.java,
    "resourcevalue" to ResourceValueNode::class.java,
    "resource" to ResourceValueNode::class.java,
    "annotationnode" to AnnotationNode::class.java,
    "annotation" to AnnotationNode::class.java,
    "constant" to ConstantNode::class.java,
    "constantnode" to ConstantNode::class.java,
    "node" to Node::class.java,
)

internal fun legacyNodeName(node: Node): String = when (node) {
    is CallSiteNode -> "CallSiteNode"
    is IntConstant -> "IntConstant"
    is StringConstant -> "StringConstant"
    is LongConstant -> "LongConstant"
    is FloatConstant -> "FloatConstant"
    is DoubleConstant -> "DoubleConstant"
    is BooleanConstant -> "BooleanConstant"
    is NullConstant -> "NullConstant"
    is EnumConstant -> "EnumConstant"
    is ClassConstant -> "ClassConstant"
    is LocalVariable -> "LocalVariable"
    is FieldNode -> "FieldNode"
    is ParameterNode -> "ParameterNode"
    is ReturnNode -> "ReturnNode"
    is ResourceFileNode -> "ResourceFileNode"
    is ResourceValueNode -> "ResourceValueNode"
    is AnnotationNode -> "AnnotationNode"
}

internal fun publicNodeProperty(node: Node, key: String): Any? = when (node) {
    is CallSiteNode -> when (key) {
        "callee_class" -> node.callee.declaringClass.className
        "callee_name" -> node.callee.name
        "callee_signature" -> node.callee.signature
        "callee_descriptor" -> node.callee.descriptor
        "caller_class" -> node.caller.declaringClass.className
        "caller_name" -> node.caller.name
        "caller_signature" -> node.caller.signature
        "caller_descriptor" -> node.caller.descriptor
        "line" -> node.lineNumber
        "ordinal" -> node.ordinal
        else -> null
    }
    is IntConstant -> when (key) {
        "value" -> node.value
        else -> null
    }
    is StringConstant -> when (key) {
        "value" -> node.value
        else -> null
    }
    is LongConstant -> when (key) {
        "value" -> node.value
        else -> null
    }
    is FloatConstant -> when (key) {
        "value" -> node.value
        else -> null
    }
    is DoubleConstant -> when (key) {
        "value" -> node.value
        else -> null
    }
    is BooleanConstant -> when (key) {
        "value" -> node.value
        else -> null
    }
    is NullConstant -> when (key) {
        "value" -> null
        else -> null
    }
    is EnumConstant -> when (key) {
        "value" -> node.constructorArgs.firstOrNull()
        "name" -> node.enumName
        "enum_type" -> node.enumType.className
        else -> null
    }
    is ClassConstant -> when (key) {
        "value" -> node.value
        else -> null
    }
    is LocalVariable -> when (key) {
        "name" -> node.name
        "type" -> node.type.className
        "method" -> node.method.signature
        else -> null
    }
    is FieldNode -> when (key) {
        "name" -> node.descriptor.name
        "type" -> node.descriptor.type.className
        "class" -> node.descriptor.declaringClass.className
        "static" -> node.isStatic
        else -> null
    }
    is ParameterNode -> when (key) {
        "index" -> node.index
        "type" -> node.type.className
        "method" -> node.method.signature
        else -> null
    }
    is ReturnNode -> when (key) {
        "method" -> node.method.signature
        "actual_type" -> node.actualType?.className
        else -> null
    }
    is ResourceFileNode -> when (key) {
        "path" -> node.path
        "source" -> node.source
        "format" -> node.format
        "profile" -> node.profile
        else -> null
    }
    is ResourceValueNode -> when (key) {
        "path" -> node.path
        "key" -> node.key
        "value" -> node.value
        "format" -> node.format
        "profile" -> node.profile
        else -> null
    }
    is AnnotationNode -> when (key) {
        "name" -> node.name
        "class" -> node.className
        "member" -> node.memberName
        "values" -> node.values.toString()
        else -> node.values[key]
    }
}

internal fun publicNodeProperties(node: Node): Map<String, Any?> = when (node) {
    is CallSiteNode -> mapOf(
        "id" to node.id.value,
        "callee_class" to node.callee.declaringClass.className,
        "callee_name" to node.callee.name,
        "callee_signature" to node.callee.signature,
        "callee_descriptor" to node.callee.descriptor,
        "caller_class" to node.caller.declaringClass.className,
        "caller_name" to node.caller.name,
        "caller_signature" to node.caller.signature,
        "caller_descriptor" to node.caller.descriptor,
        "line" to node.lineNumber,
        "ordinal" to node.ordinal,
    )
    is IntConstant -> mapOf(
        "id" to node.id.value,
        "value" to node.value,
    )
    is StringConstant -> mapOf(
        "id" to node.id.value,
        "value" to node.value,
    )
    is LongConstant -> mapOf(
        "id" to node.id.value,
        "value" to node.value,
    )
    is FloatConstant -> mapOf(
        "id" to node.id.value,
        "value" to node.value,
    )
    is DoubleConstant -> mapOf(
        "id" to node.id.value,
        "value" to node.value,
    )
    is BooleanConstant -> mapOf(
        "id" to node.id.value,
        "value" to node.value,
    )
    is NullConstant -> mapOf(
        "id" to node.id.value,
        "value" to null,
    )
    is EnumConstant -> mapOf(
        "id" to node.id.value,
        "value" to node.constructorArgs.firstOrNull(),
        "name" to node.enumName,
        "enum_type" to node.enumType.className,
    )
    is ClassConstant -> mapOf(
        "id" to node.id.value,
        "value" to node.value,
    )
    is LocalVariable -> mapOf(
        "id" to node.id.value,
        "name" to node.name,
        "type" to node.type.className,
        "method" to node.method.signature,
    )
    is FieldNode -> mapOf(
        "id" to node.id.value,
        "name" to node.descriptor.name,
        "type" to node.descriptor.type.className,
        "class" to node.descriptor.declaringClass.className,
        "static" to node.isStatic,
    )
    is ParameterNode -> mapOf(
        "id" to node.id.value,
        "index" to node.index,
        "type" to node.type.className,
        "method" to node.method.signature,
    )
    is ReturnNode -> mapOf(
        "id" to node.id.value,
        "method" to node.method.signature,
        "actual_type" to node.actualType?.className,
    )
    is ResourceFileNode -> mapOf(
        "id" to node.id.value,
        "path" to node.path,
        "source" to node.source,
        "format" to node.format,
        "profile" to node.profile,
    )
    is ResourceValueNode -> mapOf(
        "id" to node.id.value,
        "path" to node.path,
        "key" to node.key,
        "value" to node.value,
        "format" to node.format,
        "profile" to node.profile,
    )
    is AnnotationNode -> mutableMapOf<String, Any?>(
        "id" to node.id.value,
        "name" to node.name,
        "class" to node.className,
        "member" to node.memberName,
    ).also { it.putAll(node.values) }
}

internal fun displayNodeProperties(node: Node): Map<String, Any?> = when (node) {
    is CallSiteNode -> mapOf(
        "id" to node.id.value,
        "type" to "CallSiteNode",
        "callee_class" to node.callee.declaringClass.className,
        "callee_name" to node.callee.name,
        "caller_class" to node.caller.declaringClass.className,
        "caller_name" to node.caller.name,
        "line" to node.lineNumber,
        "ordinal" to node.ordinal,
    )
    is IntConstant -> mapOf(
        "id" to node.id.value,
        "type" to "IntConstant",
        "value" to node.value,
    )
    is StringConstant -> mapOf(
        "id" to node.id.value,
        "type" to "StringConstant",
        "value" to node.value,
    )
    is LongConstant -> mapOf(
        "id" to node.id.value,
        "type" to "LongConstant",
        "value" to node.value,
    )
    is FloatConstant -> mapOf(
        "id" to node.id.value,
        "type" to "FloatConstant",
        "value" to node.value,
    )
    is DoubleConstant -> mapOf(
        "id" to node.id.value,
        "type" to "DoubleConstant",
        "value" to node.value,
    )
    is BooleanConstant -> mapOf(
        "id" to node.id.value,
        "type" to "BooleanConstant",
        "value" to node.value,
    )
    is NullConstant -> mapOf(
        "id" to node.id.value,
        "type" to "NullConstant",
        "value" to null,
    )
    is EnumConstant -> mapOf(
        "id" to node.id.value,
        "type" to "EnumConstant",
        "enum_type" to node.enumType.className,
        "name" to node.enumName,
        "value" to node.constructorArgs.firstOrNull(),
    )
    is ClassConstant -> mapOf(
        "id" to node.id.value,
        "type" to "ClassConstant",
        "value" to node.value,
    )
    is LocalVariable -> mapOf(
        "id" to node.id.value,
        "type" to node.type.className,
        "name" to node.name,
    )
    is FieldNode -> mapOf(
        "id" to node.id.value,
        "type" to node.descriptor.type.className,
        "name" to node.descriptor.name,
        "class" to node.descriptor.declaringClass.className,
        "static" to node.isStatic,
    )
    is ParameterNode -> mapOf(
        "id" to node.id.value,
        "type" to node.type.className,
        "index" to node.index,
        "method" to node.method.signature,
    )
    is ReturnNode -> mapOf(
        "id" to node.id.value,
        "type" to "ReturnNode",
        "method" to node.method.signature,
        "actual_type" to node.actualType?.className,
    )
    is ResourceFileNode -> mapOf(
        "id" to node.id.value,
        "type" to "ResourceFileNode",
        "path" to node.path,
        "source" to node.source,
        "format" to node.format,
        "profile" to node.profile,
    )
    is ResourceValueNode -> mapOf(
        "id" to node.id.value,
        "type" to "ResourceValueNode",
        "path" to node.path,
        "key" to node.key,
        "value" to node.value,
        "format" to node.format,
        "profile" to node.profile,
    )
    is AnnotationNode -> mutableMapOf<String, Any?>(
        "id" to node.id.value,
        "type" to "AnnotationNode",
        "name" to node.name,
        "class" to node.className,
        "member" to node.memberName,
    ).also { it.putAll(node.values) }
}
