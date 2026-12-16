package io.johnsonlee.graphite.ir

import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.graph.AnalysisCompleteness
import io.johnsonlee.graphite.graph.DefaultGraph
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.input.AnalysisIdentity
import io.johnsonlee.graphite.ir.v1.Chunk
import io.johnsonlee.graphite.ir.v1.FactEntry
import io.johnsonlee.graphite.ir.v1.FactFamily
import io.johnsonlee.graphite.ir.v1.FactField
import io.johnsonlee.graphite.ir.v1.FactIdentity
import io.johnsonlee.graphite.ir.v1.FactInventory
import io.johnsonlee.graphite.ir.v1.FactList
import io.johnsonlee.graphite.ir.v1.FactMap
import io.johnsonlee.graphite.ir.v1.FactNull
import io.johnsonlee.graphite.ir.v1.FactRecord
import io.johnsonlee.graphite.ir.v1.FactRecordRef
import io.johnsonlee.graphite.ir.v1.FactRole
import io.johnsonlee.graphite.ir.v1.FactType
import io.johnsonlee.graphite.ir.v1.FactValue
import java.io.ByteArrayInputStream
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNull
import kotlin.test.assertTrue

/**
 * The record reference of the fact contract: a stored reference resolves to a keyed record of its own inventory, a derived
 * one is the link this reader verifies, and a query sees both with the definition they refer to. The cases are the Rust
 * reader's (`facts_tests.rs`, `a_stored_record_reference_...` and `a_record_reference_needs_...`), so the two refuse alike.
 */
class FactRecordReferencesTest {
    private fun string(v: String) = FactValue.newBuilder().setStringValue(v).build()

    private fun int32(v: Int) = FactValue.newBuilder().setInt32Value(v).build()

    private fun named(name: String) = FactIdentity.newBuilder().setNamespace("shop").setName(name).setVersion(1).build()

    private fun role(name: String, type: FactType, key: Boolean) =
        FactRole.newBuilder().setName(name).setType(type).setIsRequired(key).setIsKey(key).build()

    private fun record(vararg fields: Pair<Int, FactValue>): FactRecord =
        FactRecord.newBuilder()
            .addAllFields(fields.map { (role, value) -> FactField.newBuilder().setRole(role).setValue(value).build() })
            .build()

    /** A reference to the order `(region, number)`. */
    private fun toOrder(region: String, number: Int): FactValue = reference(string(region), int32(number))

    /**
     * Two stored families of one inventory: `shop:order@1`, keyed by a string and an int, and `shop:shipment@1`, whose
     * `order` role refers to an order by that key.
     */
    private fun referring(reference: FactValue?): FactInventory {
        val order =
            FactFamily.newBuilder()
                .setIdentity(named("order"))
                .addRoles(role("region", FactType.FACT_TYPE_STRING, true))
                .addRoles(role("number", FactType.FACT_TYPE_INT32, true))
                .addRoles(role("total", FactType.FACT_TYPE_INT64, false))
                .addRecords(record(0 to string("eu"), 1 to int32(7), 2 to FactValue.newBuilder().setInt64Value(1200).build()))
        val shipment =
            FactFamily.newBuilder()
                .setIdentity(named("shipment"))
                .addDependencies(named("order"))
                .addRoles(role("id", FactType.FACT_TYPE_STRING, true))
                .addRoles(role("order", FactType.FACT_TYPE_RECORD_REF, false).toBuilder().setTarget(named("order")))
                .addRecords(record(*listOfNotNull(0 to string("s-1"), reference?.let { 1 to it }).toTypedArray()))
        return references(order, shipment)
    }

    /** An inventory of the contract that has the record reference. */
    private fun references(vararg families: FactFamily.Builder): FactInventory =
        FactInventory.newBuilder().setContractVersion(FACT_REFERENCE_CONTRACT_VERSION).addAllFamilies(families.map { it.build() }).build()

    private fun reference(vararg key: FactValue): FactValue =
        FactValue.newBuilder().setRecordRefValue(FactRecordRef.newBuilder().addAllKey(key.toList())).build()

    /** The shipment family with its `order` role changed. */
    private fun order(change: FactRole.Builder.() -> Unit): FactInventory = shipment { setRoles(1, getRoles(1).toBuilder().apply(change)) }

    private val held get() = referring(toOrder("eu", 7))

