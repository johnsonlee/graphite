package io.johnsonlee.graphite.schema

import java.nio.ByteBuffer

private const val MAX_NAME_BYTES = 4096
internal const val MAX_TYPE_DEPTH = 32
internal const val MAX_ELEMENTS = 65_536
private const val MAX_TEXT_BYTES = 4 * 1024 * 1024

/** Validate one definition per semantic identity; declarations may depend on later definitions. */
class FactRegistry(definitions: Iterable<FactDefinition>) {
    private val byId = mutableMapOf<DefinitionId, FactDefinition>()

    init {
        for (definition in definitions) {
            definition.validateDeclaration()
            val previous = byId.putIfAbsent(definition.id, definition)
            require(previous == null || previous == definition) { "Conflicting definition: ${definition.id}" }
            require(byId.size <= MAX_ELEMENTS) { "Too many definitions" }
        }
        byId.values.forEach { definition -> definition.dependencies.forEach { get(it) } }
    }

    fun definitionOrNull(id: DefinitionId): FactDefinition? = byId[id]

    operator fun get(id: DefinitionId): FactDefinition = requireNotNull(byId[id]) { "Missing definition: $id" }

    /** Validates presence, shape and references. Null resolver performs structural checks only. */
    fun validate(record: FactRecord, resolver: FactReferenceResolver? = null) {
        get(record.reference.definition).validateShape(record, resolver)
    }

    internal fun validateRoles(id: DefinitionId, roles: Map<String, FactValue>, resolver: FactReferenceResolver) {
        ValidationBudget().checkFields(get(id).roles, roles, resolver)
    }

    internal fun identity(
        record: FactRecord, referenceKey: ((RecordRef) -> ByteArray)? = null
    ): List<java.nio.ByteBuffer>? {
        val definition = get(record.reference.definition)
        if (definition.identity.isEmpty()) return null
        return definition.identity.map { role ->
            val value = record.roles.getValue(role)
            val type = definition.roles.getValue(role).valueType
            if (referenceKey != null && type is FactType.RecordRef) {
                java.nio.ByteBuffer.wrap(referenceKey((value as FactValue.Ref).reference))
            } else normalized(value, type)
        }
    }
}

/** Check one declaration before accepting it, allowing forward references to other family definitions. */
fun FactDefinition.validateDeclaration() {
    checkId(id)
    require(meaning.isNotBlank()) { "Missing definition meaning" }
    checkText(meaning)
    require(dependencies.size <= MAX_ELEMENTS) { "Too many dependencies" }
    require(identity.distinct().size == identity.size &&
        identity.all { roles[it]?.required == true }) { "Identity roles must be required and unique" }
    dependencies.forEach(::checkId)
    val budget = ValidationBudget()
    for ((key, role) in roles) {
        checkName(key)
        budget.checkType(role.valueType, { it == id || it in dependencies }, 1)
    }
}

/** Validate a row's local shape before copying any potentially recursive value into a producer spool. */
fun FactDefinition.validateShape(record: FactRecord, resolver: FactReferenceResolver? = null) {
    require(record.reference.definition == id) { "Record and declaration differ" }
    checkReference(record.reference)
    ValidationBudget().checkFields(roles, record.roles, resolver)
}

internal fun checkName(name: String) {
    if (name.length <= MAX_NAME_BYTES && isPrintableAsciiName(name)) return
    require(name.isNotBlank() && name.none(Char::isISOControl)) { "Invalid schema identifier" }
    checkText(name, MAX_NAME_BYTES)
}

// Printable ASCII is already valid UTF-8, with one byte per character.
private fun isPrintableAsciiName(name: String): Boolean {
    var nonBlank = false
    for (character in name) {
        if (character !in ' '..'~') return false
        if (character != ' ') nonBlank = true
    }
    return nonBlank
}

internal fun checkText(text: String, maxBytes: Int = MAX_TEXT_BYTES) {
    require(text.length <= maxBytes) { "Schema text exceeds byte limit" }
    // Kotlin can hold isolated UTF-16 surrogates. The Rust string contract requires Unicode scalars.
    var i = 0
    var needsByteCount = false
    while (i < text.length) {
        val c = text[i++]
        if (c > '\u007f') needsByteCount = true
        if (c.isHighSurrogate()) {
            require(i < text.length && text[i++].isLowSurrogate()) { "Unpaired UTF-16 surrogate" }
        } else {
            require(!c.isLowSurrogate()) { "Unpaired UTF-16 surrogate" }
        }
    }
    require(!needsByteCount || text.toByteArray(Charsets.UTF_8).size <= maxBytes) { "Schema text exceeds byte limit" }
}

