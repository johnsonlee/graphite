package io.johnsonlee.graphite.webgraph

import io.johnsonlee.graphite.core.EnumValueReference
import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.core.TypeDescriptor
import java.io.DataInput
import java.io.DataOutputStream

internal fun collectGraphMethodStrings(md: MethodDescriptor, dest: MutableSet<String>) {
    dest.add(md.declaringClass.className)
    dest.add(md.name)
    for (p in md.parameterTypes) dest.add(p.className)
    dest.add(md.returnType.className)
}

internal fun collectGraphValueStrings(values: List<Any?>, dest: MutableSet<String>) {
    for (value in values) {
        collectGraphValueString(value, dest)
    }
}

internal fun collectGraphValueString(value: Any?, dest: MutableSet<String>) {
    when (value) {
        is String -> dest.add(value)
        is EnumValueReference -> {
            dest.add(value.enumClass)
            dest.add(value.enumName)
        }
        is List<*> -> value.forEach { collectGraphValueString(it, dest) }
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
