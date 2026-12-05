package io.johnsonlee.graphite.cypher

import io.johnsonlee.graphite.core.AnnotationNode
import io.johnsonlee.graphite.core.BooleanConstant
import io.johnsonlee.graphite.core.CallEdge
import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.ClassConstant
import io.johnsonlee.graphite.core.ConstantNode
import io.johnsonlee.graphite.core.ControlFlowEdge
import io.johnsonlee.graphite.core.DataFlowEdge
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
import io.johnsonlee.graphite.core.ResourceEdge
import io.johnsonlee.graphite.core.ResourceFileNode
import io.johnsonlee.graphite.core.ResourceValueNode
import io.johnsonlee.graphite.core.ReturnNode
import io.johnsonlee.graphite.core.StringConstant
import io.johnsonlee.graphite.core.TypeDescriptor
import io.johnsonlee.graphite.core.TypeEdge
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.graph.RelationshipEndpoint
import kotlin.test.assertFailsWith
import kotlin.test.assertEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue
import org.junit.Before
import org.junit.Test

class NodePropertyAccessorTest {

    private val type = TypeDescriptor("com.example.Service")
    private val intType = TypeDescriptor("int")
    private val stringType = TypeDescriptor("java.lang.String")
    private val method = MethodDescriptor(type, "process", listOf(intType), stringType)

    @Before
    fun setup() {
        NodeId.reset()
    }

    @Test
    fun `property and display maps preserve typed constants and null presence`() {
        val id = NodeId(42)
        val constants = listOf(
            FloatConstant(id, 1.25f) to 1.25f,
            DoubleConstant(id, 1.25) to 1.25,
            LongConstant(id, 17L) to 17L,
            ClassConstant(id, "[[I") to "[[I",
            StringConstant(id, "[[I") to "[[I",
            NullConstant(id) to null
        )
        for ((node, value) in constants) {
            val properties = NodePropertyAccessor.getAllProperties(node)
            assertEquals(listOf("id", "value"), properties.keys.toList())
            assertEquals(42, properties["id"])
            assertEquals(value, properties["value"])
            assertEquals(mapOf("id" to 42, "type" to node.javaClass.simpleName, "value" to value), displayNodeProperties(node))
            assertEquals(listOf(node.javaClass.simpleName, "Constant"), CypherFunctions.labels(node))
        }
    }

    @Test
    fun `annotation map and direct lookups retain reserved key and null semantics`() {
        val attrs = mapOf("id" to "attribute", "name" to "shadow", "type" to null, "caller_signature" to "visible")
        val node = AnnotationNode(NodeId(9), "sample.Marker", "sample.Owner", "run", attrs)
        assertEquals(9, NodePropertyAccessor.getProperty(node, "id"))
        assertEquals("sample.Marker", NodePropertyAccessor.getProperty(node, "name"))
        assertEquals("AnnotationNode", NodePropertyAccessor.getProperty(node, "type"))
        assertEquals(attrs.toString(), NodePropertyAccessor.getProperty(node, "values"))
        val properties = NodePropertyAccessor.getAllProperties(node)
        assertEquals("attribute", properties["id"])
        assertEquals("shadow", properties["name"])
        assertTrue("type" in properties && properties["type"] == null)
        assertEquals("visible", displayNodeProperties(node)["caller_signature"])
    }

    @Test
    fun `getProperty returns id for any node`() {
        val node = IntConstant(NodeId.next(), 42)
        assertEquals(node.id.value, NodePropertyAccessor.getProperty(node, "id"))
    }

    @Test
    fun `getProperty returns type name for nodes without type property`() {
        val node = IntConstant(NodeId.next(), 42)
        assertEquals("IntConstant", NodePropertyAccessor.getProperty(node, "type"))
    }

