package io.johnsonlee.graphite.schema

import io.johnsonlee.graphite.schema.qualification.Item
import io.johnsonlee.graphite.schema.qualification.QualificationInventory

/** A producer can qualify the facts it actually owns in a shared build session. */
interface QualificationEmitter : FactEmitter {
    /** Add the independently expected counts for this contribution. A present zero inventory remains explicit. */
    fun declareQualification(inventory: QualificationInventory)
    fun qualify(item: Item)
    /** Append to the same physical inventory as [claim] or [addRun] and return the exact zero-based index. */
    fun claimIndexed(coverage: CoverageClaim): UInt
    fun addRunIndexed(run: RunProvenance): UInt
}
