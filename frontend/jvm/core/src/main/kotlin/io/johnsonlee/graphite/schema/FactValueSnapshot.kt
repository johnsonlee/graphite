package io.johnsonlee.graphite.schema

import java.util.Collections

private fun <T> List<T>.frozen(): List<T> = Collections.unmodifiableList(ArrayList(this))
private fun <K, V> Map<K, V>.frozen(): Map<K, V> = Collections.unmodifiableMap(LinkedHashMap(this))

internal fun FactValue.frozenValue(): FactValue = when (this) {
    is FactValue.Record -> copy(fields = fields.mapValues { it.value.frozenValue() }.frozen())
    is FactValue.ListValue -> copy(values = values.map { it.frozenValue() }.frozen())
    is FactValue.ListTree -> copy(tokens = tokens.map {
        if (it is TreeToken.Leaf) it.copy(value = it.value.frozenValue()) else it
    }.frozen())
    else -> this
}
