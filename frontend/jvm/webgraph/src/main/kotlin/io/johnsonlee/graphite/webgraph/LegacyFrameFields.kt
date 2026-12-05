// Generated from schema/legacy-nodes.json by schema/generate_legacy_nodes.py.
@file:Suppress("MagicNumber") // Legacy field widths in bytes or string IDs.

package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.LegacyNodeTags

@Suppress("CyclomaticComplexMethod", "LongMethod") // The complete legacy node catalogue.
internal fun LegacyFrameReader.checkFields(tag: Int) {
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
            values(0)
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
            skip(4)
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
            value(0)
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
        else -> error("Unknown legacy node tag $tag")
    }
}
