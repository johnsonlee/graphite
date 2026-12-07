package io.johnsonlee.graphite.graph

/**
 * A graph that holds a fact inventory: families of facts no node kind, edge family or metadata section models, as a serialized
 * `FactInventory` message of `ir/graphite_facts.proto`. The graph carries the bytes it was given and a save writes them as they
 * are; reading them is the IR module's work, so that the proto stays the one definition of what they hold.
 *
 * The bytes are those of the message as the importer serialized it after checking it. That keeps every record, role and value
 * of the producer's message; it need not be the byte sequence the producer wrote.
 */
interface FactInventorySource {
    /**
     * The serialized inventory, or null for a graph that holds none. Each call returns a copy: the graph's own bytes cannot be
     * changed through it.
     */
    fun factInventory(): ByteArray?
}

/**
 * A graph builder that can keep a fact inventory for the graph it builds. It is a capability beside [FullGraphBuilder], not a
 * part of it: a builder written before inventories existed still builds every graph that holds none, and an importer refuses
 * to hand an inventory to a builder that could only drop it.
 */
interface FactInventorySink {
    /**
     * Record the graph's inventory, a serialized `FactInventory`. The builder keeps a copy. The bytes are not read here; a
     * save checks them against the contract and the graph before it writes anything.
     */
    fun setFactInventory(inventory: ByteArray)
}