internal fun checkId(id: DefinitionId) {
    checkName(id.namespace)
    checkName(id.name)
    checkName(id.version)
}

internal fun checkReference(reference: RecordRef) {
    checkName(reference.scope)
    checkId(reference.definition)
    checkName(reference.id)
}

internal const val MAX_LIST_TREE_DEPTH = 128

/** Visits leaves without recursive calls or allocation at each level of logical list nesting. */
internal fun visitTreeLeaves(tokens: List<TreeToken>, visit: (TreeToken.Leaf) -> Unit) {
    var depth = 0
    var started = false
    for (token in tokens) {
        require(depth != 0 || !started) { "Multiple list tree roots" }
        started = true
        when (token) {
            TreeToken.BeginList -> {
                depth++
                require(depth <= MAX_LIST_TREE_DEPTH) { "Recursive list depth exceeded" }
            }
            TreeToken.EndList -> {
                require(depth > 0) { "Unmatched end_list" }
                depth--
            }
            is TreeToken.Leaf -> {
                checkName(token.variant)
                visit(token)
            }
        }
    }
    require(started && depth == 0) { "Missing or incomplete list tree" }
}

internal fun validateSelectionValues(values: Iterable<Pair<FactValue, FactType>>) {
    val budget = ValidationBudget()
    values.forEach { (value, type) -> budget.checkValue(value, type, null) }
}

internal class ValidationBudget(initialBudget: Int = MAX_ELEMENTS) {
    internal var remaining = initialBudget
        private set

    internal fun consume(count: Int = 1) {
        require(remaining >= count) { "Too many fields or values" }
        remaining -= count
    }

    fun checkType(type: FactType, hasDependency: (DefinitionId) -> Boolean, depth: Int) {
        consume()
        require(depth <= MAX_TYPE_DEPTH) { "Schema type nesting exceeds $MAX_TYPE_DEPTH" }
        when (type) {
            is FactType.Nullable -> checkType(type.inner, hasDependency, depth + 1)
            is FactType.ListOf -> checkType(type.element, hasDependency, depth + 1)
            is FactType.Opaque -> checkName(type.grammar)
            is FactType.RecordRef -> require(hasDependency(type.definition)) {
                "Reference type missing from dependencies: ${type.definition}"
            }
            is FactType.ListTree -> {
                require(type.variants.isNotEmpty()) { "List tree requires a leaf variant" }
                type.variants.forEach { (name, leafType) ->
                    checkName(name)
                    checkType(leafType, hasDependency, depth + 1)
                }
            }
            is FactType.Record -> type.fields.forEach { (key, role) ->
                checkName(key)
                checkType(role.valueType, hasDependency, depth + 1)
            }
            is FactType.Scalar -> Unit
        }
    }

    fun checkFields(roles: Map<String, FactRole>, fields: Map<String, FactValue>, resolver: FactReferenceResolver?) {
        require(roles.all { (key, role) -> !role.required || key in fields }) { "Missing required role" }
        fields.forEach { (key, value) ->
            val role = requireNotNull(roles[key]) { "Unknown role: $key" }
            checkValue(value, role.valueType, resolver)
        }
    }

