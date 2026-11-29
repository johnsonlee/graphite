// Generated from schema/legacy-nodes.json by schema/generate_legacy_nodes.py.
package io.johnsonlee.graphite.core

/** Numeric tags shared by the legacy mmap builder, persisted records and type indexes. */
object LegacyNodeTags {
    const val TAG_INT_CONSTANT = 0
    const val TAG_STRING_CONSTANT = 1
    const val TAG_LONG_CONSTANT = 2
    const val TAG_FLOAT_CONSTANT = 3
    const val TAG_DOUBLE_CONSTANT = 4
    const val TAG_BOOLEAN_CONSTANT = 5
    const val TAG_NULL_CONSTANT = 6
    const val TAG_ENUM_CONSTANT = 7
    const val TAG_LOCAL_VARIABLE = 8
    const val TAG_FIELD_NODE = 9
    const val TAG_PARAMETER_NODE = 10
    const val TAG_RETURN_NODE = 11
    const val TAG_CALL_SITE_NODE = 12
    const val TAG_ANNOTATION_NODE = 13
    const val TAG_RESOURCE_VALUE_NODE = 14
    const val TAG_RESOURCE_FILE_NODE = 15
    const val TAG_CLASS_CONSTANT = 16
    const val COUNT = 17

    private val classes: Array<Class<out Node>> = arrayOf(
        IntConstant::class.java,
        StringConstant::class.java,
        LongConstant::class.java,
        FloatConstant::class.java,
        DoubleConstant::class.java,
        BooleanConstant::class.java,
        NullConstant::class.java,
        EnumConstant::class.java,
        LocalVariable::class.java,
        FieldNode::class.java,
        ParameterNode::class.java,
        ReturnNode::class.java,
        CallSiteNode::class.java,
        AnnotationNode::class.java,
        ResourceValueNode::class.java,
        ResourceFileNode::class.java,
        ClassConstant::class.java
    )

    fun classForTag(tag: Int): Class<out Node>? = classes.getOrNull(tag)

    /** The legacy literal-constant group, independent of Kotlin's ConstantNode interface. */
    fun isConstant(tag: Int): Boolean = when (tag) {
        TAG_INT_CONSTANT,
        TAG_STRING_CONSTANT,
        TAG_LONG_CONSTANT,
        TAG_FLOAT_CONSTANT,
        TAG_DOUBLE_CONSTANT,
        TAG_BOOLEAN_CONSTANT,
        TAG_NULL_CONSTANT,
        TAG_ENUM_CONSTANT,
        TAG_CLASS_CONSTANT -> true
        else -> false
    }
}
