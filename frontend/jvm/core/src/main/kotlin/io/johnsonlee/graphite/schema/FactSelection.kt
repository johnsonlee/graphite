package io.johnsonlee.graphite.schema

/** Predicates are conjunctive. Presence refers to stored roles, never source completeness. */
sealed interface FactPredicate {
    val role: String
    data class Equals(override val role: String, val value: FactValue) : FactPredicate
    data class Present(override val role: String) : FactPredicate
    data class Absent(override val role: String) : FactPredicate
}

/** Empty roles projects every role. The scoped record identity is always retained. */
data class FactSelectionSpec(
    val definition: DefinitionId,
    val roles: List<String> = emptyList(),
    val predicates: List<FactPredicate> = emptyList()
)

interface FactSelection {
    /** Validate the entire row before filtering, including fields omitted by projection. */
    fun select(record: FactRecord): FactRecord?
}

/** Compose selected definition closures before compiling when querying multiple snapshots. */
fun FactRegistry.compileSelection(spec: FactSelectionSpec): FactSelection {
    val definition = get(spec.definition)
    require(spec.roles.size.toLong() + spec.predicates.size <= MAX_ELEMENTS) { "Too many selection fields or predicates" }
    require(spec.roles.all { it in definition.roles }) { "Unknown selected role" }
    require(spec.predicates.all { it.role in definition.roles }) { "Unknown predicate role" }
    validateSelectionValues(spec.predicates.filterIsInstance<FactPredicate.Equals>().map {
        it.value to definition.roles.getValue(it.role).valueType
    })
    val predicates = spec.predicates.map { predicate ->
        val expected = if (predicate is FactPredicate.Equals) {
            normalized(predicate.value, definition.roles.getValue(predicate.role).valueType)
        } else null
        predicate to expected
    }
    val roles = spec.roles.toSet()
    return object : FactSelection {
        override fun select(record: FactRecord): FactRecord? {
            require(record.reference.definition == definition.id) { "Record belongs to a different selected definition" }
            validate(record)
            for ((predicate, expected) in predicates) {
                val matches = when (predicate) {
                    is FactPredicate.Present -> predicate.role in record.roles
                    is FactPredicate.Absent -> predicate.role !in record.roles
                    is FactPredicate.Equals -> record.roles[predicate.role]?.let {
                        normalized(it, definition.roles.getValue(predicate.role).valueType) == expected
                    } ?: false
                }
                if (!matches) return null
            }
            return FactRecord(record.reference, record.roles.filterKeys { roles.isEmpty() || it in roles })
        }
    }
}