    @Test
    fun `getProperty returns specific type for nodes with type property`() {
        val node = FieldNode(NodeId.next(), FieldDescriptor(type, "f", intType), false)
        // FieldNode has a "type" property that returns the field's type
        assertEquals("int", NodePropertyAccessor.getProperty(node, "type"))
    }

    @Test
    fun `IntConstant properties`() {
        val node = IntConstant(NodeId.next(), 42)
        assertEquals(42, NodePropertyAccessor.getProperty(node, "value"))
        assertNull(NodePropertyAccessor.getProperty(node, "unknown"))
    }

    @Test
    fun `StringConstant properties`() {
        val node = StringConstant(NodeId.next(), "hello")
        assertEquals("hello", NodePropertyAccessor.getProperty(node, "value"))
        assertNull(NodePropertyAccessor.getProperty(node, "unknown"))
    }

    @Test
    fun `LongConstant properties`() {
        val node = LongConstant(NodeId.next(), 100L)
        assertEquals(100L, NodePropertyAccessor.getProperty(node, "value"))
        assertNull(NodePropertyAccessor.getProperty(node, "unknown"))
    }

    @Test
    fun `FloatConstant properties`() {
        val node = FloatConstant(NodeId.next(), 3.14f)
        assertEquals(3.14f, NodePropertyAccessor.getProperty(node, "value"))
        assertNull(NodePropertyAccessor.getProperty(node, "unknown"))
    }

    @Test
    fun `DoubleConstant properties`() {
        val node = DoubleConstant(NodeId.next(), 2.718)
        assertEquals(2.718, NodePropertyAccessor.getProperty(node, "value"))
        assertNull(NodePropertyAccessor.getProperty(node, "unknown"))
    }

    @Test
    fun `BooleanConstant properties`() {
        val node = BooleanConstant(NodeId.next(), true)
        assertEquals(true, NodePropertyAccessor.getProperty(node, "value"))
        assertNull(NodePropertyAccessor.getProperty(node, "unknown"))
    }

    @Test
    fun `NullConstant properties with unknown key`() {
        val node = NullConstant(NodeId.next())
        // NullConstant.value is always null
        assertNull(NodePropertyAccessor.getProperty(node, "value"))
        assertNull(NodePropertyAccessor.getProperty(node, "nonexistent"))
    }

    @Test
    fun `NullConstant returns null for any property`() {
        val node = NullConstant(NodeId.next())
        assertNull(NodePropertyAccessor.getProperty(node, "value"))
        assertNull(NodePropertyAccessor.getProperty(node, "unknown"))
    }

    @Test
    fun `EnumConstant properties`() {
        val enumType = TypeDescriptor("com.example.Status")
        val node = EnumConstant(NodeId.next(), enumType, "ACTIVE", listOf("active"))
        assertEquals("ACTIVE", NodePropertyAccessor.getProperty(node, "name"))
        assertEquals("com.example.Status", NodePropertyAccessor.getProperty(node, "enum_type"))
        assertEquals("active", NodePropertyAccessor.getProperty(node, "value"))
        assertNull(NodePropertyAccessor.getProperty(node, "unknown"))
    }

    @Test
    fun `CallSiteNode properties`() {
        val callee = MethodDescriptor(TypeDescriptor("com.example.Repo"), "save", listOf(stringType), TypeDescriptor("void"))
        val node = CallSiteNode(NodeId.next(), method, callee, 42, null, emptyList(), ordinal = 3)
        assertEquals("com.example.Repo", NodePropertyAccessor.getProperty(node, "callee_class"))
        assertEquals("save", NodePropertyAccessor.getProperty(node, "callee_name"))
        assertEquals("com.example.Service", NodePropertyAccessor.getProperty(node, "caller_class"))
        assertEquals("process", NodePropertyAccessor.getProperty(node, "caller_name"))
        assertEquals(42, NodePropertyAccessor.getProperty(node, "line"))
        assertEquals(3, NodePropertyAccessor.getProperty(node, "ordinal"))
        assertNull(NodePropertyAccessor.getProperty(node.copy(ordinal = null), "ordinal"))
        assertEquals(3, NodePropertyAccessor.getAllProperties(node)["ordinal"])
        assertNull(NodePropertyAccessor.getProperty(node, "unknown"))
    }

