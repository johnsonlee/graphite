package io.johnsonlee.graphite.schema.projection

import java.io.InputStream

/** Full generated capability array for dedicated Cypher and Explore engines, including their versioned host policies. */
object LegacyProjections {
    fun openCapabilities(): InputStream = requireNotNull(javaClass.getResourceAsStream("legacy_capabilities.json")) {
        "Missing built-in projection catalogue"
    }
}