    private fun refused(inventory: FactInventory, problem: String) {
        val message = assertFailsWith<FactInventoryException> { FactInventories.check(inventory) { it == 1 } }.message!!
        assertTrue(problem in message, "$problem: $message")
    }

    private fun shipment(change: FactFamily.Builder.() -> Unit): FactInventory =
        held.toBuilder().setFamilies(1, held.getFamilies(1).toBuilder().apply(change)).build()

    @Test
    fun `a stored record reference names a keyed record of the same inventory`() {
        FactInventories.check(held) { true }
        assertEquals(held, FactInventories.parse(held.toByteArray()) { true })
        // An optional reference may be missing: that is no reference, not a broken one.
        FactInventories.check(referring(null)) { true }
        // The same inventory declared under the first contract, or under one this build does not know.
        refused(held.toBuilder().setContractVersion(FACT_CONTRACT_VERSION).build(), "contract version 1 does not have")
        refused(held.toBuilder().setContractVersion(3).build(), "contract version 3")
        // The record it names is not there: another key, a key of another arity, a member of another type, a null member,
        // or no reference at all where the role declares one.
        val unresolved = "does not hold what the role declares"
        refused(referring(toOrder("us", 7)), unresolved)
        refused(referring(toOrder("eu", 8)), unresolved)
        val key = FactRecordRef.newBuilder()
        refused(referring(FactValue.newBuilder().setRecordRefValue(key.clone().addKey(string("eu"))).build()), unresolved)
        val retyped = key.clone().addKey(string("eu")).addKey(FactValue.newBuilder().setInt64Value(7))
        refused(referring(FactValue.newBuilder().setRecordRefValue(retyped).build()), unresolved)
        val nullMember = key.clone().addKey(string("eu")).addKey(FactValue.newBuilder().setNullValue(FactNull.FACT_NULL))
        refused(referring(FactValue.newBuilder().setRecordRefValue(nullMember).build()), unresolved)
        refused(referring(string("eu")), unresolved)
        // Null where a reference would be: an optional single role holds it and refers to nothing; a required role does
        // not, and neither does an element of a repeated one.
        val none = FactValue.newBuilder().setNullValue(FactNull.FACT_NULL).build()
        fun order(reference: FactValue, change: FactRole.Builder.() -> Unit): FactInventory {
            val inventory = referring(reference)
            val shipments = inventory.getFamilies(1).toBuilder()
            return inventory.toBuilder().setFamilies(1, shipments.setRoles(1, shipments.getRoles(1).toBuilder().apply(change))).build()
        }
        FactInventories.check(referring(none)) { true }
        refused(order(none) { isRequired = true }, unresolved)
        FactInventories.check(order(toOrder("eu", 7)) { isRequired = true }) { true }
        val items = FactValue.newBuilder().setListValue(FactList.newBuilder().addValues(toOrder("eu", 7)).addValues(none)).build()
        refused(order(items) { isRepeated = true }, unresolved)
        refused(order(none) { isRepeated = true }, unresolved)
    }

    @Test
    fun `a record reference needs a declared stored keyed target and appears nowhere else`() {
        refused(order { clearTarget() }, "is a record reference that names no target")
        refused(
            shipment { setRoles(0, getRoles(0).toBuilder().setTarget(named("order"))) },
            "names a target but is not a record reference")
        refused(order { setIsKey(true).setIsRequired(true) }, "is a record reference and cannot be a key")
        // The target is another family this inventory stores: not the family itself, not one the inventory lacks, and not
        // a definition a reader only derives from the graph.
        val elsewhere = "is not another family of this inventory"
        refused(order { setTarget(named("shipment")) }, elsewhere)
        fun retargeted(target: FactIdentity) =
            shipment { setRoles(1, getRoles(1).toBuilder().setTarget(target)).clearDependencies().addDependencies(target) }
        refused(retargeted(named("invoice")), "depends on definitions the inventory does not hold")
        refused(retargeted(CLASS_ORIGIN_IDENTITY), elsewhere)
        refused(shipment { clearDependencies() }, "refers to a definition the family does not depend on")
        val keyless = held.getFamilies(0).toBuilder()
        for (at in 0 until keyless.rolesCount) keyless.setRoles(at, keyless.getRoles(at).toBuilder().setIsKey(false))
        refused(held.toBuilder().setFamilies(0, keyless).build(), "refers to a definition that has no key")

        // A reference where no role names its target: in a free value, and in a list or a map inside one.
        fun free(value: FactValue): FactInventory {
            val family =
                FactFamily.newBuilder()
                    .setIdentity(named("note"))
                    .addRoles(role("id", FactType.FACT_TYPE_STRING, true))
                    .addRoles(FactRole.newBuilder().setName("values").setType(FactType.FACT_TYPE_VALUE))
                    .addRecords(record(0 to string("n-1"), 1 to value))
            return references(family)
        }
        val untyped = "does not hold what the role declares"
        val reference = toOrder("eu", 7)
        refused(free(reference), untyped)
        refused(free(FactValue.newBuilder().setListValue(FactList.newBuilder().addValues(reference)).build()), untyped)
        val entry = FactEntry.newBuilder().setName("order").setValue(reference)
        refused(free(FactValue.newBuilder().setMapValue(FactMap.newBuilder().addEntries(entry)).build()), untyped)
        // A version-1 inventory holds none either, by the same check of the same values: no role of it can name a target,
        // so a reference in it is always one no role types.
        for (nested in listOf(reference, FactValue.newBuilder().setMapValue(FactMap.newBuilder().addEntries(entry)).build())) {
            refused(free(nested).toBuilder().setContractVersion(FACT_CONTRACT_VERSION).build(), untyped)
        }
    }