    @Test
    fun `FieldNode properties`() {
        val node = FieldNode(NodeId.next(), FieldDescriptor(type, "name", stringType), true)
        assertEquals("name", NodePropertyAccessor.getProperty(node, "name"))
        assertEquals("java.lang.String", NodePropertyAccessor.getProperty(node, "type"))
        assertEquals("com.example.Service", NodePropertyAccessor.getProperty(node, "class"))
        assertEquals(true, NodePropertyAccessor.getProperty(node, "static"))
        assertNull(NodePropertyAccessor.getProperty(node, "unknown"))
    }

    @Test
    fun `ParameterNode properties`() {
        val node = ParameterNode(NodeId.next(), 0, intType, method)
        assertEquals(0, NodePropertyAccessor.getProperty(node, "index"))
        assertEquals("int", NodePropertyAccessor.getProperty(node, "type"))
        assertTrue((NodePropertyAccessor.getProperty(node, "method") as String).contains("process"))
        assertNull(NodePropertyAccessor.getProperty(node, "unknown"))
    }

    @Test
    fun `ReturnNode properties`() {
        val node = ReturnNode(NodeId.next(), method, stringType)
        assertTrue((NodePropertyAccessor.getProperty(node, "method") as String).contains("process"))
        assertEquals("java.lang.String", NodePropertyAccessor.getProperty(node, "actual_type"))
        assertNull(NodePropertyAccessor.getProperty(node, "unknown"))
    }

    @Test
    fun `ReturnNode without actual type`() {
        val node = ReturnNode(NodeId.next(), method, null)
        assertNull(NodePropertyAccessor.getProperty(node, "actual_type"))
    }

    @Test
    fun `LocalVariable properties`() {
        val node = LocalVariable(NodeId.next(), "x", intType, method)
        assertEquals("x", NodePropertyAccessor.getProperty(node, "name"))
        assertEquals("int", NodePropertyAccessor.getProperty(node, "type"))
        assertTrue((NodePropertyAccessor.getProperty(node, "method") as String).contains("process"))
        assertNull(NodePropertyAccessor.getProperty(node, "unknown"))
    }

    @Test
    fun `AnnotationNode properties`() {
        val node =
            AnnotationNode(
                NodeId(100),
                "org.springframework.web.bind.annotation.GetMapping",
                "com.example.UserController",
                "getUser",
                mapOf("value" to "/api/users/{id}"))
        assertEquals("org.springframework.web.bind.annotation.GetMapping", NodePropertyAccessor.getProperty(node, "name"))
        assertEquals("com.example.UserController", NodePropertyAccessor.getProperty(node, "class"))
        assertEquals("getUser", NodePropertyAccessor.getProperty(node, "member"))
        assertEquals("/api/users/{id}", NodePropertyAccessor.getProperty(node, "value"))
        assertNull(NodePropertyAccessor.getProperty(node, "nonexistent"))
    }

    @Test
    fun `AnnotationNode values property returns map toString`() {
        val node =
            AnnotationNode(NodeId(101), "com.example.MyAnnotation", "com.example.Foo", "bar", mapOf("key1" to "val1", "key2" to "val2"))
        val valuesStr = NodePropertyAccessor.getProperty(node, "values") as String
        assertTrue(valuesStr.contains("key1"))
        assertTrue(valuesStr.contains("val1"))
    }

    @Test
    fun `AnnotationNode custom annotation value accessed via property name`() {
        val node =
            AnnotationNode(
                NodeId(102), "com.example.MyAnnotation", "com.example.Foo", "bar", mapOf("path" to "/api/test", "method" to "GET"))
        assertEquals("/api/test", NodePropertyAccessor.getProperty(node, "path"))
        assertEquals("GET", NodePropertyAccessor.getProperty(node, "method"))
    }

