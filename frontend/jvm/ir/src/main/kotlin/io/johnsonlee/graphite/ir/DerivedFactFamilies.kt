package io.johnsonlee.graphite.ir

import io.johnsonlee.graphite.core.EnumValueReference
import io.johnsonlee.graphite.graph.EnumValueIndexSource
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.graph.MethodMetadataScanConsumer
import io.johnsonlee.graphite.ir.v1.FactEnumRef
import io.johnsonlee.graphite.ir.v1.FactFamily
import io.johnsonlee.graphite.ir.v1.FactField
import io.johnsonlee.graphite.ir.v1.FactIdentity
import io.johnsonlee.graphite.ir.v1.FactList
import io.johnsonlee.graphite.ir.v1.FactNull
import io.johnsonlee.graphite.ir.v1.FactRecord
import io.johnsonlee.graphite.ir.v1.FactRecordRef
import io.johnsonlee.graphite.ir.v1.FactRole
import io.johnsonlee.graphite.ir.v1.FactValue

/**
 * The fact families this reader derives from what a graph's metadata already stores. Their definitions (identity and
 * roles) are `backend/storage/schema/fact-definitions.txt`'s, generated for this reader and the Rust one alike; what is
 * written here is only how this reader's metadata becomes records, in the definition's role order. A family is read on
 * each call and stored nowhere else. No graph records whether its metadata is all its input held, so the coverage of each
 * is unknown.
 */
internal object DerivedFactFamilies {
    /**
     * The family of [identity], or null when the identity is not a definition the metadata provides. [scan] is polled by
     * the one family that reads the method inventory to build its records.
     */
    fun of(graph: Graph, identity: FactIdentity, scan: MethodMetadataScanConsumer? = null): FactFamily? =
        when (identity) {
            ENUM_DECLARATION_IDENTITY -> enumDeclarations(graph)
            CLASS_ORIGIN_IDENTITY -> classOrigins(graph)
            ARTIFACT_DEPENDENCY_IDENTITY -> artifactDependencies(graph)
            ANALYSIS_SCOPE_IDENTITY -> analysisScope(graph)
            ANALYSIS_ARTIFACT_IDENTITY -> analysisArtifacts(graph)
            METHOD_ANALYSIS_GAP_IDENTITY -> methodAnalysisGaps(graph)
            SYNTHETIC_IDENTITY_IDENTITY -> syntheticIdentities(graph)
            DUPLICATE_CLASS_IDENTITY -> duplicateClasses(graph)
            // Held only by a graph that answers its producer's statement; null for any other.
            METHOD_BODY_GAP_IDENTITY -> MethodBodyGaps.of(graph, scan)
            else -> null
        }

    /**
     * How many records [of] builds for [identity] at most, read off the metadata without building one; null for an
     * identity that is no derived definition.
     */
    fun size(graph: Graph, identity: FactIdentity): Int? =
        when (identity) {
            ENUM_DECLARATION_IDENTITY -> (graph as? EnumValueIndexSource)?.enumValueIndex().orEmpty().size
            CLASS_ORIGIN_IDENTITY -> graph.classOrigins().size
            ARTIFACT_DEPENDENCY_IDENTITY -> graph.artifactDependencies().values.sumOf { it.size }
            ANALYSIS_SCOPE_IDENTITY -> if (graph.analysisCompleteness() == null) 0 else 1
            ANALYSIS_ARTIFACT_IDENTITY -> graph.analysisCompleteness()?.artifacts.orEmpty().size
            METHOD_ANALYSIS_GAP_IDENTITY -> graph.analysisCompleteness()?.methods.orEmpty().size
            SYNTHETIC_IDENTITY_IDENTITY -> graph.syntheticIdentities().size
            DUPLICATE_CLASS_IDENTITY -> graph.analysisCompleteness()?.duplicateClasses.orEmpty().size
            METHOD_BODY_GAP_IDENTITY -> MethodBodyGaps.size(graph)
            else -> null
        }

