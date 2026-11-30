package io.johnsonlee.graphite.webgraph

import com.google.gson.GsonBuilder
import com.google.gson.JsonArray
import com.google.gson.JsonElement
import com.google.gson.JsonNull
import com.google.gson.JsonObject
import com.google.gson.JsonPrimitive
import com.google.gson.Strictness
import com.google.gson.stream.JsonReader
import com.google.gson.stream.JsonToken
import com.google.gson.stream.JsonWriter
import java.nio.ByteBuffer

internal const val FACT_ITEM_BYTES = 4 * 1024 * 1024
private const val MAX_INTEGER_DIGITS = 21
private const val FACT_JSON_DEPTH = 96

internal object FactJson {
    private val writer = GsonBuilder().serializeNulls().disableHtmlEscaping().create()
    private val leafWriter = writer.getAdapter(Any::class.java)

    fun bytes(value: Any): ByteArray = FactJsonWriter().let { text ->
        writer.toJson(value, text)
        text.bytes()
    }

    /** Same canonical bytes without building a second, recursively sorted object tree. */
    fun canonicalBytes(value: Map<String, Any?>): ByteArray = FactJsonWriter().let { text ->
        writer.newJsonWriter(text).use { output ->
            // Gson.toJson uses LENIENT for serialization when no explicit strictness is set.
            // Keep its leaf adapters too: numbers, escaping and nulls retain the same rules.
            output.strictness = Strictness.LENIENT
            writeCanonical(value, output)
        }
        text.bytes()
    }

    private fun writeCanonical(value: Any?, output: JsonWriter) {
        when (value) {
            is Map<*, *> -> {
                output.beginObject()
                for (key in value.keys.map { it as String }.sorted()) {
                    output.name(key)
                    writeCanonical(value[key], output)
                }
                output.endObject()
            }
            is Iterable<*> -> {
                output.beginArray()
                for (item in value) writeCanonical(item, output)
                output.endArray()
            }
            else -> leafWriter.write(output, value)
        }
    }

    fun read(bytes: ByteArray): JsonElement {
        require(bytes.size <= FACT_ITEM_BYTES) { "Oversized fact JSON item" }
        val input = Charsets.UTF_8.newDecoder().decode(ByteBuffer.wrap(bytes)).toString()
        return JsonReader(input.reader()).use { reader ->
            reader.strictness = Strictness.STRICT
            readItem(reader, 0).also { require(reader.peek() == JsonToken.END_DOCUMENT) { "Trailing fact JSON bytes" } }
        }
    }

    private fun validText(text: String): String = text.also {
        var i = 0
        while (i < text.length) {
            val first = text[i++]
            if (first.isSurrogate()) {
                require(first.isHighSurrogate() && i < text.length && text[i++].isLowSurrogate()) { "Invalid Unicode in fact JSON" }
            }
        }
    }

    private fun readItem(reader: JsonReader, depth: Int): JsonElement = when (reader.peek()) {
        JsonToken.BEGIN_OBJECT -> {
            require(depth < FACT_JSON_DEPTH) { "Fact JSON exceeds nesting limit" }
            reader.beginObject()
            JsonObject().apply {
                while (reader.hasNext()) {
                    val name = validText(reader.nextName())
                    require(!has(name)) { "Duplicate fact field: $name" }
                    add(name, readItem(reader, depth + 1))
                }
                reader.endObject()
            }
        }
        JsonToken.BEGIN_ARRAY -> {
            require(depth < FACT_JSON_DEPTH) { "Fact JSON exceeds nesting limit" }
            reader.beginArray()
            JsonArray().apply {
                while (reader.hasNext()) add(readItem(reader, depth + 1))
                reader.endArray()
            }
        }
        JsonToken.STRING -> JsonPrimitive(validText(reader.nextString()))
        JsonToken.NUMBER -> {
            // Integer syntax is part of the contract. Reject decimals and exponents.
            val number = reader.nextString()
            require(number.length <= MAX_INTEGER_DIGITS && number != "-0") { "Oversized fact integer" }
            JsonPrimitive(number.toBigInteger())
        }
        JsonToken.NULL -> JsonNull.INSTANCE.also { reader.nextNull() }
        else -> JsonPrimitive(reader.nextBoolean())
    }
}

internal fun JsonElement.fields(vararg names: String): JsonObject = asJsonObject.also {
    require(it.keySet().all { key -> key in names }) { "Unexpected fields in fact JSON: ${it.keySet() - names.toSet()}" }
}

internal fun JsonObject.field(name: String): JsonElement = requireNotNull(get(name)) { "Missing fact field $name" }

internal fun JsonElement.text(): String = asJsonPrimitive.let {
    require(it.isString) { "Expected a string" }
    it.asString
}

internal fun JsonElement.flag(): Boolean = asJsonPrimitive.let {
    require(it.isBoolean) { "Expected a boolean" }
    it.asBoolean
}

internal fun JsonElement.integer(): String = asJsonPrimitive.let {
    require(it.isNumber) { "Expected an integer" }
    it.asString
}

internal fun <T> JsonElement.entries(decode: (JsonElement) -> T): Map<String, T> =
    asJsonObject.entrySet().associate { (name, value) -> name to decode(value) }
