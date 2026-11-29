package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.schema.qualification.Item
import io.johnsonlee.graphite.schema.qualification.QualificationInventory
import io.johnsonlee.graphite.schema.qualification.QualificationWire
import java.io.DataOutputStream
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.StandardOpenOption.CREATE_NEW
import java.security.DigestOutputStream

internal class QualificationSubmission(initial: QualificationInventory, val path: Path) : AutoCloseable {
    private val version = initial.version
    private val budget = QualificationBudget(initial.counts)
    val inventory get() = QualificationInventory(version, budget.declared)

    fun extend(additional: QualificationInventory) {
        require(additional.version == version) { "Qualification version mismatch" }
        budget.extend(additional.counts)
    }

    private val digest = factDigest()
    private val output = DataOutputStream(DigestOutputStream(Files.newOutputStream(path, CREATE_NEW).buffered(), digest))

    fun append(item: Item) {
        val bytes = canonicalBytes(QualificationWire.item(item))
        budget.consume(item)
        output.writeInt(bytes.size)
        output.write(bytes)
    }
    fun seal(): FactSeal {
        require(budget.total == 0uL) { "Missing qualification submissions" }
        close()
        return FactSeal(Files.size(path), digest.digest().factHex())
    }
    override fun close() = output.close()
}
