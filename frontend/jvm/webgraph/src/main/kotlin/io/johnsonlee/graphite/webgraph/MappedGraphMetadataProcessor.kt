package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.BranchScope
import io.johnsonlee.graphite.core.LocalDefinition
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.TypeDescriptor
import io.johnsonlee.graphite.graph.AnalysisCompleteness
import io.johnsonlee.graphite.graph.ClassOverview
import io.johnsonlee.graphite.graph.DeclaredTypeBinding
import io.johnsonlee.graphite.graph.DeclaredTypeTable
import io.johnsonlee.graphite.graph.EnumValueIndexSource
import io.johnsonlee.graphite.graph.FactInventorySource
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.graph.TypeHierarchyEntrySource
import io.johnsonlee.graphite.ir.CheckedFactInventorySource
import io.johnsonlee.graphite.ir.FactInventories
import io.johnsonlee.graphite.ir.v1.FactInventory
import io.johnsonlee.graphite.input.ResourceAccessor

/**
 * What a mapped graph answers as [io.johnsonlee.graphite.graph.MethodGapAttestationSource]: whether its inventory holds the
 * statement about the evidence the graph binds. Only a save asks, and it reads the metadata anyway.
 */
internal class MappedProducerStatement(private val context: MappedGraphContext) :
    io.johnsonlee.graphite.graph.MethodGapAttestationSource {
    override fun methodGapsEnumerated(): Boolean =
        io.johnsonlee.graphite.ir.MethodGapEnumeration.names(context.metadata.value.factInventory) { context.evidenceBinding?.invoke() }
}

@Suppress("TooManyFunctions")
internal abstract class MappedGraphMetadataProcessor(protected val context: MappedGraphContext) :
    Graph, EnumValueIndexSource, FactInventorySource, CheckedFactInventorySource, TypeHierarchyEntrySource {
    // Read with the metadata, on first use: a graph without an inventory, and a query that asks for none, pay nothing.
    override fun factInventory(): ByteArray? = context.metadata.value.factInventory?.copyOf()

    // Parsed and checked against this graph's nodes once. The load asks for it when the metadata's header says the graph
    // holds an inventory (format 4), so such a graph fails to open rather than to answer; any other graph's metadata stays
    // unread until something needs it.
    internal val checkedFacts = lazy {
        context.metadata.value.factInventory?.let { bytes -> FactInventories.parse(bytes) { id -> node(NodeId(id)) != null } }
    }

    // What the graph answers: the checked inventory, less a statement about evidence the graph does not bind. The bytes
    // above stay what the file holds.
    override fun checkedFactInventory(): FactInventory? =
        checkedFacts.value?.let { io.johnsonlee.graphite.ir.MethodGapEnumeration.projected(it) { context.evidenceBinding?.invoke() } }

    override val resources: ResourceAccessor
        get() = context.resources

    override fun declaredTypes(): DeclaredTypeTable = context.declaredTypes()

    override fun declaredTypeBinding(): DeclaredTypeBinding? = context.declaredTypeBinding()

    override fun localDefinitions(): Map<NodeId, List<LocalDefinition>> = context.localDefinitions()

    override fun enumValues(enumClass: String, enumName: String): List<Any?>? = context.enumValues(enumClass, enumName)

    override fun enumValueIndex(): Map<String, List<Any?>> = context.enumValueIndex()

    override fun memberAnnotations(className: String, memberName: String): Map<String, Map<String, Any?>> =
        context.memberAnnotations(className, memberName)

    override fun memberAnnotationIndex(): Map<String, Map<String, Map<String, Any?>>> = context.memberAnnotationIndex()

    override fun classOrigin(className: String): String? = context.classOrigin(className)

    override fun classOrigins(): Map<String, String> = context.classOrigins()

    override fun syntheticIdentity(member: String): String? = context.syntheticIdentity(member)

    override fun syntheticIdentities(): Map<String, String> = context.syntheticIdentities()

    override fun artifactDependencies(): Map<String, Map<String, Int>> = context.artifactDependencies()

    override fun classOverview(limit: Int): ClassOverview? = context.classOverview(limit)

    override fun analysisCompleteness(): AnalysisCompleteness? = context.analysisCompleteness()

    override fun branchScopes(): Sequence<BranchScope> = context.branchScopes()

    override fun branchScopesFor(conditionNodeId: NodeId): Sequence<BranchScope> = context.branchScopesFor(conditionNodeId)

    override fun typeHierarchyTypes(): Set<String> = context.typeHierarchyTypes()

    override fun supertypeEntry(typeName: String): Set<TypeDescriptor>? = context.metadata.value.supertypes[typeName]

    override fun subtypeEntry(typeName: String): Set<TypeDescriptor>? = context.metadata.value.subtypes[typeName]
}
