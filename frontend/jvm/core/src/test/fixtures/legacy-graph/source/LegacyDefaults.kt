package preservation.abi

import io.johnsonlee.graphite.core.BranchScope
import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.Edge
import io.johnsonlee.graphite.core.LocalDefinition
import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.TypeDescriptor
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.graph.MethodPattern

// This source compiles ONLY against the sealed pre-preservation Graph contract.
// Implement abstract operations, leaving the old interface defaults to its compiler-generated bridges.
open class LegacyDefaults(protected val source: Graph) : Graph {
    override fun node(id: NodeId): Node? = source.node(id)
    override fun <T : Node> nodes(type: Class<T>): Sequence<T> = source.nodes(type)
    override fun outgoing(id: NodeId): Sequence<Edge> = source.outgoing(id)
    override fun incoming(id: NodeId): Sequence<Edge> = source.incoming(id)
    override fun <T : Edge> outgoing(id: NodeId, type: Class<T>): Sequence<T> = source.outgoing(id, type)
    override fun <T : Edge> incoming(id: NodeId, type: Class<T>): Sequence<T> = source.incoming(id, type)
    override fun callSites(methodPattern: MethodPattern): Sequence<CallSiteNode> = source.callSites(methodPattern)
    override fun supertypes(type: TypeDescriptor): Sequence<TypeDescriptor> = source.supertypes(type)
    override fun subtypes(type: TypeDescriptor): Sequence<TypeDescriptor> = source.subtypes(type)
    override fun methods(pattern: MethodPattern): Sequence<MethodDescriptor> = source.methods(pattern)
    override fun enumValues(enumClass: String, enumName: String): List<Any?>? = source.enumValues(enumClass, enumName)
    override fun memberAnnotations(className: String, memberName: String): Map<String, Map<String, Any?>> =
        source.memberAnnotations(className, memberName)
    override val resources get() = source.resources
    override fun branchScopes(): Sequence<BranchScope> = source.branchScopes()
    override fun branchScopesFor(conditionNodeId: NodeId): Sequence<BranchScope> = source.branchScopesFor(conditionNodeId)
}

// The inherited old localDefinitionsFor bridge must dispatch to this override, preserving every write.
class LegacyDefinitions(source: Graph, private val writes: Map<NodeId, List<LocalDefinition>>) : LegacyDefaults(source) {
    override fun localDefinitions(): Map<NodeId, List<LocalDefinition>> = writes
}
