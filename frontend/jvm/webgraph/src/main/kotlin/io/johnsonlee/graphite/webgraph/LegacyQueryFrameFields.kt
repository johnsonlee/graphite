// Generated from schema/legacy-nodes.json by schema/generate_legacy_nodes.py.
@file:Suppress("MagicNumber") // Legacy field widths in bytes or string IDs.

package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.LegacyNodeTags
import io.johnsonlee.graphite.core.LegacyValueTags

@Suppress("CyclomaticComplexMethod", "LongMethod") // The complete legacy node catalogue.
internal fun LegacyQueryFrame.checkNodeFields(tag: Int) {
    when (tag) {
        LegacyNodeTags.TAG_INT_CONSTANT -> skip(4)
        LegacyNodeTags.TAG_STRING_CONSTANT -> stringId()
        LegacyNodeTags.TAG_LONG_CONSTANT -> skip(8)
        LegacyNodeTags.TAG_FLOAT_CONSTANT -> skip(4)
        LegacyNodeTags.TAG_DOUBLE_CONSTANT -> skip(8)
        LegacyNodeTags.TAG_BOOLEAN_CONSTANT -> skip(1)
        LegacyNodeTags.TAG_NULL_CONSTANT -> Unit
        LegacyNodeTags.TAG_ENUM_CONSTANT -> {
            stringId()
            stringId()
            enumValues()
        }
        LegacyNodeTags.TAG_LOCAL_VARIABLE -> {
            stringId()
            stringId()
            method()
        }
        LegacyNodeTags.TAG_FIELD_NODE -> {
            stringIds(3)
            skip(1)
        }
        LegacyNodeTags.TAG_PARAMETER_NODE -> {
            skip(4)
            stringId()
            method()
        }
        LegacyNodeTags.TAG_RETURN_NODE -> {
            method()
            optionalString()
        }
        LegacyNodeTags.TAG_CALL_SITE_NODE -> {
            method()
            method()
            skip(4)
            optionalNodeId()
            nodeIds()
        }
        LegacyNodeTags.TAG_ANNOTATION_NODE -> {
            stringId()
            stringId()
            stringId()
            annotationValues()
        }
        LegacyNodeTags.TAG_RESOURCE_VALUE_NODE -> {
            stringId()
            stringId()
            value()
            stringId()
            optionalString()
        }
        LegacyNodeTags.TAG_RESOURCE_FILE_NODE -> {
            stringId()
            stringId()
            stringId()
            optionalString()
        }
        LegacyNodeTags.TAG_CLASS_CONSTANT -> stringId()
        else -> unsupportedNode(tag)
    }
}

@Suppress("CyclomaticComplexMethod") // The complete legacy value catalogue.
internal fun LegacyQueryFrame.checkValueFields(tag: Int): Int =
    when (tag) {
        LegacyValueTags.VAL_INT -> {
            skip(4)
            0
        }
        LegacyValueTags.VAL_LONG -> {
            skip(8)
            0
        }
        LegacyValueTags.VAL_STRING -> {
            stringId()
            0
        }
        LegacyValueTags.VAL_FLOAT -> {
            skip(4)
            0
        }
        LegacyValueTags.VAL_DOUBLE -> {
            skip(8)
            0
        }
        LegacyValueTags.VAL_BOOLEAN -> {
            skip(1)
            0
        }
        LegacyValueTags.VAL_NULL -> 0
        LegacyValueTags.VAL_ENUM_REF -> {
            stringIds(2)
            0
        }
        LegacyValueTags.VAL_LIST -> listSize()
        else -> {
            stringId() // Historical reader fallback.
            0
        }
    }