    @Test
    fun `AnnotationNode unknown property returns null from values map`() {
        val node = AnnotationNode(NodeId(103), "com.example.MyAnnotation", "com.example.Foo", "bar", mapOf("key" to "value"))
        assertNull(NodePropertyAccessor.getProperty(node, "nonexistent_key"))
    }

    @Test
    fun `nodeTypeName returns AnnotationNode for AnnotationNode`() {
        val node = AnnotationNode(NodeId(200), "com.example.Ann", "com.example.Cls", "m", emptyMap())
        assertEquals("AnnotationNode", NodePropertyAccessor.nodeTypeName(node))
    }

    @Test
    fun `getAllProperties for AnnotationNode includes base and annotation values`() {
        val node =
            AnnotationNode(
                NodeId(300),
                "org.springframework.web.bind.annotation.GetMapping",
                "com.example.UserController",
                "getUser",
                mapOf("value" to "/api/users/{id}", "produces" to "application/json"))
        val props = NodePropertyAccessor.getAllProperties(node)
        assertEquals(300, props["id"])
        assertEquals("org.springframework.web.bind.annotation.GetMapping", props["name"])
        assertEquals("com.example.UserController", props["class"])
        assertEquals("getUser", props["member"])
        assertEquals("/api/users/{id}", props["value"])
        assertEquals("application/json", props["produces"])
    }

    @Test
    fun `getAllProperties for AnnotationNode with empty values`() {
        val node = AnnotationNode(NodeId(301), "javax.persistence.Id", "com.example.User", "id", emptyMap())
        val props = NodePropertyAccessor.getAllProperties(node)
        assertEquals(301, props["id"])
        assertEquals("javax.persistence.Id", props["name"])
        assertEquals("com.example.User", props["class"])
        assertEquals("id", props["member"])
        // Only base properties, no annotation values
        assertEquals(4, props.size)
    }

    @Test
    fun `ResourceValueNode properties`() {
        val node = ResourceValueNode(NodeId(400), "application.yml", "server.port", 8080, "yaml")
        assertEquals("application.yml", NodePropertyAccessor.getProperty(node, "path"))
        assertEquals("server.port", NodePropertyAccessor.getProperty(node, "key"))
        assertEquals(8080, NodePropertyAccessor.getProperty(node, "value"))
        assertEquals("yaml", NodePropertyAccessor.getProperty(node, "format"))
        assertNull(NodePropertyAccessor.getProperty(node, "profile"))
    }

    @Test
    fun `ResourceFileNode properties`() {
        val node = ResourceFileNode(NodeId(399), "application.yml", "BOOT-INF/classes", "yaml", "prod")
        assertEquals("application.yml", NodePropertyAccessor.getProperty(node, "path"))
        assertEquals("BOOT-INF/classes", NodePropertyAccessor.getProperty(node, "source"))
        assertEquals("yaml", NodePropertyAccessor.getProperty(node, "format"))
        assertEquals("prod", NodePropertyAccessor.getProperty(node, "profile"))
    }

    @Test
    fun `getAllProperties for ResourceValueNode`() {
        val node = ResourceValueNode(NodeId(401), "config/application.properties", "feature.x.enabled", true, "properties", "dev")
        val props = NodePropertyAccessor.getAllProperties(node)
        assertEquals(401, props["id"])
        assertEquals("config/application.properties", props["path"])
        assertEquals("feature.x.enabled", props["key"])
        assertEquals(true, props["value"])
        assertEquals("properties", props["format"])
        assertEquals("dev", props["profile"])
    }

