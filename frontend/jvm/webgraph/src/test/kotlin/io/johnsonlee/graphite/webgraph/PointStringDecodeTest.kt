package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.StringConstant
import io.johnsonlee.graphite.core.TypeDescriptor
import io.johnsonlee.graphite.graph.DefaultGraph
import java.util.concurrent.CyclicBarrier
import java.util.concurrent.Executors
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

    @Test
    fun `overlapping reads reuse four distinct views and never retain an overflow view`() {
        val reader = StringTable.PointReader(StringTable.build(listOf("value"), folder.newFolder().toPath()))
        val first = borrow(reader, 5)
        val next = borrow(reader, 5)
        for (views in listOf(first, next)) {
            for (i in views.indices) for (j in 0 until i) assertNotSame(views[i], views[j])
        }
        repeat(4) { assertSame(first[it], next[it]) }
        assertNotSame(first.last(), next.last())
        // A different worker can reuse the first slot when the previous borrower has finished.
        val read = FutureTask { reader.read { it } }
        Thread(read).start()
        assertSame(first.first(), read.get(10, TimeUnit.SECONDS))
    }

    @Test
    fun `workers prefer their own point decoder after contention and share until then`() {
        val reader = StringTable.PointReader(StringTable.build(listOf("shared.終"), folder.newFolder().toPath()))
        val workers = List(4) { Executors.newSingleThreadExecutor() }
        fun read(index: Int): StringTable = workers[index].submit<StringTable> {
            reader.read { view ->
                assertEquals("shared.終", view.get(0))
                view
            }
        }.get(10, TimeUnit.SECONDS)

        try {
            assertSame(read(0), read(1))
            reader.read { held ->
                assertNotSame(held, read(2))
                assertEquals("shared.終", held.get(0))
            }
            // Issue calls in sequence so every slot is free when each worker chooses a decoder.
            val views = workers.indices.map(::read)
            for (i in views.indices) {
                for (j in 0 until i) assertNotSame(views[i], views[j])
            }
            for (i in views.indices.reversed()) assertSame(views[i], read(i))
        } finally {
            workers.forEach { it.shutdownNow() }
        }
    }

    @Test
    fun `a failed read returns its view but an oversized read drops only its own view`() {
        val long = "終".repeat(4097)
        val reader = StringTable.PointReader(StringTable.build(listOf("a", long), folder.newFolder().toPath()))
        val before = borrow(reader, 4)
        reader.read { outer ->
            assertFailsWith<IndexOutOfBoundsException> { reader.read { it.get(2) } }
            reader.read { inner ->
                assertSame(before[1], inner)
                assertEquals(long, inner.get(1))
            }
            assertEquals("a", outer.get(0))
        }
        val after = borrow(reader, 4)
        assertNotSame(before[1], after[1])
        for (i in listOf(0, 2, 3)) assertSame(before[i], after[i])
    }

    @Test
    fun `closing with every slot borrowed prevents refilling any slot`() {
        val reader = StringTable.PointReader(StringTable.build(listOf("a"), folder.newFolder().toPath()))
        val borrowed = borrow(reader, 4) {
            reader.close()
            reader.close()
        }
        val after = borrow(reader, 4)
        for (view in after) for (original in borrowed) assertNotSame(original, view)
        for (view in borrow(reader, 4)) for (original in after) assertNotSame(original, view)
    }

    // Keep the outer views on loan until the innermost read completes. Only compare identities afterward.
    private fun borrow(reader: StringTable.PointReader, depth: Int, action: () -> Unit = {}): List<StringTable> =
        reader.read { view ->
            val saved = view.get(0)
            if (depth == 1) action()
            val nested = if (depth > 1) borrow(reader, depth - 1, action) else emptyList()
            assertSame(saved, view.get(0))
            listOf(view) + nested
        }
}
