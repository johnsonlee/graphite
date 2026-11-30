package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.EnumValueReference
import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.core.TypeDescriptor
import java.io.DataInput
import java.io.DataOutputStream
import java.util.IdentityHashMap

internal fun collectGraphMethodStrings(md: MethodDescriptor, dest: MutableSet<String>) {
    dest.add(md.declaringClass.className)
    dest.add(md.name)
    for (p in md.parameterTypes) dest.add(p.className)
    dest.add(md.returnType.className)
}

internal fun collectGraphValueStrings(values: List<Any?>, dest: MutableSet<String>) {
    val parents = ArrayDeque<Pair<List<*>, Iterator<*>>>()
    val active = IdentityHashMap<List<*>, Boolean>()
    fun enter(list: List<*>) {
        require(active.put(list, true) == null) { "Cyclic legacy list" }
        parents.addLast(list to list.iterator())
    }
    enter(values)
    while (parents.isNotEmpty()) {
        val (list, children) = parents.last()
        if (children.hasNext()) {
            val child = children.next()
            if (child is List<*>) enter(child) else collectScalarString(child, dest)
        } else {
            parents.removeLast()
            active.remove(list)
        }
    }
}

internal fun collectGraphValueString(value: Any?, dest: MutableSet<String>) {
    if (value is List<*>) collectGraphValueStrings(value, dest) else collectScalarString(value, dest)
}

private fun collectScalarString(value: Any?, dest: MutableSet<String>) {
    when (value) {
        is String -> dest.add(value)
        is EnumValueReference -> {
            dest.add(value.enumClass)
            dest.add(value.enumName)
        }
        is Int,
        is Long,
        is Float,
        is Double,
        is Boolean,
        null -> {}
        else -> dest.add(value.toString())
    }
}

internal fun writeGraphMethodDescriptor(dos: DataOutputStream, md: MethodDescriptor, strings: StringTable) {
    dos.writeInt(strings.indexOf(md.declaringClass.className))
    dos.writeInt(strings.indexOf(md.name))
    dos.writeInt(md.parameterTypes.size)
    for (p in md.parameterTypes) dos.writeInt(strings.indexOf(p.className))
    dos.writeInt(strings.indexOf(md.returnType.className))
}

internal fun readGraphMethodDescriptor(dis: DataInput, strings: StringTable): MethodDescriptor {
    val className = TypeDescriptor(strings.get(dis.readInt()))
    val name = strings.get(dis.readInt())
    val paramCount = dis.readInt()
    val params = (0 until paramCount).map { TypeDescriptor(strings.get(dis.readInt())) }
    val returnType = TypeDescriptor(strings.get(dis.readInt()))
    return MethodDescriptor(className, name, params, returnType)
}

internal fun readGraphAnnotationValue(dis: DataInput, strings: StringTable, formatVersion: Int): Any? {
    return if (formatVersion == NodeSerializer.LEGACY_FORMAT_VERSION) {
        strings.get(dis.readInt()).let { it.ifEmpty { null } }
    } else {
        readGraphValue(dis, strings, formatVersion)
    }
}
