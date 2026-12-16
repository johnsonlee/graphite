package io.johnsonlee.graphite.ir

import com.google.protobuf.UnknownFieldSet
import io.johnsonlee.graphite.ir.v1.Frontend
import io.johnsonlee.graphite.ir.v1.Header
import io.johnsonlee.graphite.ir.v1.Source
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

/**
 * What a saved graph keeps of the header of the stream it was imported from: the fields the header records portably, each
 * as written and with the presence it had, and nothing of the machine the frontend ran on.
 */
class ImportSourceTest {
    private fun header(describe: Header.Builder.() -> Unit): Header =
        Header.newBuilder()
            .setSchemaVersion(IR_SCHEMA_VERSION)
            .setLanguage("swift")
            .setFrontend(Frontend.newBuilder().setName("graphite-frontend-apple").setVersion("0.1.0"))
            .apply(describe)
            .build()

    @Test
    fun `the portable fields are kept as written, and the paths, other options and unknown fields are not`() {
        val unknown = UnknownFieldSet.newBuilder().addField(99, UnknownFieldSet.Field.newBuilder().addVarint(7).build()).build()
        // The shape the Apple frontend writes: an input path, an index store, resource bundles and counts beside the
        // one option a consumer is told to read.
        val kept =
            ImportSource.portable(
                header {
                    setSource(Source.newBuilder().setKind("swiftpm").setPath("/Users/someone/AcmeShop").setDigest("0af3"))
                    putOptions("index_store", "/Users/someone/AcmeShop/.build/index/store")
                    putOptions("resource_bundles", "[\"/Users/someone/AcmeShop/.build/Shop.bundle\"]")
                    putOptions("files", "12")
                    putOptions("source_dataflow", "bound-parameters,direct-call-returns")
                    setFrontend(Frontend.newBuilder().setName("graphite-frontend-apple").setVersion("0.1.0").setUnknownFields(unknown))
                    setUnknownFields(unknown)
                })
        // Written out by hand: exactly these fields.
        val expected =
            Header.newBuilder()
                .setSchemaVersion(IR_SCHEMA_VERSION)
                .setLanguage("swift")
                .setFrontend(Frontend.newBuilder().setName("graphite-frontend-apple").setVersion("0.1.0"))
                .setSource(Source.newBuilder().setKind("swiftpm").setDigest("0af3"))
                .putOptions("source_dataflow", "bound-parameters,direct-call-returns")
                .build()
        assertEquals(expected, kept)
        assertEquals("", kept.source.path)
        assertEquals(setOf("source_dataflow"), kept.optionsMap.keys)
        assertTrue(kept.unknownFields.asMap().isEmpty() && kept.frontend.unknownFields.asMap().isEmpty())
        // Nothing of the machine the frontend ran on, anywhere in the bytes.
        assertFalse("someone" in kept.toByteString().toStringUtf8())
    }

    @Test
    fun `presence, the schema version and awkward values survive as they were`() {
        // Only a language: no frontend, no source, no option. They read back as unset, not as empty answers.
        val bare = ImportSource.portable(Header.newBuilder().setSchemaVersion(IR_EXTENDED_SCHEMA_VERSION).setLanguage("objc").build())
        assertEquals(IR_EXTENDED_SCHEMA_VERSION, bare.schemaVersion)
        assertFalse(bare.hasFrontend() || bare.hasSource())
        assertEquals(0, bare.optionsCount)
        // A header that says nothing at all keeps nothing.
        assertEquals(Header.getDefaultInstance(), ImportSource.portable(Header.getDefaultInstance()))
        // A source the frontend set without a digest is a source without a digest; an option set to nothing is set.
        val empty =
            ImportSource.portable(
                header {
                    setSource(Source.newBuilder().setKind("index-store").setPath("/tmp/x"))
                    putOptions("source_dataflow", "")
                })
        assertTrue(empty.hasSource())
        assertEquals("", empty.source.digest)
        assertTrue(empty.containsOptions("source_dataflow"))
        // Line breaks, spaces, other scripts and a digest of any shape are the frontend's: an import accepts them, and
        // they stay as they are. The digest's algorithm is not this build's to name.
        val awkward =
            ImportSource.portable(
                header {
                    setLanguage("目标 C\n")
                    setFrontend(Frontend.newBuilder().setName("my frontend\r\n@seal 00").setVersion(" 1.0 "))
                    setSource(Source.newBuilder().setKind("x").setDigest("sha256:AbC= not hex\n"))
                    putOptions("source_dataflow", "two\nlines")
                })
        assertEquals("目标 C\n", awkward.language)
        assertEquals("my frontend\r\n@seal 00", awkward.frontend.name)
        assertEquals(" 1.0 ", awkward.frontend.version)
        assertEquals("sha256:AbC= not hex\n", awkward.source.digest)
        assertEquals("two\nlines", awkward.getOptionsOrThrow("source_dataflow"))
        // Selecting again changes nothing.
        assertEquals(awkward, ImportSource.portable(awkward))
    }
}
