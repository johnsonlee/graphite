package io.johnsonlee.graphite.ir

import io.johnsonlee.graphite.core.ComparisonOp

// The edge kind enums (`dataFlowKind`, `resourceRelation`, `typeRelation`, `controlFlowKind`) are read by the mappings
// generated from `backend/storage/schema/edge-labels.txt` (GeneratedIrNodes.kt).

/** Maps the explicit wire enum to the core operator, rejecting unspecified or unknown protocol values. */
internal fun comparisonOp(k: io.johnsonlee.graphite.ir.v1.ComparisonOp): ComparisonOp =
    when (k) {
        io.johnsonlee.graphite.ir.v1.ComparisonOp.EQ -> ComparisonOp.EQ
        io.johnsonlee.graphite.ir.v1.ComparisonOp.NE -> ComparisonOp.NE
        io.johnsonlee.graphite.ir.v1.ComparisonOp.LT -> ComparisonOp.LT
        io.johnsonlee.graphite.ir.v1.ComparisonOp.GE -> ComparisonOp.GE
        io.johnsonlee.graphite.ir.v1.ComparisonOp.GT -> ComparisonOp.GT
        io.johnsonlee.graphite.ir.v1.ComparisonOp.LE -> ComparisonOp.LE
        io.johnsonlee.graphite.ir.v1.ComparisonOp.COMPARISON_OP_UNSPECIFIED,
        io.johnsonlee.graphite.ir.v1.ComparisonOp.UNRECOGNIZED -> throw IrFormatException("IR branch comparison has no operator")
    }
