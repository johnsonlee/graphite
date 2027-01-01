package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.StringConstant
import io.johnsonlee.graphite.core.TypeDescriptor
import io.johnsonlee.graphite.graph.DefaultGraph
import java.util.concurrent.CyclicBarrier
import java.util.concurrent.FutureTask
import java.util.concurrent.TimeUnit
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNotSame
import kotlin.test.assertSame
import org.junit.Rule
import org.junit.rules.TemporaryFolder

class PointStringDecodeTest {
    @get:Rule val folder = TemporaryFolder()

    @Test
    fun `closing during a point read releases retained values and prevents later publication`() {
        val text = "shared.变量"
        val reader = StringTable.PointReader(StringTable.build(listOf(text), folder.newFolder().toPath()))
        val other = StringTable.PointReader(StringTable.build(listOf("different"), folder.newFolder().toPath()))
        val first = reader.read { view ->
            val saved = view.get(0)
            assertEquals("different", other.read { it.get(0) })
            assertEquals(text, saved)
            reader.close()
            assertSame(saved, view.get(0))
            saved
        }
        val second = reader.read { it.get(0) }
        assertEquals(text, second)
        assertNotSame(first, second)
        assertNotSame(second, reader.read { it.get(0) })
    }

    @Test
    fun `point decoder keeps only short immutable values and checks the full id on a hit`() {
        val values = List(64) { id -> id.toString().padStart(2, '0') + "終".repeat(if (id == 1) 127 else 126) }
        val reader = StringTable.PointReader(StringTable.build(values, folder.newFolder().toPath()))
        val first = reader.read { it.get(0) }
        assertEquals(values.first(), first)
        reader.read { view ->
            assertSame(first, view.get(0))
            val long = view.get(1)
            assertEquals(values[1], long)
            assertNotSame(long, view.get(1))
            assertFailsWith<IndexOutOfBoundsException> { view.get(-32) }
            assertFailsWith<IndexOutOfBoundsException> { view.get(values.size) }
            assertSame(first, view.get(0))
            assertEquals(values[32], view.get(32))
            assertEquals(values.first(), view.get(0))
            assertNotSame(first, view.get(0))
        }
        assertEquals(values.first(), first)
    }

    @Test
    fun `point reads reuse small scratch space and discard oversized buffers`() {
        val long = "z".repeat(4097)
        val table = StringTable.build(listOf("a", long), folder.newFolder().toPath())
        val reader = StringTable.PointReader(table)
        // Compare the borrowed views by identity only. All decoding stays inside the callback.
        val small = reader.read { view ->
            assertEquals("a", view.get(0))
            view
        }
        reader.read { view ->
            assertSame(small, view)
            assertEquals(long, view.get(1))
        }
        reader.read { view ->
            assertNotSame(small, view)
            assertEquals("a", view.get(0))
        }
    }

    @Test
    fun `independent concurrent mapped reads preserve short long and non ASCII strings`() {
        val values = listOf("", "a", "é\u0000終", "😀", "prefix".repeat(1024), "prefix", "\uD800", "z")
        val owner = TypeDescriptor("example.调用者")
        val caller = MethodDescriptor(owner, "source", listOf(owner, TypeDescriptor("int")), owner)
        val callee = MethodDescriptor(TypeDescriptor("example.Target"), "sink", emptyList(), TypeDescriptor("void"))
        val call = CallSiteNode(NodeId(values.size), caller, callee, 10, null, emptyList())
        val builder = DefaultGraph.Builder()
        values.forEachIndexed { i, text -> builder.addNode(StringConstant(NodeId(i), text)) }
        val dir = folder.newFolder().toPath()
        GraphStore.save(builder.addNode(call).build(), dir)
        val graph = GraphStore.loadMapped(dir) as MappedWebGraphBackedGraph
        try {
            val barrier = CyclicBarrier(4)
            val readers = List(4) { reader ->
                FutureTask {
                    barrier.await(10, TimeUnit.SECONDS)
                    repeat(16) { pass ->
                        val saved = graph.node(call.id) as CallSiteNode
                        for (i in values.indices) {
                            val index = (i + pass + reader) % values.size
                            assertEquals(values[index], (graph.node(NodeId(index)) as StringConstant).value)
                        }
                        assertEquals(caller, saved.caller)
                        assertEquals(callee, saved.callee)
                    }
                }
            }
            readers.forEach { Thread(it).start() }
            readers.forEach { it.get(20, TimeUnit.SECONDS) }
            val idle = graph.context.pointReader.read { it }
            graph.close()
            assertNotSame(idle, graph.context.pointReader.read { it })
        } finally {
            graph.close()
        }
    }

    @Test
    fun `nested reads and invalid indices preserve the next decoded value`() {
        val values = listOf("", "first", "first-long", "終")
        val table = StringTable.build(values, folder.newFolder().toPath())
        val reader = StringTable.PointReader(table)
        for (id in listOf(-1, values.size)) {
            assertFailsWith<IndexOutOfBoundsException> { reader.read { it.get(id) } }
            reader.read { outer ->
                val saved = outer.get(2)
                assertEquals("終", reader.read { it.get(3) })
                assertEquals("", outer.get(0))
                assertEquals("first-long", saved)
            }
        }
    }
}
