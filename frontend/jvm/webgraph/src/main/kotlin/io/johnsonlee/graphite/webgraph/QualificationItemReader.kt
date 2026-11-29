package io.johnsonlee.graphite.webgraph

import com.google.gson.JsonElement
import com.google.gson.JsonObject
import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.schema.qualification.Basis
import io.johnsonlee.graphite.schema.qualification.DomainKey
import io.johnsonlee.graphite.schema.qualification.Item
import io.johnsonlee.graphite.schema.qualification.Key
import io.johnsonlee.graphite.schema.qualification.Locator
import io.johnsonlee.graphite.schema.qualification.Mode
import io.johnsonlee.graphite.schema.qualification.Premise
import io.johnsonlee.graphite.schema.qualification.RunSource
import io.johnsonlee.graphite.schema.qualification.Split
import io.johnsonlee.graphite.schema.qualification.Subject
import io.johnsonlee.graphite.schema.qualification.Target
import io.johnsonlee.graphite.schema.qualification.TypedRoles

internal object QualificationItemReader {
    private const val KIND = "kind"
    private const val RECORD = "record"
    private const val REF = "reference"
    private const val DEFINITION = "definition"
    private const val SCOPE = "scope"
    private const val BASES = "bases"
    private const val SOURCE = "source"
    private const val COVERAGE = "coverage"
    private const val INDEX = "index"
    private const val NODE = "node"
    private const val BATCH = "batch"
    private const val RUN = "run"
    private const val KEY = "key"
    private const val TARGET = "target"
    private const val SUBJECT = "subject"
    private const val FAMILY = "family"
    private const val DOMAIN = "domain"
    private const val LEGACY_INDEX = "legacy_index"
    private fun JsonElement.kind() = asJsonObject.field(KIND).text()
    private fun JsonObject.optional(name: String) = get(name)?.takeUnless { it.isJsonNull }
    private fun key(j: JsonElement) = with(j.fields(SCOPE, "id")) { Key(field(SCOPE).text(), field("id").text()) }
    private fun node(j: JsonElement) = with(j.fields(SCOPE, "id")) {
        FactValue.NodeRef(field(SCOPE).text(), field("id").integer().toUInt())
    }
    private fun typed(j: JsonElement) = with(j.fields(DEFINITION, "roles")) {
        TypedRoles(FactWireReader.id(field(DEFINITION)), field("roles").entries(FactWireReader::value))
    }
    private fun subject(j: JsonElement): Subject = when (j.kind()) {
        "run_input" -> Subject.RunInput(j.fields(KIND, INDEX).field(INDEX).integer().toUInt())
        NODE -> Subject.Node(node(j.fields(KIND, REF).field(REF)))
        RECORD -> Subject.Record(FactWireReader.ref(j.fields(KIND, REF).field(REF)))
        else -> errorType(SUBJECT, j)
    }
    private fun premise(j: JsonElement): Premise = when (j.kind()) {
        COVERAGE -> Premise.Coverage(key(j.fields(KIND, REF).field(REF)))
        RECORD -> Premise.Record(FactWireReader.ref(j.fields(KIND, REF).field(REF)))
        else -> errorType("premise", j)
    }
    private fun basis(j: JsonElement): Basis = when (j.kind()) {
        "direct" -> with(j.fields(KIND, RUN, "locator")) {
            Basis.Direct(key(field(RUN)), optional("locator")?.let { with(it.fields(SUBJECT, "details")) {
                Locator(subject(field(SUBJECT)), typed(field("details")))
            } })
        }
        "derived" -> with(j.fields(KIND, "rule", "premises", "context", RUN)) {
            Basis.Derived(FactWireReader.id(field("rule")), field("premises").asJsonArray.map(::premise),
                typed(field("context")), optional(RUN)?.let(::key))
        }
        else -> errorType("basis", j)
    }
    private fun target(j: JsonElement): Target = when (j.kind()) {
        SCOPE -> Target.Scope.also { j.fields(KIND) }
        FAMILY -> Target.Family(FactWireReader.id(j.fields(KIND, DEFINITION).field(DEFINITION)))
        BATCH -> Target.Batch(j.fields(KIND, "id").field("id").text())
        RECORD -> Target.Record(FactWireReader.ref(j.fields(KIND, REF).field(REF)))
        else -> errorType(TARGET, j)
    }
    private fun domain(j: JsonElement): DomainKey = when (j.kind()) {
        SCOPE -> DomainKey.Scope.also { j.fields(KIND) }
        RECORD -> DomainKey.Record(FactWireReader.ref(j.fields(KIND, REF).field(REF)))
        NODE -> DomainKey.Node(node(j.fields(KIND, REF).field(REF)))
        "named" -> DomainKey.Named(typed(j.fields(KIND, KEY).field(KEY)))
        else -> errorType(DOMAIN, j)
    }
    private fun run(j: JsonElement): RunSource = when (j.kind()) {
        "inline" -> RunSource.Inline(FactWireReader.run(j.fields(KIND, "provenance").field("provenance")))
        LEGACY_INDEX -> RunSource.LegacyIndex(j.fields(KIND, INDEX).field(INDEX).integer().toUInt())
        else -> errorType(RUN, j)
    }
    private fun errorType(type: String, j: JsonElement): Nothing =
        throw IllegalArgumentException("Unknown qualification $type: ${j.kind()}")

    fun item(j: JsonElement): Item = when (j.kind()) {
        RUN -> with(j.fields(KIND, "id", SOURCE)) { Item.Run(field("id").text(), run(field(SOURCE))) }
        "basis" -> with(j.fields(KIND, "id", SOURCE)) { Item.Evidence(field("id").text(), basis(field(SOURCE))) }
        BATCH -> with(j.fields(KIND, "id", FAMILY)) { Item.Batch(field("id").text(), FactWireReader.id(field(FAMILY))) }
        "batch_member" -> with(j.fields(KIND, "batch_id", RECORD)) {
            Item.BatchMember(field("batch_id").text(), FactWireReader.ref(field(RECORD)))
        }
        "assignment" -> with(j.fields(KIND, TARGET, "mode", BASES)) {
            Item.Assignment(target(field(TARGET)), mode(field("mode").text()),
                field(BASES).asJsonArray.map(::key))
        }
        DOMAIN -> with(j.fields(KIND, "id", KEY, "parent", "split")) {
            Item.Domain(field("id").text(), domain(field(KEY)), optional("parent")?.text(), optional("split")?.let {
                with(it.fields("dimension", "branch")) { Split(FactWireReader.id(field("dimension")), field("branch").text()) }
            })
        }
        "claim" -> claim(j)
        else -> errorType("item", j)
    }
    private fun mode(name: String): Mode = requireNotNull(Mode.entries.find { it.name.lowercase() == name }) {
        "Unknown qualification assignment mode: $name"
    }

    private fun claim(j: JsonElement) =
        with(j.fields(KIND, "id", DEFINITION, DOMAIN, "conditions", COVERAGE, BASES, LEGACY_INDEX, "legacy_domain")) {
            Item.Claim(field("id").text(), FactWireReader.id(field(DEFINITION)), field(DOMAIN).text(),
                field("conditions").entries { it.text() }, FactWireReader.coverageState(field(COVERAGE)),
                field(BASES).asJsonArray.map(::key),
                optional(LEGACY_INDEX)?.integer()?.toUInt(), optional("legacy_domain")?.text())
        }
}
