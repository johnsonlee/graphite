// Generated from schema/legacy-nodes.json by schema/generate_legacy_nodes.py.
package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.ClassConstant
import io.johnsonlee.graphite.core.EnumConstant
import io.johnsonlee.graphite.core.FieldNode
import io.johnsonlee.graphite.core.LocalVariable
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.ParameterNode
import io.johnsonlee.graphite.core.ResourceFileNode
import io.johnsonlee.graphite.core.StringConstant
import java.nio.ByteBuffer

internal const val CALLER_CLASS_PROPERTY = "caller_class"
internal const val CALLER_CLASS_PROPERTY_INDEX = 0
internal const val CALLER_NAME_PROPERTY = "caller_name"
internal const val CALLER_NAME_PROPERTY_INDEX = 1
internal const val CALLEE_CLASS_PROPERTY = "callee_class"
internal const val CALLEE_CLASS_PROPERTY_INDEX = 2
internal const val CALLEE_NAME_PROPERTY = "callee_name"
internal const val CALLEE_NAME_PROPERTY_INDEX = 3
internal const val CALL_SITE_STRING_PROPERTY_COUNT = 4

internal fun callSiteStringPropertyIndex(property: String): Int = when (property) {
    CALLER_CLASS_PROPERTY -> CALLER_CLASS_PROPERTY_INDEX
    CALLER_NAME_PROPERTY -> CALLER_NAME_PROPERTY_INDEX
    CALLEE_CLASS_PROPERTY -> CALLEE_CLASS_PROPERTY_INDEX
    CALLEE_NAME_PROPERTY -> CALLEE_NAME_PROPERTY_INDEX
    else -> -1
}

internal fun supportsRawStringProperty(type: Class<out Node>, property: String): Boolean =
    if (type == CallSiteNode::class.java) callSiteStringPropertyIndex(property) >= 0
    else rawFixedStringOffset(type, property) != null

@Suppress("CyclomaticComplexMethod") // Each indexed (node kind, property) addresses one field.
internal fun rawFixedStringOffset(type: Class<out Node>, property: String): Int? =
    when (type) {
        StringConstant::class.java -> if (property == "value") 0 else null
        EnumConstant::class.java -> when (property) {
            "enum_type" -> 0
            "name" -> 1
            else -> null
        }
        LocalVariable::class.java -> when (property) {
            "name" -> 0
            "type" -> 1
            else -> null
        }
        FieldNode::class.java -> when (property) {
            "class" -> 0
            "name" -> 1
            "type" -> 2
            else -> null
        }
        ParameterNode::class.java -> if (property == "type") 1 else null
        ResourceFileNode::class.java -> when (property) {
            "path" -> 0
            "source" -> 1
            "format" -> 2
            else -> null
        }
        ClassConstant::class.java -> if (property == "value") 0 else null
        else -> null
    }

internal fun rawCallSiteStringId(data: ByteBuffer, caller: Int, callee: Int, property: String): Int? =
    when (property) {
        CALLER_CLASS_PROPERTY -> data.getInt(caller)
        CALLER_NAME_PROPERTY -> data.getInt(caller + Int.SIZE_BYTES)
        CALLEE_CLASS_PROPERTY -> data.getInt(callee)
        CALLEE_NAME_PROPERTY -> data.getInt(callee + Int.SIZE_BYTES)
        else -> null
    }
