package io.johnsonlee.graphite.cypher

import io.johnsonlee.graphite.core.AnnotationNode
import io.johnsonlee.graphite.core.BooleanConstant
import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.ClassConstant
import io.johnsonlee.graphite.core.ConstantNode
import io.johnsonlee.graphite.core.DoubleConstant
import io.johnsonlee.graphite.core.EnumConstant
import io.johnsonlee.graphite.core.FieldDescriptor
import io.johnsonlee.graphite.core.FieldNode
import io.johnsonlee.graphite.core.FloatConstant
import io.johnsonlee.graphite.core.IntConstant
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
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

/**
 * What a query sees of every node kind, written out by hand from the behaviour of this engine before its projection was generated
 * (`backend/storage/schema/projection.txt`): labels, the names a pattern may use, every property read by name, `properties(n)` and the
 * map `RETURN n` shows, in order. The generated mapping is held to these; nothing here is derived from the schema or the generator.
 */
class NodeProjectionContractTest {
    private val id = NodeId(40)
    private val owner = TypeDescriptor("sample.Owner")
    private val run = MethodDescriptor(owner, "run", listOf(TypeDescriptor("int")), TypeDescriptor("java.lang.String"))
    private val helper = MethodDescriptor(owner, "helper", emptyList(), TypeDescriptor("void"))

    private class Expected(
        val node: Node,
        val type: String,
        val labels: List<String>,
        /** `properties(n)`, in order. */
        val properties: List<Pair<String, Any?>>,
        /** The keys `RETURN n` shows after `id` and `type`, in order. */
        val shown: List<String>,
        /** Reads by name that the map does not list. */
        val unlisted: List<Pair<String, Any?>> = emptyList()
    )

    private fun constant(node: ConstantNode, value: Any?) =
        Expected(
            node, node.javaClass.simpleName, listOf(node.javaClass.simpleName, "Constant"), listOf("id" to 40, "value" to value),
            listOf("value"))

    private val callSiteKeys =
        listOf("callee_class", "callee_name", "caller_class", "caller_name", "line", "ordinal")

