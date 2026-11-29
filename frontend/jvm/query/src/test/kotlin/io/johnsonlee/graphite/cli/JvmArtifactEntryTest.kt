package io.johnsonlee.graphite.cli

import io.johnsonlee.graphite.cypher.CypherExecutor
import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.schema.DefinitionId
import io.johnsonlee.graphite.schema.FactDataset
import io.johnsonlee.graphite.schema.FactValue
import io.johnsonlee.graphite.schema.InputContentDigest
import io.johnsonlee.graphite.schema.RecordRef
import io.johnsonlee.graphite.webgraph.GraphStore
import java.io.ByteArrayOutputStream
import java.nio.file.Files
import java.nio.file.Path
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream
import javax.tools.ToolProvider
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertTrue
import picocli.CommandLine

class JvmArtifactEntryTest {
    private fun zip(vararg entries: Pair<String, ByteArray>): ByteArray {
        val out = ByteArrayOutputStream()
        ZipOutputStream(out).use { z ->
            for ((path, bytes) in entries) {
                z.putNextEntry(ZipEntry(path))
                z.write(bytes)
                z.closeEntry()
            }
        }
        return out.toByteArray()
    }

    private fun compile(root: Path, name: String, expression: String = "String.valueOf(7)"): ByteArray {
        val source = root.resolve("$name.java")
        Files.writeString(source, "package sample; public class $name { public String run(){return $expression;} }")
        assertEquals(0, ToolProvider.getSystemJavaCompiler().run(null, null, null, "-d", root.toString(), source.toString()))
        return Files.readAllBytes(root.resolve("sample/$name.class"))
    }

    private fun FactDataset.rows(name: String) = records(DefinitionId("graphite.jvm", name, "1")).toList()
    private fun text(value: String) = FactValue.Text(value)
    private fun ref(value: FactValue?): RecordRef = (value as FactValue.Ref).reference

    @Test
    fun packagedInputsKeepOccurrenceAndContentIndependentAfterSave() {
        val root = Files.createTempDirectory("graphite-archive-entries")
        try {
            val first = zip("sample/First.class" to compile(root, "First"), "first.properties" to "x=1".toByteArray())
            val second = zip("sample/Second.class" to compile(root, "Second"))
            val app = compile(root, "Api")
            val name = "sample/Api.class"
            val shared = "deps.jar"
            val idx = "BOOT-INF/classpath.idx"
            val j1 = "BOOT-INF/lib/one/$shared"
            val j2 = "BOOT-INF/lib/two/$shared"
            val j3 = "BOOT-INF/lib/three/$shared"
            val archive = root.resolve("app.jar")
            Files.write(archive, zip("BOOT-INF/classes/" to byteArrayOf(), "BOOT-INF/classes/$name" to app,
                j1 to first, j2 to second, j3 to first, idx to "- \"$j2\"\n- \"$j1\"\n- \"$j3\"\n".toByteArray()))
            val saved = root.resolve("spring")
            assertEquals(0, CommandLine(BuildCommand()).execute(archive.toString(), "--include-libs", "-o", saved.toString()))
            GraphStore.openDataset(saved).use { snapshot ->
                val data = assertNotNull(snapshot.facts)
                val ordered = (data.rows("ResolutionContext").single().roles.getValue("inputs") as FactValue.ListValue).values
                val origins = data.rows("ResolutionInputOrigin").associateBy { ref(it.roles["input"]) }
                val members = ordered.map { origins.getValue(ref(it)) }
                assertEquals(listOf("BOOT-INF/classes/", j2, j1, j3).map(::text), members.map { it.roles["member_path"] })
                assertEquals(listOf(null, 3u, 2u, 4u), members.map { (it.roles["zip_ordinal"] as? FactValue.U32)?.value })
                assertEquals(members[2].roles["content"], members[3].roles["content"])
                assertTrue(members[1].roles["content"] != members[2].roles["content"])
                val container = data.rows("ArtifactContent").single { it.roles["sha256"] == text(InputContentDigest.sha256(archive)) }
                assertTrue(members.all { ref(it.roles["container"]) == container.reference })
                assertEquals(text("file-bytes-v1"), container.roles["domain"])
                val contents = data.rows("ArtifactContent").associateBy { it.reference }
                assertEquals(text("jvm-directory-tree-v1"), contents.getValue(ref(members[0].roles["content"])).roles["domain"])
                val headers = data.rows("ClassDeclaration").associateBy { it.roles["binary_name"] }
                assertEquals(members[1].roles["input"], headers.getValue(text("sample.Second")).roles["origin"])
                assertEquals(members[2].roles["input"], headers.getValue(text("sample.First")).roles["origin"])
            }

            val aar = root.resolve("library.aar")
            Files.write(aar, zip("AndroidManifest.xml" to "<manifest/>".toByteArray(), "classes.jar" to zip(name to app),
                "libs/deps.jar" to first, "res/raw/readme.txt" to "asset".toByteArray()))
            checkAar(root, aar, false)
            checkAar(root, aar, true)
            checkAar(root, aar, true, "unrelated.jar")
        } finally {
            root.toFile().deleteRecursively()
        }
    }