    @Test
    fun `getAllProperties for ResourceFileNode`() {
        val node = ResourceFileNode(NodeId(398), "config/application.properties", "nested.jar", "properties", "dev")
        val props = NodePropertyAccessor.getAllProperties(node)
        assertEquals(398, props["id"])
        assertEquals("config/application.properties", props["path"])
        assertEquals("nested.jar", props["source"])
        assertEquals("properties", props["format"])
        assertEquals("dev", props["profile"])
    }

    @Test
    fun `resolveNodeLabel maps standard names`() {
        assertEquals(CallSiteNode::class.java, NodePropertyAccessor.resolveNodeLabel("CallSiteNode"))
        assertEquals(CallSiteNode::class.java, NodePropertyAccessor.resolveNodeLabel("callsite"))
        assertEquals(IntConstant::class.java, NodePropertyAccessor.resolveNodeLabel("IntConstant"))
        assertEquals(StringConstant::class.java, NodePropertyAccessor.resolveNodeLabel("StringConstant"))
        assertEquals(LongConstant::class.java, NodePropertyAccessor.resolveNodeLabel("LongConstant"))
        assertEquals(FloatConstant::class.java, NodePropertyAccessor.resolveNodeLabel("FloatConstant"))
        assertEquals(DoubleConstant::class.java, NodePropertyAccessor.resolveNodeLabel("DoubleConstant"))
        assertEquals(BooleanConstant::class.java, NodePropertyAccessor.resolveNodeLabel("BooleanConstant"))
        assertEquals(NullConstant::class.java, NodePropertyAccessor.resolveNodeLabel("NullConstant"))
        assertEquals(EnumConstant::class.java, NodePropertyAccessor.resolveNodeLabel("EnumConstant"))
        assertEquals(ConstantNode::class.java, NodePropertyAccessor.resolveNodeLabel("Constant"))
        assertEquals(ConstantNode::class.java, NodePropertyAccessor.resolveNodeLabel("ConstantNode"))
        assertEquals(FieldNode::class.java, NodePropertyAccessor.resolveNodeLabel("FieldNode"))
        assertEquals(FieldNode::class.java, NodePropertyAccessor.resolveNodeLabel("field"))
        assertEquals(ParameterNode::class.java, NodePropertyAccessor.resolveNodeLabel("ParameterNode"))
        assertEquals(ParameterNode::class.java, NodePropertyAccessor.resolveNodeLabel("parameter"))
        assertEquals(ReturnNode::class.java, NodePropertyAccessor.resolveNodeLabel("ReturnNode"))
        assertEquals(ReturnNode::class.java, NodePropertyAccessor.resolveNodeLabel("return"))
        assertEquals(ResourceFileNode::class.java, NodePropertyAccessor.resolveNodeLabel("ResourceFile"))
        assertEquals(ResourceValueNode::class.java, NodePropertyAccessor.resolveNodeLabel("ResourceValueNode"))
        assertEquals(ResourceValueNode::class.java, NodePropertyAccessor.resolveNodeLabel("resource"))
        assertEquals(LocalVariable::class.java, NodePropertyAccessor.resolveNodeLabel("LocalVariable"))
        assertEquals(LocalVariable::class.java, NodePropertyAccessor.resolveNodeLabel("local"))
        assertEquals(Node::class.java, NodePropertyAccessor.resolveNodeLabel("node"))
        assertEquals(Node::class.java, NodePropertyAccessor.resolveNodeLabel("Node"))
    }

    @Test
    fun `resolveNodeLabel maps annotation labels`() {
        assertEquals(AnnotationNode::class.java, NodePropertyAccessor.resolveNodeLabel("Annotation"))
        assertEquals(AnnotationNode::class.java, NodePropertyAccessor.resolveNodeLabel("AnnotationNode"))
    }

    @Test
    fun `unknown labels remain distinguishable from an unlabelled node pattern`() {
        assertNull(NodePropertyAccessor.resolveNodeLabelOrNull("Unknown"))
        assertEquals(Node::class.java, NodePropertyAccessor.resolveNodeLabelOrNull("Node"))
    }