    fun checkValue(value: FactValue, type: FactType, resolver: FactReferenceResolver?) {
        consume()
        when (type) {
            is FactType.Nullable -> if (value != FactValue.Null) checkValue(value, type.inner, resolver)
            is FactType.Scalar -> require(type == scalarType(value, resolver)) { "Scalar value does not match $type" }
            is FactType.Record -> {
                require(value is FactValue.Record) { "Expected a structured record" }
                checkFields(type.fields, value.fields, resolver)
            }
            is FactType.Opaque -> {
                require(value is FactValue.Opaque && value.grammar == type.grammar) { "Wrong opaque grammar" }
                checkText(value.text)
            }
            is FactType.RecordRef -> {
                require(value is FactValue.Ref && value.reference.definition == type.definition) { "Wrong reference type" }
                checkReference(value.reference)
                require(resolver == null || resolver.hasRecord(value.reference)) { "Unknown record: ${value.reference}" }
            }
            is FactType.ListTree -> {
                require(value is FactValue.ListTree) { "Expected a list tree" }
                consume(value.tokens.size)
                visitTreeLeaves(value.tokens) { leaf ->
                    val leafType = requireNotNull(type.variants[leaf.variant]) { "Unknown list tree variant" }
                    checkValue(leaf.value, leafType, resolver)
                }
            }
            is FactType.ListOf -> {
                require(value is FactValue.ListValue) { "Expected a list" }
                require(value.values.size <= remaining) { "Too many list elements" }
                val seen = if (type.allowDuplicates) null else HashSet<Any>()
                for (element in value.values) {
                    checkValue(element, type.element, resolver)
                    require(seen == null || seen.add(normalized(element, type.element))) { "Duplicate list element" }
                }
            }
        }
    }

    private fun scalarType(value: FactValue, resolver: FactReferenceResolver?): FactType.Scalar? = when (value) {
        FactValue.Null -> FactType.Scalar.NULL
        is FactValue.Bool -> FactType.Scalar.BOOL
        is FactValue.I32 -> FactType.Scalar.I32
        is FactValue.I64 -> FactType.Scalar.I64
        is FactValue.U32 -> FactType.Scalar.U32
        is FactValue.U64 -> FactType.Scalar.U64
        is FactValue.F32 -> FactType.Scalar.F32
        is FactValue.F64 -> FactType.Scalar.F64
        is FactValue.Text -> FactType.Scalar.STRING.also { checkText(value.value) }
        is FactValue.NodeRef -> FactType.Scalar.NODE_REF.also {
            checkName(value.scope)
            require(resolver == null || resolver.hasNode(value.scope, value.id)) { "Unknown node: $value" }
        }
        else -> null
    }
}

/**
 * Check the producer's declaration-only and nonempty families against its independent counts.
 * Scan a fixed submission once, indexing record identities and outstanding targets for forward
 * references. The publisher still owns the transaction and must validate the bytes it publishes.
 */
fun FactDataset.validate(hasBaseNode: (UInt) -> Boolean) {
    if (dependencies.isNotEmpty()) throw UnsupportedOperationException("Explicit dependency snapshots required")
    validateFactRecords(listOf(this)) { _, id -> hasBaseNode(id) }
}

/** Structural inventory checks also apply when a snapshot's dependencies have not been supplied. */
fun FactDataset.validateInventory() {
    require(dependencies.size <= MAX_ELEMENTS) { "Too many snapshot dependencies" }
    val scopes = mutableSetOf<String>()
    for (dependency in dependencies) {
        checkName(dependency.scope)
        require(dependency.scope != scope && scopes.add(dependency.scope)) { "Invalid or repeated dependency scope" }
        require(dependency.baseBinding.matches(Regex("sha256:[0-9a-f]{64}")) &&
            dependency.catalogSha256.matches(Regex("[0-9a-f]{64}"))) { "Invalid snapshot dependency binding" }
    }
    checkName(scope)
    require(baseBinding.matches(Regex("sha256:[0-9a-f]{64}"))) { "Invalid base binding" }
    val registry = FactRegistry(inventory.map { it.definition })
    val families = inventory.map { it.definition.id }.toSet()
    require(families.size == inventory.size) { "Duplicate inventory family" }
    val claimedDomains = mutableSetOf<Triple<DefinitionId, String, Map<String, String>>>()
    for (claim in coverage) {
        require(claimedDomains.add(Triple(claim.definition, claim.domain, claim.conditions))) { "Duplicate coverage claim" }
        require(claim.scope == scope) { "Coverage must refer to the submitted scope" }
        checkName(claim.domain)
        registry[claim.definition]
        val status = claim.coverage
        require(status !is FactCoverage.Partial || status.gaps.isNotEmpty() && status.gaps.all { it.isNotBlank() }) {
            "Partial coverage needs a known gap"
        }
    }
}

/** Validates the supplied, content-bound family views in one disk-backed occurrence and identity index.
 * The caller verifies the immutable dependency snapshots and composes the selected definition closure.
 */
fun validateFactRecords(datasets: List<FactDataset>, nodeExists: (String, UInt) -> Boolean) =
    withValidatedFactRecords(datasets, nodeExists) { }

