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
import java.io.ByteArrayOutputStream
import java.io.OutputStreamWriter
import java.nio.ByteBuffer

internal const val FACT_ITEM_BYTES = 4 * 1024 * 1024
private const val MAX_INTEGER_DIGITS = 21
private const val FACT_JSON_DEPTH = 96

internal object FactJson {
    private val writer = GsonBuilder().serializeNulls().disableHtmlEscaping().create()

    fun bytes(value: Any): ByteArray {
        val output = object : ByteArrayOutputStream() {
            override fun write(bytes: ByteArray, offset: Int, length: Int) {
                require(length <= FACT_ITEM_BYTES - size()) { "Oversized fact JSON item" }
                super.write(bytes, offset, length)
            }
        }
        OutputStreamWriter(output, Charsets.UTF_8.newEncoder()).use { text -> writer.toJson(value, text) }
        return output.toByteArray()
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