    @Test
    fun `resolveEdgeType maps standard types`() {
        assertEquals(DataFlowEdge::class.java, NodePropertyAccessor.resolveEdgeType("DATAFLOW"))
        assertEquals(DataFlowEdge::class.java, NodePropertyAccessor.resolveEdgeType("dataflow"))
        assertEquals(DataFlowEdge::class.java, NodePropertyAccessor.resolveEdgeType("DATA_FLOW"))
        assertEquals(CallEdge::class.java, NodePropertyAccessor.resolveEdgeType("CALL"))
        assertEquals(TypeEdge::class.java, NodePropertyAccessor.resolveEdgeType("TYPE"))
        assertEquals(ControlFlowEdge::class.java, NodePropertyAccessor.resolveEdgeType("CONTROL_FLOW"))
        assertEquals(ControlFlowEdge::class.java, NodePropertyAccessor.resolveEdgeType("CONTROLFLOW"))
        assertEquals(ResourceEdge::class.java, NodePropertyAccessor.resolveEdgeType("RESOURCE"))
        assertEquals(ResourceEdge::class.java, NodePropertyAccessor.resolveEdgeType("RESOURCE_LOOKUP"))
    }

    @Test
    fun `resolveEdgeType returns null for unknown types`() {
        assertNull(NodePropertyAccessor.resolveEdgeType("UNKNOWN"))
        assertNull(NodePropertyAccessor.resolveEdgeType("D_A_T_A_F_L_O_W"))
        assertNull(NodePropertyAccessor.resolveEdgeType("C_A_L_L"))
        assertNull(NodePropertyAccessor.resolveEdgeType("T_Y_P_E"))
        assertNull(NodePropertyAccessor.resolveEdgeType("RESOURCE_EDGE"))
    }

    @Test
    fun `nodeTypeName returns correct names`() {
        assertEquals("IntConstant", NodePropertyAccessor.nodeTypeName(IntConstant(NodeId.next(), 0)))
        assertEquals("StringConstant", NodePropertyAccessor.nodeTypeName(StringConstant(NodeId.next(), "")))
        assertEquals("BooleanConstant", NodePropertyAccessor.nodeTypeName(BooleanConstant(NodeId.next(), false)))
        assertEquals("NullConstant", NodePropertyAccessor.nodeTypeName(NullConstant(NodeId.next())))
        assertEquals("FieldNode", NodePropertyAccessor.nodeTypeName(FieldNode(NodeId.next(), FieldDescriptor(type, "f", intType), false)))
        assertEquals("ParameterNode", NodePropertyAccessor.nodeTypeName(ParameterNode(NodeId.next(), 0, intType, method)))
        assertEquals("ReturnNode", NodePropertyAccessor.nodeTypeName(ReturnNode(NodeId.next(), method)))
        assertEquals(
            "ResourceFileNode",
            NodePropertyAccessor.nodeTypeName(ResourceFileNode(NodeId.next(), "application.yml", "BOOT-INF/classes", "yaml")))
        assertEquals(
            "ResourceValueNode", NodePropertyAccessor.nodeTypeName(ResourceValueNode(NodeId.next(), "application.yml", "k", "v", "yaml")))
        assertEquals("LocalVariable", NodePropertyAccessor.nodeTypeName(LocalVariable(NodeId.next(), "x", intType, method)))
    }