    private val expectations =
        listOf(
            Expected(
                CallSiteNode(id, run, helper, 17, null, listOf(NodeId(3)), -2, NodeId(9)),
                "CallSiteNode",
                listOf("CallSiteNode"),
                listOf(
                    "id" to 40, "callee_class" to "sample.Owner", "callee_name" to "helper", "callee_signature" to "sample.Owner.helper()",
                    "callee_descriptor" to "()V", "caller_class" to "sample.Owner", "caller_name" to "run",
                    "caller_signature" to "sample.Owner.run(int)", "caller_descriptor" to "(I)Ljava/lang/String;", "line" to 17,
                    "ordinal" to -2),
                callSiteKeys),
            Expected(
                CallSiteNode(id, run, helper, null, NodeId(2), emptyList()),
                "CallSiteNode",
                listOf("CallSiteNode"),
                listOf(
                    "id" to 40, "callee_class" to "sample.Owner", "callee_name" to "helper", "callee_signature" to "sample.Owner.helper()",
                    "callee_descriptor" to "()V", "caller_class" to "sample.Owner", "caller_name" to "run",
                    "caller_signature" to "sample.Owner.run(int)", "caller_descriptor" to "(I)Ljava/lang/String;", "line" to null,
                    "ordinal" to null),
                callSiteKeys),
            constant(IntConstant(id, -42), -42),
            constant(StringConstant(id, "hello"), "hello"),
            constant(LongConstant(id, 1L shl 40), 1L shl 40),
            constant(FloatConstant(id, 1.5f), 1.5f),
            constant(DoubleConstant(id, -2.25), -2.25),
            constant(BooleanConstant(id, true), true),
            constant(NullConstant(id), null),
            constant(ClassConstant(id, "Lsample/Owner;"), "Lsample/Owner;"),
            Expected(
                EnumConstant(id, TypeDescriptor("sample.Color"), "RED", listOf(9, false)),
                "EnumConstant",
                listOf("EnumConstant", "Constant"),
                listOf("id" to 40, "value" to 9, "name" to "RED", "enum_type" to "sample.Color"),
                listOf("enum_type", "name", "value")),
            Expected(
                EnumConstant(id, TypeDescriptor("sample.Color"), "RED", emptyList()),
                "EnumConstant",
                listOf("EnumConstant", "Constant"),
                listOf("id" to 40, "value" to null, "name" to "RED", "enum_type" to "sample.Color"),
                listOf("enum_type", "name", "value")),
            Expected(
                LocalVariable(id, "tmp", TypeDescriptor("int"), run),
                "LocalVariable",
                listOf("LocalVariable"),
                listOf("id" to 40, "name" to "tmp", "type" to "int", "method" to "sample.Owner.run(int)"),
                listOf("name", "type")),
            Expected(
                FieldNode(id, FieldDescriptor(owner, "count", TypeDescriptor("int")), true),
                "FieldNode",
                listOf("FieldNode"),
                listOf("id" to 40, "name" to "count", "type" to "int", "class" to "sample.Owner", "static" to true),
                listOf("name", "type", "class", "static")),
            Expected(
                ParameterNode(id, 0, TypeDescriptor("int"), run),
                "ParameterNode",
                listOf("ParameterNode"),
                listOf("id" to 40, "index" to 0, "type" to "int", "method" to "sample.Owner.run(int)"),
                listOf("index", "type", "method")),
            Expected(
                ReturnNode(id, run, TypeDescriptor("java.lang.String")),
                "ReturnNode",
                listOf("ReturnNode"),
                listOf("id" to 40, "method" to "sample.Owner.run(int)", "actual_type" to "java.lang.String"),
                listOf("method", "actual_type")),
            Expected(
                ReturnNode(id, run, null),
                "ReturnNode",
                listOf("ReturnNode"),
                listOf("id" to 40, "method" to "sample.Owner.run(int)", "actual_type" to null),
                listOf("method", "actual_type")),
            Expected(
                ResourceFileNode(id, "app.yml", "classpath", "yaml", null),
                "ResourceFileNode",
                listOf("ResourceFileNode", "ResourceFile"),
                listOf("id" to 40, "path" to "app.yml", "source" to "classpath", "format" to "yaml", "profile" to null),
                listOf("path", "source", "format", "profile")),
            Expected(
                ResourceValueNode(id, "app.yml", "mode", listOf(null, 7L), "yaml", "dev"),
                "ResourceValueNode",
                listOf("ResourceValueNode", "ResourceValue", "Resource"),
                listOf(
                    "id" to 40, "path" to "app.yml", "key" to "mode", "value" to listOf(null, 7L), "format" to "yaml", "profile" to "dev"),
                listOf("path", "key", "value", "format", "profile")),
            Expected(
                AnnotationNode(id, "sample.Tag", "sample.Owner", "run", linkedMapOf("level" to 7, "label" to null)),
                "AnnotationNode",
                listOf("AnnotationNode", "Annotation"),
                listOf("id" to 40, "name" to "sample.Tag", "class" to "sample.Owner", "member" to "run", "level" to 7, "label" to null),
                listOf("name", "class", "member", "level", "label"),
                listOf("values" to "{level=7, label=null}")))

    @Test
    fun `every kind answers the properties, labels and maps it always did`() {
        for (expected in expectations) {
            val node = expected.node
            assertEquals(expected.properties, NodePropertyAccessor.getAllProperties(node).toList(), "properties of $node")
            assertEquals(expected.properties.map { it.first }, NodePropertyAccessor.getPropertyNames(node), "keys of $node")
            for ((name, value) in expected.properties + expected.unlisted) {
                assertEquals(value, NodePropertyAccessor.getProperty(node, name), "$name of $node")
            }
            assertEquals(expected.type, NodePropertyAccessor.nodeTypeName(node))
            assertNull(NodePropertyAccessor.getProperty(node, "no_such_property"), "$node")
            // `type` is the kind's own property where it has one, the model's class name otherwise.
            if (expected.properties.none { it.first == "type" }) {
                assertEquals(expected.type, NodePropertyAccessor.getProperty(node, "type"), "$node")
            }
            val shown = linkedMapOf<String, Any?>()
            putDisplayProperties(node, shown)
            val byName = expected.properties.toMap()
            assertEquals(expected.shown.map { it to byName[it] }, shown.toList(), "shown map of $node")
            assertEquals(expected.labels, nodeLabelDescriptors.single { it.type == node.javaClass }.labels, "labels of $node")
        }
        assertEquals(nodeLabelDescriptors.map { it.type }.toSet(), expectations.map { it.node.javaClass }.toSet(), "every kind is covered")
    }