    @Test
    fun classpathWinnerChangesBothSavedOriginAndCallBody() {
        val root = Files.createTempDirectory("graphite-archive-winner")
        try {
            val path = "sample/Winner.class"
            val left = "BOOT-INF/lib/left/shared.jar"
            val right = "BOOT-INF/lib/right/shared.jar"
            val a = zip(path to compile(root, "Winner", "String.valueOf(7)"))
            val b = zip(path to compile(root, "Winner", "Integer.toString(7)"))
            for ((first, second) in listOf(left to right, right to left)) {
                val archive = root.resolve("app.jar")
                val idx = "- \"$first\"\n- \"$second\"\n"
                Files.write(archive, zip("BOOT-INF/classes/" to byteArrayOf(), left to a, right to b,
                    "BOOT-INF/classpath.idx" to idx.toByteArray()))
                val out = root.resolve(if (first == left) "left" else "right")
                assertEquals(0, CommandLine(BuildCommand()).execute(archive.toString(), "--include-libs", "--lib-filter",
                    "shared.jar", "--dependency-artifacts", "shared.jar", "-o", out.toString()))
                GraphStore.openDataset(out).use { snapshot ->
                    val data = assertNotNull(snapshot.facts)
                    val header = data.rows("ClassDeclaration").single()
                    val origin = data.rows("ResolutionInputOrigin").single { it.roles["input"] == header.roles["origin"] }
                    assertEquals(text(first), origin.roles["member_path"])
                    val input = data.rows("ResolutionInput").single { it.reference == ref(origin.roles["input"]) }
                    assertEquals(text("shared.jar"), input.roles["source"])
                    val result = CypherExecutor(snapshot.graph).execute("MATCH (n:CallSiteNode {caller_name: 'run'}) " +
                        "RETURN DISTINCT n.callee_name AS callee")
                    assertEquals(listOf(mapOf("callee" to if (first == left) "valueOf" else "toString")), result.rows)
                }
            }
        } finally {
            root.toFile().deleteRecursively()
        }
    }

    private fun checkAar(root: Path, aar: Path, libs: Boolean, filter: String = "deps.jar") {
        val selected = libs && filter == "deps.jar"
        val saved = root.resolve("aar-$libs-$filter")
        val options = mutableListOf(aar.toString(), "-o", saved.toString())
        if (libs) options += listOf("--include-libs", "--lib-filter", filter)
        assertEquals(0, CommandLine(BuildCommand()).execute(*options.toTypedArray()))
        GraphStore.openDataset(saved).use { snapshot ->
            val data = assertNotNull(snapshot.facts)
            val members = data.rows("ResolutionInputOrigin")
            assertEquals((if (selected) listOf("classes.jar", "libs/deps.jar") else listOf("classes.jar")).map(::text),
                members.map { it.roles["member_path"] })
            assertEquals((if (selected) setOf("sample.Api", "sample.First") else setOf("sample.Api")).map(::text).toSet(),
                data.rows("ClassDeclaration").map { it.roles["binary_name"] }.toSet())
            assertTrue(snapshot.graph.nodes(CallSiteNode::class.java).any { it.caller.name == "run" && it.callee.name == "valueOf" })
            assertEquals("asset", snapshot.graph.resources.open("res/raw/readme.txt").bufferedReader().use { it.readText() })
            assertEquals(selected, snapshot.graph.resources.list("first.properties").any())
        }
    }
}