    /** Every derived family of [graph], in the order the definitions are stated. */
    fun all(graph: Graph): List<FactFamily> = DERIVED_IDENTITIES.mapNotNull { of(graph, it) }

    /**
     * The scope [graph]'s completeness evidence ([Graph.analysisCompleteness]) is relative to, field for field: one record
     * when the graph holds the evidence, none when it does not. A field the build had no value for is left out. It states
     * what the producer recorded and nothing about code outside it.
     */
    private fun analysisScope(graph: Graph): FactFamily {
        val records =
            listOfNotNull(graph.analysisCompleteness()?.scope).map { scope ->
                sparse(
                    scope.includePackages,
                    scope.excludePackages,
                    scope.includeLibraries,
                    scope.libraryFilters,
                    scope.androidPlatformSha256,
                    scope.dependencyArtifacts,
                    scope.dependencyPackages,
                    scope.dependencyReachable,
                    scope.dependencyRoots)
            }
        return family(ANALYSIS_SCOPE_IDENTITY, ANALYSIS_SCOPE_ROLES, records)
    }

    /**
     * The artifacts the evidence lists as read for classes, as it records them, in name order: the producer's name for
     * the artifact, the role under its own name, and whether versioned class entries were seen in it. The name identifies
     * an artifact within this graph only. A graph without the evidence does not hold the definition (null); evidence whose
     * producer listed no artifact holds it with no record, which is another answer and says nothing of the input.
     */
    private fun analysisArtifacts(graph: Graph): FactFamily? {
        val evidence = graph.analysisCompleteness() ?: return null
        val records =
            evidence.artifacts.toSortedMap().map { (name, artifact) -> sparse(name, artifact.role.name, artifact.multiRelease) }
        return family(ANALYSIS_ARTIFACT_IDENTITY, ANALYSIS_ARTIFACT_ROLES, records)
    }

    /**
     * The methods the evidence records with a status other than `ANALYZED`, as it records them, in identity order. The
     * status is the evidence's name for it, passed on unread: what it says of the body is `AnalysisStatus`'s to say.
     */
    private fun methodAnalysisGaps(graph: Graph): FactFamily {
        val records =
            graph.analysisCompleteness()?.methods.orEmpty().toSortedMap().map { (identity, evidence) ->
                sparse(identity, evidence.status.name, evidence.message)
            }
        return family(METHOD_ANALYSIS_GAP_IDENTITY, METHOD_ANALYSIS_GAP_ROLES, records)
    }

    /** One value per role of the definition, in role order; a null is a role the record does not have. */
    private fun sparse(vararg values: Any?): FactRecord =
        FactRecord.newBuilder()
            .addAllFields(
                values.mapIndexedNotNull { role, value ->
                    value?.let { FactField.newBuilder().setRole(role).setValue(valueOf(it)).build() }
                })
            .build()

    /**
     * The enum cases [graph] declares, with or without a use. A constructor argument that is no value of the contract (which
     * only a graph never saved can hold) is an error.
     */
    fun enumDeclarations(graph: Graph): FactFamily {
        val records =
            (graph as? EnumValueIndexSource)?.enumValueIndex().orEmpty().toSortedMap().map { (key, values) ->
                // The metadata keys a case as "class#name"; a class name holds no '#'.
                record(key.substringBeforeLast('#'), key.substringAfterLast('#'), values)
            }
        return family(ENUM_DECLARATION_IDENTITY, ENUM_DECLARATION_ROLES, records)
    }

    /**
     * The origin of each class [graph] recorded one for ([Graph.classOrigins]), in class order. The origin is the
     * producer's string as the graph stores it; nothing here says what version, service or environment it belongs to.
     */
    private fun classOrigins(graph: Graph): FactFamily {
        val records = graph.classOrigins().toSortedMap().map { (className, origin) -> record(className, origin) }
        return family(CLASS_ORIGIN_IDENTITY, CLASS_ORIGIN_ROLES, records)
    }