    @Test
    fun `a reference is read with its target and its key by name, and a list of them one by one`() {
        val shipments = held.getFamilies(1)
        val orderRoles = { identity: FactIdentity -> held.familiesList.firstOrNull { it.identity == identity }?.rolesList }
        val target = mapOf("namespace" to "shop", "name" to "order", "version" to 1L)
        assertEquals(
            listOf(mapOf("id" to "s-1", "order" to mapOf("target" to target, "key" to mapOf("region" to "eu", "number" to 7)))),
            FactInventories.rows(shipments, "g", orderRoles))
        // A repeated reference role holds a list, each element read the same way; a role that holds null reads null.
        val both = FactList.newBuilder().addValues(toOrder("eu", 7)).addValues(toOrder("eu", 7))
        val twice = FactValue.newBuilder().setListValue(both).build()
        val repeated =
            shipments.toBuilder()
                .setRoles(1, shipments.getRoles(1).toBuilder().setIsRepeated(true))
                .setRecords(0, record(0 to string("s-1"), 1 to twice))
                .build()
        FactInventories.check(held.toBuilder().setFamilies(1, repeated).build()) { true }
        // Two references are the same when their keys are: a unique role holds the same order once.
        val unique = repeated.toBuilder().setRoles(1, repeated.getRoles(1).toBuilder().setIsUnique(true)).build()
        refused(held.toBuilder().setFamilies(1, unique).build(), "does not hold what the role declares")
        val listed = FactInventories.rows(repeated, "g", orderRoles).single()["order"] as List<*>
        assertEquals(2, listed.size)
        assertEquals(mapOf("region" to "eu", "number" to 7), (listed.first() as Map<*, *>)["key"])
        val none = FactValue.newBuilder().setNullValue(FactNull.FACT_NULL).build()
        val nulled = shipments.toBuilder().setRecords(0, record(0 to string("s-1"), 1 to none))
        assertNull(FactInventories.rows(nulled.build(), "g", orderRoles).single()["order"])
    }

    @Test
    fun `an imported reference to a record keyed by a node names the node the graph numbered`() {
        // The stream numbers nodes from 0 and the graph from 1: the key a reference holds moves with the record it names.
        val site = FactFamily.newBuilder().setIdentity(named("site")).addRoles(role("node", FactType.FACT_TYPE_NODE, true))
        site.addRecords(record(0 to FactValue.newBuilder().setNodeValue(0).build()))
        val reference = reference(FactValue.newBuilder().setNodeValue(0).build())
        val note =
            FactFamily.newBuilder()
                .setIdentity(named("note"))
                .addDependencies(named("site"))
                .addRoles(role("id", FactType.FACT_TYPE_STRING, true))
                .addRoles(role("site", FactType.FACT_TYPE_RECORD_REF, false).toBuilder().setTarget(named("site")))
                .addRecords(record(0 to string("n-1"), 1 to reference))
        val facts = references(site, note)
        val stream =
            IrStream().header(version = IR_EXTENDED_SCHEMA_VERSION)
                .node(0) { setIntConstant(io.johnsonlee.graphite.ir.v1.IntConstant.newBuilder().setValue(7)) }
                .chunk(Chunk.newBuilder().setFacts(facts).build())
                .bytes()
        val graph = IrReader(DefaultGraph.Builder()).read(ByteArrayInputStream(stream)).first
        val stored = FactInventories.storedFamilies(graph).single { it.identity == named("note") }
        val key = stored.getRecords(0).getFields(1).value.recordRefValue.getKey(0).nodeValue
        assertEquals(1, key)
        assertTrue(graph.node(NodeId(key)) != null)
        // The definition of a stored family is read without its records, and one the graph does not hold is none.
        assertEquals(FactDefinition(stored.rolesList, listOf(named("site"))), FactDefinitions.of(graph, named("note")))
        assertNull(FactDefinitions.of(graph, named("absent")))
    }

