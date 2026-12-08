package io.johnsonlee.graphite.graph

import io.johnsonlee.graphite.core.TypeDescriptor

/**
 * A graph that can say what each of its two type hierarchy tables records for a type: the types the entry lists, which
 * can be none, or null when the table has no entry for the type. [Graph.supertypes] and [Graph.subtypes] answer both of
 * those with nothing; a reader that passes a table on as it is recorded (a save, an inventory) needs them apart.
 *
 * It is a capability of its own and not a member of [Graph]: a [Graph] implementation compiled before it existed has no
 * such method to call. Such a graph, and a wrapper that delegates [Graph] alone, is read through [recordedSupertypes]
 * and [recordedSubtypes], which then answer from what [Graph] itself offers.
 */
interface TypeHierarchyEntrySource {
    /** The supertype table's entry for [typeName] as it is held; null without an entry. */
    fun supertypeEntry(typeName: String): Set<TypeDescriptor>?

    /** The subtype table's entry for [typeName] as it is held; null without an entry. */
    fun subtypeEntry(typeName: String): Set<TypeDescriptor>?
}

/**
 * What this graph records for [typeName] in its supertype table. A graph that is no [TypeHierarchyEntrySource] answers
 * the types [Graph.supertypes] lists, and null when it lists none: it cannot tell an entry that lists nothing from no
 * entry, and none is claimed for it.
 */
fun Graph.recordedSupertypes(typeName: String): Set<TypeDescriptor>? =
    if (this is TypeHierarchyEntrySource) supertypeEntry(typeName)
    else supertypes(TypeDescriptor(typeName)).toSet().takeIf { it.isNotEmpty() }

/** What this graph records for [typeName] in its subtype table, as [recordedSupertypes] answers for the other table. */
fun Graph.recordedSubtypes(typeName: String): Set<TypeDescriptor>? =
    if (this is TypeHierarchyEntrySource) subtypeEntry(typeName)
    else subtypes(TypeDescriptor(typeName)).toSet().takeIf { it.isNotEmpty() }
