package io.johnsonlee.graphite.sootup

import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.input.ResourceAccessor
import io.johnsonlee.graphite.input.EmptyResourceAccessor
import io.johnsonlee.graphite.schema.FactEmitter
import io.johnsonlee.graphite.schema.RecordRef
import sootup.core.model.SootMethod
import java.text.MessageFormat

/**
 * Context provided to [GraphiteExtension] implementations during class processing.
 */
class GraphiteContext(
    private val methodDescriptorFactory: (SootMethod) -> MethodDescriptor,
    private val logger: (String) -> Unit,
    val resources: ResourceAccessor = EmptyResourceAccessor
) {
    /** Present when the caller requested a fact-producing build. */
    var facts: FactEmitter? = null
        internal set

    /** Concrete JVM resolution view for framework facts emitted by this visitor. */
    var resolutionContext: RecordRef? = null
        internal set

    /**
     * Convert a SootUp method to a Graphite [MethodDescriptor].
     */
    fun toMethodDescriptor(method: SootMethod): MethodDescriptor = methodDescriptorFactory(method)

    /**
     * Log a message via the configured verbose logger.
     * Supports [MessageFormat] placeholders: `{0}`, `{1}`, etc.
     */
    fun log(message: String, vararg args: Any?) {
        logger(if (args.isEmpty()) message else MessageFormat.format(message, *args))
    }
}