    /**
     * The artifact dependencies [graph] recorded ([Graph.artifactDependencies]), field for field, by source key and then
     * target key. The keys are the producer's own, not class origins, and the weight is the producer's count: see the
     * definition.
     */
    private fun artifactDependencies(graph: Graph): FactFamily {
        val records =
            graph.artifactDependencies().toSortedMap().flatMap { (from, targets) ->
                targets.toSortedMap().map { (to, weight) -> record(from, to, weight) }
            }
        return family(ARTIFACT_DEPENDENCY_IDENTITY, ARTIFACT_DEPENDENCY_ROLES, records)
    }

    /**
     * The stable identities [graph] recorded for synthetic members ([Graph.syntheticIdentities]), in member order: the
     * member key and the fingerprint, each as that accessor answers it.
     */
    private fun syntheticIdentities(graph: Graph): FactFamily {
        val records = graph.syntheticIdentities().toSortedMap().map { (member, identity) -> record(member, identity) }
        return family(SYNTHETIC_IDENTITY_IDENTITY, SYNTHETIC_IDENTITY_ROLES, records)
    }

    /**
     * The class names [graph]'s completeness evidence records as defined by more than one archive
     * ([io.johnsonlee.graphite.graph.AnalysisCompleteness.duplicateClasses]), in class order, each with its sources in the
     * order the evidence records them. That order is the producer's and is passed on as it is; which definition the graph
     * holds is the class's origin, not a position in this list.
     */
    private fun duplicateClasses(graph: Graph): FactFamily {
        val records =
            graph.analysisCompleteness()?.duplicateClasses.orEmpty().toSortedMap().map { (className, sources) ->
                // The record refers to the origin this same graph recorded for the class ([Graph.classOrigin]) exactly when
                // that origin is one of its sources: the reference is the key of that `class-origin` record, the class.
                // A class without a recorded origin, or whose origin is not listed, has no such role, and where the
                // origin stands in the list is not looked at.
                val key = FactRecordRef.newBuilder().addKey(valueOf(className)).build()
                sparse(className, sources, key.takeIf { graph.classOrigin(className) in sources })
            }
        return family(DUPLICATE_CLASS_IDENTITY, DUPLICATE_CLASS_ROLES, records)
    }

    /** A derived family: its dependencies are the definitions its reference roles refer to ([FactRecordReferences.dependencies]). */
    private fun family(identity: FactIdentity, roles: List<FactRole>, records: List<FactRecord>): FactFamily =
        FactFamily.newBuilder()
            .setIdentity(identity)
            .addAllRoles(roles)
            .addAllDependencies(FactRecordReferences.dependencies(roles))
            .addAllRecords(records)
            .build()

    /** One value per role of the definition, in role order. */
    internal fun record(vararg values: Any?): FactRecord =
        FactRecord.newBuilder()
            .addAllFields(values.mapIndexed { role, value -> FactField.newBuilder().setRole(role).setValue(valueOf(value)).build() })
            .build()

    /** A value of the graph's own model as the contract's value; one the contract has no form for is an error, not text. */
    private fun valueOf(value: Any?): FactValue =
        FactValue.newBuilder()
            .apply {
                when (value) {
                    null -> nullValue = FactNull.FACT_NULL
                    is Boolean -> boolValue = value
                    is Int -> int32Value = value
                    is Long -> int64Value = value
                    is Float -> float32Value = value
                    is Double -> float64Value = value
                    is String -> stringValue = value
                    is EnumValueReference ->
                        enumRefValue = FactEnumRef.newBuilder().setEnumClass(value.enumClass).setEnumName(value.enumName).build()
                    is List<*> -> listValue = FactList.newBuilder().addAllValues(value.map(::valueOf)).build()
                    is FactRecordRef -> recordRefValue = value
                    else -> throw FactInventoryException("An enum argument of ${value::class.java.name} is no value of the fact contract")
                }
            }
            .build()
}