    @Test
    fun `the kinds are listed in the order they always were`() {
        assertEquals(
            listOf(
                "CallSiteNode", "IntConstant", "StringConstant", "LongConstant", "FloatConstant", "DoubleConstant", "BooleanConstant",
                "NullConstant", "EnumConstant", "ClassConstant", "LocalVariable", "FieldNode", "ParameterNode", "ReturnNode",
                "ResourceFileNode", "ResourceValueNode", "AnnotationNode"),
            nodeLabelDescriptors.map { it.type.simpleName })
    }

    @Test
    fun `an annotation value named like a property loses the read and wins the map`() {
        val values = linkedMapOf<String, Any?>("name" to 1, "class" to 2, "values" to 3, "caller_signature" to 4, "method" to 5)
        val node = AnnotationNode(id, "sample.Tag", "sample.Owner", "run", values)
        // Read by name, the annotation's own property answers; a value of another name is found.
        assertEquals("sample.Tag", NodePropertyAccessor.getProperty(node, "name"))
        assertEquals("sample.Owner", NodePropertyAccessor.getProperty(node, "class"))
        assertEquals("{name=1, class=2, values=3, caller_signature=4, method=5}", NodePropertyAccessor.getProperty(node, "values"))
        assertEquals(5, NodePropertyAccessor.getProperty(node, "method"))
        // In the maps the value of the same name replaces the property, in the property's place.
        val all = listOf("id" to 40, "name" to 1, "class" to 2, "member" to "run", "values" to 3, "caller_signature" to 4, "method" to 5)
        assertEquals(all, NodePropertyAccessor.getAllProperties(node).toList())
        val shown = linkedMapOf<String, Any?>()
        putDisplayProperties(node, shown)
        assertEquals(all.drop(1), shown.toList())
    }

    @Test
    fun `every pattern name selects the class it always did`() {
        val names =
            mapOf(
                "CallSiteNode" to CallSiteNode::class.java, "CallSite" to CallSiteNode::class.java,
                "IntConstant" to IntConstant::class.java, "StringConstant" to StringConstant::class.java,
                "LongConstant" to LongConstant::class.java, "FloatConstant" to FloatConstant::class.java,
                "DoubleConstant" to DoubleConstant::class.java, "BooleanConstant" to BooleanConstant::class.java,
                "NullConstant" to NullConstant::class.java, "EnumConstant" to EnumConstant::class.java,
                "ClassConstant" to ClassConstant::class.java, "Constant" to ConstantNode::class.java,
                "ConstantNode" to ConstantNode::class.java, "FieldNode" to FieldNode::class.java, "Field" to FieldNode::class.java,
                "ParameterNode" to ParameterNode::class.java, "Parameter" to ParameterNode::class.java,
                "ReturnNode" to ReturnNode::class.java, "Return" to ReturnNode::class.java,
                "ResourceFileNode" to ResourceFileNode::class.java, "ResourceFile" to ResourceFileNode::class.java,
                "ResourceValueNode" to ResourceValueNode::class.java, "ResourceValue" to ResourceValueNode::class.java,
                "Resource" to ResourceValueNode::class.java, "LocalVariable" to LocalVariable::class.java,
                "Local" to LocalVariable::class.java, "AnnotationNode" to AnnotationNode::class.java,
                "Annotation" to AnnotationNode::class.java, "Node" to Node::class.java)
        for ((name, type) in names) {
            assertEquals(type, NodePropertyAccessor.resolveNodeLabelOrNull(name), name)
            assertEquals(type, NodePropertyAccessor.resolveNodeLabelOrNull(name.uppercase()), name)
        }
        assertEquals(names.keys.map { it.lowercase() }.toSet(), NODE_TYPES_BY_PATTERN_NAME.keys)
        for (unknown in listOf("Method", "Constants", "Value", "")) {
            assertNull(NodePropertyAccessor.resolveNodeLabelOrNull(unknown), unknown)
        }
    }
}