/** Exact membership of the validated rows is available for the duration of [checked]. */
fun withValidatedFactRecords(
    datasets: List<FactDataset>, nodeExists: (String, UInt) -> Boolean,
    checked: ((RecordRef) -> Boolean) -> Unit
) {
    val ordinals = mutableMapOf<Pair<String, DefinitionId>, Int>()
    val keyHintLimit = FactKeys.MAX_EXPECTED_KEYS.toULong()
    var keyHint = 0uL
    for (dataset in datasets) {
        dataset.validateInventory()
        for (entry in dataset.inventory) {
            ordinals.getOrPut(dataset.scope to entry.definition.id) { ordinals.size }
            // All rows have an occurrence key. An identity declaration adds a second key.
            val keysPerRow = if (entry.definition.identity.isEmpty()) 1u else 2u
            keyHint = (keyHint + minOf(entry.count, keyHintLimit) * keysPerRow).coerceAtMost(keyHintLimit)
        }
    }
    if (ordinals.isEmpty()) return checked { false }
    val referenceKey: (RecordRef) -> ByteArray = { ref ->
        recordKey(ordinals.getValue(ref.scope to ref.definition), ref.id)
    }
    FactKeys(expectedKeys = keyHint).use { keys ->
        for (dataset in datasets) {
            val resolver = PendingFactReferences(dataset, ordinals, keys, nodeExists)
            val registry = FactRegistry(dataset.inventory.map { it.definition })
            for (entry in dataset.inventory) {
                val ordinal = ordinals.getValue(dataset.scope to entry.definition.id)
                dataset.validateFamily(ordinal, entry, registry, keys, resolver, referenceKey)
            }
        }
        keys.verifyTargets()
        checked { reference ->
            ordinals[reference.scope to reference.definition]?.let { keys.contains(recordKey(it, reference.id)) } == true
        }
    }
}

private class PendingFactReferences(
    dataset: FactDataset,
    private val ordinals: Map<Pair<String, DefinitionId>, Int>,
    private val keys: FactKeys,
    private val nodeExists: (String, UInt) -> Boolean
) : FactReferenceResolver {
    private val scopes = dataset.dependencies.mapTo(mutableSetOf(dataset.scope)) { it.scope }
    private val bases = dataset.dependencies.mapTo(mutableSetOf(dataset.baseBinding)) { it.baseBinding }
    private var previousTarget: RecordRef? = null

    override fun hasNode(scope: String, id: UInt): Boolean = scope in bases && nodeExists(scope, id)

    override fun hasRecord(reference: RecordRef): Boolean {
        // Forward references remain pending until the complete occurrence index is available.
        if (reference == previousTarget) {
            keys.checkPendingTargetsOpen()
        } else {
            val ordinal = ordinals[reference.scope to reference.definition]
            if (reference.scope !in scopes || ordinal == null) return false
            keys.requireTarget(recordKey(ordinal, reference.id))
            previousTarget = reference
        }
        return true
    }
}

private fun recordKey(ordinal: Int, id: String): ByteArray {
    val encoded = id.toByteArray()
    return ByteBuffer.allocate(Byte.SIZE_BYTES + Int.SIZE_BYTES + encoded.size)
        .put(0) // Record-key tag.
        .putInt(ordinal)
        .put(encoded)
        .array()
}

private fun FactDataset.validateFamily(
    ordinal: Int, entry: FamilyInventory, registry: FactRegistry, keys: FactKeys, resolver: FactReferenceResolver,
    referenceKey: (RecordRef) -> ByteArray
) {
    val family = entry.definition.id
    var count = 0uL
    for (record in records(family)) {
        require(record.reference.scope == scope && record.reference.definition == family) { "Record belongs to a different family" }
        require(count < entry.count) { "Unexpected record: ${record.reference}" }
        registry.validate(record, resolver)
        require(keys.add(recordKey(ordinal, record.reference.id))) { "Duplicate record: ${record.reference}" }
        registry.identity(record, referenceKey)?.let { parts ->
            val key = keyBytes { writeByte(1); writeInt(ordinal); parts.forEach { component(it.array()) } }
            require(keys.add(key)) { "Duplicate semantic identity in $family" }
        }
        count++
    }
    require(count == entry.count) { "Missing inventory records for $family: expected ${entry.count}, received $count" }
}