    @Test
    fun `CallSiteNode callee_signature and caller_signature`() {
        val callee = MethodDescriptor(TypeDescriptor("com.example.Repo"), "save", listOf(stringType), TypeDescriptor("void"))
        val node = CallSiteNode(NodeId.next(), method, callee, 42, null, emptyList())
        val calleeSig = NodePropertyAccessor.getProperty(node, "callee_signature") as String
        assertTrue(calleeSig.contains("save"))
        val callerSig = NodePropertyAccessor.getProperty(node, "caller_signature") as String
        assertTrue(callerSig.contains("process"))
        // The descriptors keep the return types the signatures leave out.
        assertEquals("(Ljava/lang/String;)V", NodePropertyAccessor.getProperty(node, "callee_descriptor"))
        assertEquals(method.descriptor, NodePropertyAccessor.getProperty(node, "caller_descriptor"))
        val all = NodePropertyAccessor.getAllProperties(node)
        assertEquals("(Ljava/lang/String;)V", all["callee_descriptor"])
        assertEquals(method.descriptor, all["caller_descriptor"])
    }

    @Test
    fun `fixed kind missing properties validate framing without decoding values`() {
        for (descriptor in nodeLabelDescriptors.filter { it.type != AnnotationNode::class.java }) {
            var framed = 0
            val endpoint = object : RelationshipEndpoint {
                override val id = NodeId(7)
                override val type = descriptor.type
                override fun checkFrame() { framed++ }
                override fun read(): Node = error("Absent property must not materialize ${type.simpleName}")
            }
            assertNull(endpoint.property("__missing_property__", null), descriptor.type.simpleName)
            assertEquals(1, framed, descriptor.type.simpleName)
        }
    }

    @Test
    fun `lazy property access preserves present values dynamic keys and unknown kinds`() {
        val constant = ClassConstant(NodeId(7), "[[I")
        val annotation = AnnotationNode(NodeId(8), "Example", "Owner", "member", mapOf("custom" to "kept", "generic_type" to "dynamic"))
        for ((node, endpointType) in listOf(
            constant to ClassConstant::class.java,
            constant to Node::class.java,
            annotation to AnnotationNode::class.java
        )) {
            var reads = 0
            val endpoint = object : RelationshipEndpoint {
                override val id = node.id
                override val type = endpointType
                override fun checkFrame() = Unit
                override fun read(): Node { reads++; return node }
            }
            val key = if (node is AnnotationNode) "custom" else "value"
            assertEquals(if (node is AnnotationNode) "kept" else "[[I", endpoint.property(key, null))
            assertEquals(1, reads)
            assertEquals(node.javaClass.simpleName, endpoint.property("type", null))
            assertEquals(2, reads)
            if (node is AnnotationNode) {
                assertNull(endpoint.property("unknown_dynamic_key", null))
                assertEquals(3, reads)
                val evaluator = ExpressionEvaluator({ null }, null, null)
                val generic = CypherExpr.Property(CypherExpr.Literal(endpoint), "generic_type")
                assertEquals(false, evaluator.evaluate(CypherExpr.IsNull(generic), emptyMap()))
            } else {
                assertEquals(listOf("id", "value"), dynamicPropertyKeys(endpoint, null), endpointType.simpleName)
            }
        }
    }

    @Test
    fun `lazy identity null predicates retain qualified keys without materialization`() {
        val graph = DefaultGraph.Builder().build()
        val endpoint = object : RelationshipEndpoint {
            override val id = NodeId(7)
            override val type = StringConstant::class.java
            override fun checkFrame() = Unit
            override fun read(): Node = error("Identity must not materialize values")
        }
        val evaluator = ExpressionEvaluator({ null }, null, graph)
        val qualified = QualifiedNode("service", graph, endpoint)
        for (key in listOf("id", "graphId", "elementId", "qualifiedId")) {
            val property = CypherExpr.Property(CypherExpr.Literal(qualified), key)
            assertEquals(false, evaluator.evaluate(CypherExpr.IsNull(property), emptyMap()), key)
        }
        val id = CypherExpr.Property(CypherExpr.Literal(endpoint), "id")
        assertEquals(true, evaluator.evaluate(CypherExpr.IsNotNull(id), emptyMap()))
        assertFailsWith<IllegalStateException> { endpoint.property("type", graph) }
    }

}
