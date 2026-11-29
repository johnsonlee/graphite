package io.johnsonlee.graphite.schema

/**
 * A single build's provisional fact stream. The owner declares families (including empty ones)
 * and expected batch sizes from its source inventory before emitting records. The publisher
 * binds these local reference domains only after the complete graph and all records are known.
 */
interface FactEmitter {
    val scope: String
    val nodeScope: String
    fun declare(definition: FactDefinition)
    fun expect(family: DefinitionId, additionalRecords: ULong)
    fun emit(record: FactRecord)
    fun claim(coverage: CoverageClaim)
    fun addRun(run: RunProvenance)
    fun abort()
}
