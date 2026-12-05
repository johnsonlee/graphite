package io.johnsonlee.graphite.schema.qualification

data class QualificationCounts(
    val runs: ULong = 0u, val bases: ULong = 0u, val batches: ULong = 0u, val batchMembers: ULong = 0u,
    val assignments: ULong = 0u, val domains: ULong = 0u, val claims: ULong = 0u
) {
    fun total(): ULong = listOf(runs, bases, batches, batchMembers, assignments, domains, claims).fold(0uL) { n, v ->
        require(ULong.MAX_VALUE - n >= v) { "Qualification count overflow" }
        n + v
    }
}
data class QualificationInventory(val version: UInt, val counts: QualificationCounts) {
    fun validate() {
        require(version == 1u) { "Unsupported qualification inventory version" }
        counts.total()
    }
}
