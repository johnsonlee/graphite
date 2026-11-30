// Generated from schema/legacy-values.json by schema/generate_legacy_nodes.py.
@file:Suppress("MagicNumber") // Legacy field widths and the version introducing lists.

package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.EnumValueReference
import io.johnsonlee.graphite.core.LegacyValueTags
import java.io.DataInput
import java.io.DataOutputStream

private fun writeGraphValueLeaf(dos: DataOutputStream, value: Any?, strings: StringTable) {
    when (value) {
        is Int -> {
            dos.writeByte(LegacyValueTags.VAL_INT)
            dos.writeInt(value)
        }
        is Long -> {
            dos.writeByte(LegacyValueTags.VAL_LONG)
            dos.writeLong(value)
        }
        is String -> {
            dos.writeByte(LegacyValueTags.VAL_STRING)
            dos.writeInt(strings.indexOf(value))
        }
        is Float -> {
            dos.writeByte(LegacyValueTags.VAL_FLOAT)
            dos.writeFloat(value)
        }
        is Double -> {
            dos.writeByte(LegacyValueTags.VAL_DOUBLE)
            dos.writeDouble(value)
        }
        is Boolean -> {
            dos.writeByte(LegacyValueTags.VAL_BOOLEAN)
            dos.writeBoolean(value)
        }
        null -> {
            dos.writeByte(LegacyValueTags.VAL_NULL)
        }
        is EnumValueReference -> {
            dos.writeByte(LegacyValueTags.VAL_ENUM_REF)
            dos.writeInt(strings.indexOf(value.enumClass))
            dos.writeInt(strings.indexOf(value.enumName))
        }
        else -> {
            dos.writeByte(LegacyValueTags.VAL_STRING)
            dos.writeInt(strings.indexOf(value.toString()))
        }
    }
}

private class LegacyValueWriteFrame(val values: Iterator<*>, val owner: List<*>?)

internal fun writeGraphValue(dos: DataOutputStream, value: Any?, strings: StringTable) {
    if (value !is List<*>) {
        writeGraphValueLeaf(dos, value, strings)
        return
    }
    val pending = java.util.ArrayDeque<LegacyValueWriteFrame>()
    val active = java.util.IdentityHashMap<List<*>, Boolean>()
    pending.addLast(LegacyValueWriteFrame(listOf(value).iterator(), null))
    while (pending.isNotEmpty()) {
        val frame = pending.peekLast()
        if (!frame.values.hasNext()) {
            pending.removeLast().owner?.let { active.remove(it) }
            continue
        }
        val current = frame.values.next()
        if (current is List<*>) {
            require(active.put(current, true) == null) { "Cyclic legacy list value" }
            dos.writeByte(LegacyValueTags.VAL_LIST)
            dos.writeInt(current.size)
            pending.addLast(LegacyValueWriteFrame(current.iterator(), current))
        } else {
            writeGraphValueLeaf(dos, current, strings)
        }
    }
}

private class LegacyValueListFrame(val expected: Int, val values: ArrayList<Any?>)

internal fun readGraphValue(dis: DataInput, strings: StringTable, formatVersion: Int): Any? {
    var tag = dis.readByte().toInt()
    if (tag != LegacyValueTags.VAL_LIST) return readGraphValueLeaf(tag, dis, strings)
    val pending = java.util.ArrayDeque<LegacyValueListFrame>()
    while (true) {
        var value: Any?
        if (tag == LegacyValueTags.VAL_LIST) {
            require(formatVersion >= 2) {
                "Encountered list value in GraphStore format version $formatVersion. Re-save the graph with a current Graphite build."
            }
            val size = dis.readInt()
            require(size >= 0) { "Illegal Capacity: $size" }
            val values = ArrayList<Any?>()
            if (size > 0) {
                pending.addLast(LegacyValueListFrame(size, values))
                tag = dis.readByte().toInt()
                continue
            }
            value = values
        } else {
            value = readGraphValueLeaf(tag, dis, strings)
        }
        while (pending.isNotEmpty()) {
            val parent = pending.peekLast()
            parent.values.add(value)
            if (parent.values.size < parent.expected) break
            value = pending.removeLast().values
        }
        if (pending.isEmpty()) return value
        tag = dis.readByte().toInt()
    }
}

private fun readGraphValueLeaf(tag: Int, dis: DataInput, strings: StringTable): Any? =
    when (tag) {
        LegacyValueTags.VAL_INT -> dis.readInt()
        LegacyValueTags.VAL_LONG -> dis.readLong()
        LegacyValueTags.VAL_STRING -> strings.get(dis.readInt())
        LegacyValueTags.VAL_FLOAT -> dis.readFloat()
        LegacyValueTags.VAL_DOUBLE -> dis.readDouble()
        LegacyValueTags.VAL_BOOLEAN -> dis.readBoolean()
        LegacyValueTags.VAL_NULL -> null
        LegacyValueTags.VAL_ENUM_REF -> EnumValueReference(strings.get(dis.readInt()), strings.get(dis.readInt()))
        else -> strings.get(dis.readInt()) // Historical reader fallback.
    }

internal fun LegacyFrameReader.value(depth: Int) {
    when (val tag = input.readUnsignedByte()) {
        LegacyValueTags.VAL_INT -> skip(4)
        LegacyValueTags.VAL_LONG -> skip(8)
        LegacyValueTags.VAL_STRING -> stringId()
        LegacyValueTags.VAL_FLOAT -> skip(4)
        LegacyValueTags.VAL_DOUBLE -> skip(8)
        LegacyValueTags.VAL_BOOLEAN -> skip(1)
        LegacyValueTags.VAL_NULL -> Unit
        LegacyValueTags.VAL_ENUM_REF -> stringIds(2)
        LegacyValueTags.VAL_LIST -> {
            require(version >= 2 && depth < MAX_LEGACY_LIST_DEPTH) { "Unsupported list version or nesting depth" }
            values(depth + 1)
        }
        else -> error("Unknown legacy value tag $tag")
    }
}
