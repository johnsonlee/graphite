package it.unimi.dsi.webgraph

import it.unimi.dsi.fastutil.longs.LongBigArrayBigList
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith

internal class SequentialOffsetsTest {
    @Test
    fun `mixed reads preserve values and sequential cursor position`() {
        val original = LongBigArrayBigList().apply {
            add(11L)
            add(29L)
            add(47L)
            add(83L)
        }
        val offsets = GraphiteDegreePrefix.SequentialOffsets(original)
        assertEquals(4L, offsets.size64())
        for (index in listOf(0L, 0L, 3L, 1L, 0L, 2L, 3L, 1L, 3L)) {
            assertEquals(original.getLong(index), offsets.getLong(index), "index=$index")
        }
        assertFailsWith<IndexOutOfBoundsException> { offsets.getLong(4L) }
        assertFailsWith<IndexOutOfBoundsException> { offsets.getLong(-1L) }
        assertEquals(11L, offsets.getLong(0L))
        assertEquals(4L, offsets.size64())
    }

    @Test
    fun `empty offsets retain list bounds`() {
        val offsets = GraphiteDegreePrefix.SequentialOffsets(LongBigArrayBigList())
        assertEquals(0L, offsets.size64())
        assertFailsWith<IndexOutOfBoundsException> { offsets.getLong(0L) }
        assertFailsWith<IndexOutOfBoundsException> { offsets.getLong(-1L) }
    }
}