    private fun duplicates(origins: Map<String, String>): Graph {
        val recorded =
            linkedMapOf(
                "org.slf4j.Logger" to listOf("lib/slf4j-api-2.jar", "lib/a-shaded.jar"),
                "com.acme.App" to listOf("BOOT-INF/classes/", "lib/acme-old.jar"),
                "com.acme.Util" to listOf("lib/z.jar", "lib/y.jar"))
        val builder = DefaultGraph.Builder()
        builder.setAnalysisCompleteness(AnalysisCompleteness(AnalysisIdentity(), emptyMap(), emptyMap(), emptyMap(), recorded))
        for ((className, origin) in origins) builder.addClassOrigin(className, origin)
        return builder.build()
    }

    @Test
    fun `a duplicate class refers to its recorded origin exactly when that origin is one of its sources`() {
        // The origins the same graph recorded: the last of App's sources, an archive that is not among Logger's, and none
        // for Util.
        val graph = duplicates(mapOf("com.acme.App" to "lib/acme-old.jar", "org.slf4j.Logger" to "lib/logback.jar"))
        val family = FactInventories.derivedFamily(graph, DUPLICATE_CLASS_IDENTITY)!!
        val rows = FactInventories.rows(family, "g")
        assertEquals(listOf("com.acme.App", "com.acme.Util", "org.slf4j.Logger"), rows.map { it["class"] })
        // Only the record whose recorded origin is one of its sources refers to it, wherever it stands in the list, and
        // the reference is the key of that origin record with the definition it belongs to.
        val origin = mapOf("namespace" to "graphite", "name" to "class-origin", "version" to 1L)
        assertEquals(mapOf("target" to origin, "key" to mapOf("class" to "com.acme.App")), rows[0]["class_origin"])
        assertEquals(listOf("BOOT-INF/classes/", "lib/acme-old.jar"), rows[0]["sources"])
        for (unlinked in rows.drop(1)) assertTrue("class_origin" !in unlinked, "$unlinked")
        // The key it holds is the key of a record the origin family of the same graph has.
        val origins = FactInventories.rows(FactInventories.derivedFamily(graph, CLASS_ORIGIN_IDENTITY)!!, "g")
        assertEquals(listOf("lib/acme-old.jar"), origins.filter { it["class"] == "com.acme.App" }.map { it["origin"] })
        // The definition says what the role refers to, and the family depends on it for that.
        val role = family.getRoles(2)
        assertEquals(FactType.FACT_TYPE_RECORD_REF, role.type)
        assertTrue(!role.isRequired && !role.isKey && !role.isRepeated)
        assertEquals(CLASS_ORIGIN_IDENTITY, role.target)
        assertEquals(listOf(CLASS_ORIGIN_IDENTITY), family.dependenciesList)
        val defined = FactDefinition(DUPLICATE_CLASS_ROLES, listOf(CLASS_ORIGIN_IDENTITY))
        assertEquals(defined, FactDefinitions.of(graph, DUPLICATE_CLASS_IDENTITY))
        assertEquals(FactDefinition(CLASS_ORIGIN_ROLES, emptyList()), FactDefinitions.of(graph, CLASS_ORIGIN_IDENTITY))
        // A graph that recorded no origin links nothing and lists the same classes.
        val bare = FactInventories.rows(FactInventories.derivedFamily(duplicates(emptyMap()), DUPLICATE_CLASS_IDENTITY)!!, "g")
        assertEquals(3, bare.size)
        assertTrue(bare.none { "class_origin" in it })
    }
}
