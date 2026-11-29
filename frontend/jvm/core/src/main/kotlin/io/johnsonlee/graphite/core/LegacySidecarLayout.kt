// Generated from schema/legacy-sidecars.json by schema/generate_legacy_nodes.py.
package io.johnsonlee.graphite.core

/** Physical constants shared with the native sidecar reader. */
object LegacySidecarLayout {
    const val GRR_MAGIC = 0x47525200
    const val GRR_VERSION = 1
    const val GRD_MAGIC = 0x47524400
    const val GRD_VERSION = 1
    const val GTY_INLINE = 0x47545901
    const val GTY_DICTIONARY = 0x47545902
    const val GTY_SHARED = 0x47545903
    const val GTY_STRUCTURAL = 0x47545904
    const val GTY_ERASED = 0x47545905
    const val GCP_MAGIC = 0x47435000
    const val GCP_VERSION = 1
    const val GTY_TYPE_MIN_BYTES = 24
    const val GTY_NAME_OFFSET = 4
    const val GTY_REFERENCES_OFFSET = 12
    const val GTY_ARGUMENTS_OFFSET = 20
    const val GTY_TYPE_SCOPE_TARGET_OFFSET = 6
    const val GTY_SCOPE_TAG_OFFSET = 2
    const val GTY_VARIANCE_OFFSET = 1
    const val WRITE_STRIDE = 3
    const val WRITE_STATEMENT_ORDINAL = 0
    const val WRITE_LOCAL = 1
    const val WRITE_CONSTANT = 2
}
