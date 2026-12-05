package io.johnsonlee.graphite.sootup

import io.johnsonlee.graphite.schema.CoverageClaim
import io.johnsonlee.graphite.schema.DefinitionId
import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.schema.QualificationEmitter
import io.johnsonlee.graphite.schema.RecordRef
import io.johnsonlee.graphite.schema.RunProvenance
import io.johnsonlee.graphite.schema.qualification.Basis
import io.johnsonlee.graphite.schema.qualification.DomainKey
import io.johnsonlee.graphite.schema.qualification.Item
import io.johnsonlee.graphite.schema.qualification.Key
import io.johnsonlee.graphite.schema.qualification.Mode
import io.johnsonlee.graphite.schema.qualification.Premise
import io.johnsonlee.graphite.schema.qualification.QualificationCounts
import io.johnsonlee.graphite.schema.qualification.QualificationInventory
import io.johnsonlee.graphite.schema.qualification.RunSource
import io.johnsonlee.graphite.schema.qualification.Target
import io.johnsonlee.graphite.schema.qualification.TypedRoles

/** These assignments cover the built-in producer inventories. Extensions declare their own evidence. */
internal class JvmQualifications(private val emitter: QualificationEmitter, private val resolution: RecordRef) {
    private val scope = emitter.scope
    private val observed = Key(scope, "$PREFIX/observed")
    private val ordered = Key(scope, "$PREFIX/ordered-inputs")
    private val run = Key(scope, "$PREFIX/run")
    private val inputClaim = "$PREFIX/coverage/ResolutionInput"

    init {
        emitter.declareQualification(QualificationInventory(1u, QualificationCounts(
            runs = 1u, bases = 2u, domains = 2u, assignments = 6u, claims = 3u
        )))
        emitter.qualify(Item.Domain(ROOT, DomainKey.Scope))
        emitter.qualify(Item.Domain(DOMAIN, DomainKey.Record(resolution), ROOT))
        emitter.qualify(Item.Evidence(observed.id, Basis.Direct(run)))
        for (d in listOf(JvmDeclarations.input, JvmDeclarations.clazz, JvmDeclarations.method, JvmArtifacts.content, JvmArtifacts.origin)) {
            emitter.qualify(Item.Assignment(Target.Family(d.id), Mode.APPEND, listOf(observed)))
        }
        emitter.qualify(Item.Assignment(Target.Family(JvmDeclarations.context.id), Mode.APPEND, listOf(ordered)))
    }

    fun bindRun(provenance: RunProvenance) {
        emitter.qualify(Item.Run(run.id, RunSource.LegacyIndex(emitter.addRunIndexed(provenance))))
    }

    fun orderedInputs(inputs: List<FactValue.Ref>) {
        // The coverage premise also distinguishes a verified empty input order from an unavailable one.
        val premises = listOf(Premise.Coverage(Key(scope, inputClaim))) + inputs.map { Premise.Record(it.reference) }
        val context = TypedRoles(JvmDeclarations.context.id, mapOf("inputs" to FactValue.ListValue(inputs)))
        emitter.qualify(Item.Evidence(ordered.id, Basis.Derived(
            DefinitionId("graphite.jvm", "ordered-resolution-inputs", "1"), premises, context, run
        )))
    }

    fun claim(claim: CoverageClaim) {
        val index = emitter.claimIndexed(claim)
        emitter.qualify(Item.Claim("$PREFIX/coverage/${claim.definition.name}", claim.definition, DOMAIN, claim.conditions,
            claim.coverage, listOf(observed), index, claim.domain))
    }

    companion object {
        private const val PREFIX = "graphite.jvm/sootup"
        private const val ROOT = "$PREFIX/snapshot"
        private const val DOMAIN = "$PREFIX/resolution-view"
    }
}
