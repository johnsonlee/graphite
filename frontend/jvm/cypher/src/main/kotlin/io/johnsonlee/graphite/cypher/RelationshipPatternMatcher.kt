package io.johnsonlee.graphite.cypher

import io.johnsonlee.graphite.core.Edge
import io.johnsonlee.graphite.graph.RelationshipEndpoint

/** Relationship expansion, variable-length trails and relationship predicates. */
internal class RelationshipPatternMatcher(
    private val context: PipelineExecutionContext,
    private val graphAccess: PipelineGraphAccess,
    private val rowOperations: CypherRowOperations,
    private val pathState: PatternPathState,
    private val nodeMatcher: NodePatternMatcher
) {
    /**
     * Match a relationship + target node from the current source node binding.
     */
    fun matchRelationship(
        sourceNodePattern: PatternElement.NodePattern,
        rel: PatternElement.RelationshipPattern,
        targetNodePattern: PatternElement.NodePattern,
        bindings: Map<String, Any?>,
        limit: Int?
    ): List<Map<String, Any?>> {
        val matches = matchRelationshipLazily(sourceNodePattern, rel, targetNodePattern, bindings)
        return (limit?.let(matches::take) ?: matches).toList()
    }

    fun matchRelationshipLazily(
        sourceNodePattern: PatternElement.NodePattern,
        rel: PatternElement.RelationshipPattern,
        targetNodePattern: PatternElement.NodePattern,
        bindings: Map<String, Any?>,
        resultPredicate: ((Map<String, Any?>) -> Boolean)? = null
    ): Sequence<Map<String, Any?>> {
        val sourceNode = sourceNodePattern.variable
            ?.let(bindings::get)
            ?.let(graphAccess::nodeCursor)
            ?: graphAccess.findLastBoundNode(bindings)
            ?: return emptySequence()
        val resolvedEdgeTypes = rel.types.mapNotNull(NodePropertyAccessor::resolveEdgeType).distinct()
        val edgeClass = resolvedEdgeTypes.singleOrNull()
        return when {
            rel.types.isNotEmpty() && resolvedEdgeTypes.isEmpty() -> emptySequence()
            rel.variableLength ->
                matchVariableLengthPathLazily(
                    rel,
                    targetNodePattern,
                    sourceNode,
                    bindings,
                    edgeClass,
                    resultPredicate
                )
            else -> matchSingleHopLazily(rel, targetNodePattern, sourceNode, bindings, edgeClass)
        }
    }

    private fun matchSingleHopLazily(
        rel: PatternElement.RelationshipPattern,
        targetNodePattern: PatternElement.NodePattern,
        sourceNode: NodeCursor,
        bindings: Map<String, Any?>,
        edgeClass: Class<out Edge>?
    ): Sequence<Map<String, Any?>> = sequence {
        val edges = graphAccess.edgesForDirection(sourceNode, rel.direction, edgeClass)
        val unavailableRelationships = pathState.unavailableRelationships(rel, bindings, sourceNode.source)

        for (edge in edges) {
            if (edge.edge in unavailableRelationships || !pathState.matchesRelationshipBinding(rel, edge.value, bindings)) continue
            val newBindings = bindSingleHop(edge, rel, targetNodePattern, sourceNode, bindings)
            if (newBindings != null) yield(newBindings)
        }
    }

    private fun bindSingleHop(
        edge: EdgeCursor,
        rel: PatternElement.RelationshipPattern,
        targetPattern: PatternElement.NodePattern,
        sourceNode: NodeCursor,
        bindings: Map<String, Any?>
    ): Map<String, Any?>? {
        val targetId = graphAccess.resolveTargetId(edge.edge, sourceNode.id, rel.direction)
        if (context.workTrackingEnabled) context.workTracker?.consume()
        val targetNode = if (matchesEdgeTypes(edge.edge, rel.types)) {
            sourceNode.checkFrame()
            sourceNode.source.graph.persistedEndpoint(targetId, context.workTracker) ?: sourceNode.source.graph.node(targetId)?.asEndpoint()
        } else null
        val targetValue = graphAccess.endpointValue(sourceNode.source, targetNode ?: return null)
        return if (matchesProperties(edge.edge, rel, bindings)) {
            nodeMatcher.matchTargetNode(targetPattern, targetValue, bindings)?.toMutableMap()?.apply {
                if (rel.variable != null) {
                    this[rel.variable] = edge.value
                    rowOperations.addProvenance(this, edge.value)
                }
                pathState.addUsedRelationshipsIfTracked(this, sourceNode.source, listOf(edge.edge))
                pathState.addMatchedPathSegmentIfTracked(
                    this, MatchedPathSegment(listOf(edge.value, targetValue), listOf(edge.edge))
                )
            }
        } else {
            null
        }
    }

    private fun matchVariableLengthPathLazily(
        rel: PatternElement.RelationshipPattern,
        targetNodePattern: PatternElement.NodePattern,
        sourceNode: NodeCursor,
        bindings: Map<String, Any?>,
        edgeClass: Class<out Edge>?,
        resultPredicate: ((Map<String, Any?>) -> Boolean)?
    ): Sequence<Map<String, Any?>> = sequence {
        val direction = when (rel.direction) {
            Direction.OUTGOING -> PathFinder.Direction.OUTGOING
            Direction.INCOMING -> PathFinder.Direction.INCOMING
            Direction.BOTH -> PathFinder.Direction.BOTH
        }

        val workTracker = if (context.workTrackingEnabled) context.workTracker else null
        val unavailableRelationships = pathState.unavailableRelationships(rel, bindings, sourceNode.source)
        val nodePredicate = variablePathNodePredicate(
            rel,
            targetNodePattern,
            sourceNode,
            bindings,
            resultPredicate
        )
        val paths = PathFinder.findPathMatches(
            graph = sourceNode.source.graph,
            sources = setOf(sourceNode.id),
            options = PathFinder.SearchOptions(
                targets = null,
                edgeType = edgeClass,
                minDepth = rel.minHops ?: 1,
                maxDepth = rel.maxHops,
                direction = direction,
                workTracker = workTracker,
                requestedTypes = rel.types,
                edgePredicate = { edge ->
                    edge !in unavailableRelationships && matchesProperties(edge, rel, bindings)
                },
                nodePredicate = nodePredicate
            )
        )

        for (pathMatch in paths) {
            val endValue = graphAccess.endpointValue(sourceNode.source, pathMatch.endNode())
            val targetMatch = nodeMatcher.matchTargetNode(targetNodePattern, endValue, bindings) ?: continue

            val newBindings = targetMatch.toMutableMap()
            if (!mustMaterializePath(rel, bindings) ||
                bindMaterializedPath(pathMatch, rel, sourceNode, bindings, newBindings, workTracker)
            ) {
                yield(newBindings)
            }
        }
    }

    private fun bindMaterializedPath(
        pathMatch: PathFinder.PathMatch,
        rel: PatternElement.RelationshipPattern,
        sourceNode: NodeCursor,
        bindings: Map<String, Any?>,
        newBindings: MutableMap<String, Any?>,
        workTracker: CypherWorkTracker?
    ): Boolean {
        val (nodes, edges) = pathMatch.trail(workTracker)
        val relationshipValues = edges.map { graphAccess.edgeValue(sourceNode.source, it) }
        if (!pathState.matchesRelationshipBinding(rel, relationshipValues, bindings)) return false
        if (rel.variable != null) {
            newBindings[rel.variable] = relationshipValues
            rowOperations.addProvenance(newBindings, relationshipValues)
        }
        pathState.addUsedRelationshipsIfTracked(newBindings, sourceNode.source, edges)
        if (INTERNAL_PATH_START_NODE_KEY in bindings) {
            val pathTail = buildList {
                edges.indices.forEach { index ->
                    add(relationshipValues[index])
                    add(graphAccess.endpointValue(sourceNode.source, nodes[index + 1]))
                }
            }
            pathState.addMatchedPathSegmentIfTracked(newBindings, MatchedPathSegment(pathTail, edges))
        }
        return true
    }

    private fun mustMaterializePath(
        rel: PatternElement.RelationshipPattern,
        bindings: Map<String, Any?>
    ): Boolean = rel.variable != null ||
        INTERNAL_PATH_START_NODE_KEY in bindings ||
        INTERNAL_RELATIONSHIP_MATCH_STATE_KEY in bindings

    private fun variablePathNodePredicate(
        rel: PatternElement.RelationshipPattern,
        targetNodePattern: PatternElement.NodePattern,
        sourceNode: NodeCursor,
        bindings: Map<String, Any?>,
        resultPredicate: ((Map<String, Any?>) -> Boolean)?
    ): ((RelationshipEndpoint) -> Boolean)? {
        val targetNeedsFiltering = targetNodePattern.labels.isNotEmpty() ||
            targetNodePattern.properties.isNotEmpty() ||
            targetNodePattern.variable?.let(bindings::containsKey) == true
        val canPushResultPredicate = resultPredicate != null && rel.variable == null
        return if (targetNeedsFiltering || canPushResultPredicate) {
            { node: RelationshipEndpoint ->
                val endValue = graphAccess.endpointValue(sourceNode.source, node)
                val targetMatch = nodeMatcher.matchTargetNode(targetNodePattern, endValue, bindings)
                targetMatch != null &&
                    (!canPushResultPredicate || resultPredicate?.invoke(targetMatch) == true)
            }
        } else {
            null
        }
    }

    fun matchesProperties(
        edge: Edge,
        rel: PatternElement.RelationshipPattern,
        bindings: Map<String, Any?>
    ): Boolean = rel.properties.all { (key, value) ->
        val exprValue = context.evaluator.evaluate(value, bindings)
        cypherEquals(relationshipField(edge, key), exprValue) == true
    }
}
