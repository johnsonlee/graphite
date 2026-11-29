package io.johnsonlee.graphite.input

/** Complete rule evidence shared by CLI persistence and native producer provenance. */
fun FoldRule.document(): Map<String, Any?> = when (this) {
    is ConstantFold -> linkedMapOf(
        ConstantFold.MATCH_KEY to mapOf("CallSite" to callSite),
        ConstantFold.ARGS_KEY to arguments.entries.sortedBy { it.key }
            .associate { (index, pattern) -> index.toString() to pattern.toDocument() },
        ConstantFold.VALUE_KEY to value.toDocument()
    )
    is FoldSites -> linkedMapOf(
        FoldSites.SELECT_KEY to select,
        FoldSites.ARGS_KEY to arguments.entries.sortedBy { it.key }
            .associate { (index, pattern) -> index.toString() to pattern.toDocument() },
        FoldSites.RECEIVER_ARGS_KEY to receiverArguments.entries.sortedBy { it.key }
            .associate { (index, pattern) -> index.toString() to pattern.toDocument() },
        FoldSites.SELECTED_KEY to selectedDocument(),
        FoldSites.PROVENANCE_KEY to provenance?.toDocument(),
        ConstantFold.VALUE_KEY to value.toDocument()
    )
}
