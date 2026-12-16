package io.johnsonlee.graphite.cypher

import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.graph.GraphWorkBatchConsumer
import java.util.LinkedHashMap
import java.util.RandomAccess
import java.util.regex.Pattern

private const val PREDICATE_ANY = "any"
private const val PREDICATE_ALL = "all"
private const val PREDICATE_NONE = "none"
private const val PREDICATE_SINGLE = "single"
private const val UNKNOWN_PREDICATE_FUNCTION = "Unknown predicate function"
private const val LOAD_FACTOR = 0.75f
private const val MAX_REGEX_CACHE_SIZE = 256
private const val REGEX_ANY_SUFFIX = ".*"
private val REGEX_META_CHARACTERS = setOf('\\', '.', '^', '$', '|', '?', '*', '+', '(', ')', '[', ']', '{', '}')
private val ASCII_RANGE_SEQUENCE_TOKEN = Pattern.compile("\\[([A-Za-z0-9_])(?:-([A-Za-z0-9_]))?]\\+")

/**
 * Evaluates Cypher expressions against a variable binding context. Supports all openCypher expression types: arithmetic, boolean,
 * comparison, string operators, list operators, CASE, property access, function calls.
 */
class ExpressionEvaluator
private constructor(
    private val checkCancelled: (() -> Unit)?,
    private val parameterResolver: ((String) -> Any?)?,
    private val graph: Graph?,
    /** The fact records of the graphs the query selected, for `facts(...)`; null where no graph was selected. */
    private val facts: FactRows? = null,
    private val factWork: (() -> GraphWorkBatchConsumer?)? = null
) {
    constructor(checkCancelled: (() -> Unit)? = null) : this(checkCancelled, null, null)

    internal constructor(
        parameterResolver: (String) -> Any?,
        checkCancelled: (() -> Unit)?,
        graph: Graph? = null,
        facts: FactRows? = null,
        factWork: (() -> GraphWorkBatchConsumer?)? = null
    ) : this(checkCancelled, parameterResolver, graph, facts, factWork)

    private val regexCache =
        object : LinkedHashMap<String, CompiledCypherRegex>(MAX_REGEX_CACHE_SIZE + 1, LOAD_FACTOR, true) {
            override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, CompiledCypherRegex>?): Boolean =
                size > MAX_REGEX_CACHE_SIZE
        }

    private val dynamicPropertyContainsCache = DynamicPropertyContainsCache()
    private val propertyResolver = CypherPropertyResolver(graph)

    /** Evaluate a parsed expression node. The expression is represented as a sealed class hierarchy. */
    fun evaluate(expr: CypherExpr, bindings: Map<String, Any?>): Any? =
        when (expr) {
            is CypherExpr.Literal -> expr.value
            is CypherExpr.Variable -> bindings[expr.name]
            is CypherExpr.Property -> {
                val obj = evaluate(expr.expression, bindings)
                resolveProperty(obj, expr.propertyName)
            }
            is CypherExpr.Parameter ->
                if (parameterResolver == null) {
                    bindings[expr.name]
                } else {
                    parameterResolver.invoke(expr.name)
                }
            is CypherExpr.FunctionCall -> evaluateCall(expr, bindings)
            is CypherExpr.BinaryOp,
            is CypherExpr.UnaryOp,
            is CypherExpr.Comparison,
            is CypherExpr.StringOp,
            is CypherExpr.ListOp,
            is CypherExpr.RegexMatch -> evaluateOperator(expr, bindings)
            is CypherExpr.IsNull,
            is CypherExpr.IsNotNull -> evaluateNullCheck(expr, bindings)
            is CypherExpr.CaseExpr -> evaluateCase(expr, bindings)
            is CypherExpr.ListLiteral,
            is CypherExpr.MapLiteral,
            is CypherExpr.ListComprehension,
            is CypherExpr.Subscript,
            is CypherExpr.Slice -> evaluateCollection(expr, bindings)
            is CypherExpr.PredicateFunction -> evaluatePredicate(expr, bindings)
            is CypherExpr.Not,
            is CypherExpr.And,
            is CypherExpr.Or,
            is CypherExpr.Xor -> evaluateBoolean(expr, bindings)
            is CypherExpr.Distinct -> evaluate(expr.expression, bindings)
            is CypherExpr.CountStar -> throw CypherAggregationException("count")
        }

    // evaluate exhaustively routes only operator variants to this helper.
    private fun evaluateOperator(expr: CypherExpr, bindings: Map<String, Any?>): Any? =
        when (expr) {
            is CypherExpr.BinaryOp -> evaluateBinaryOp(expr, bindings)
            is CypherExpr.UnaryOp -> evaluateUnaryOp(expr, bindings)
            is CypherExpr.Comparison -> evaluateComparison(expr, bindings)
            is CypherExpr.StringOp -> evaluateStringOp(expr, bindings)
            is CypherExpr.ListOp -> evaluateListOp(expr, bindings)
            else -> evaluateRegex(expr as CypherExpr.RegexMatch, bindings)
        }

    private fun evaluateCollection(expr: CypherExpr, bindings: Map<String, Any?>): Any? =
        when (expr) {
            is CypherExpr.ListLiteral -> expr.elements.map { evaluate(it, bindings) }
            is CypherExpr.MapLiteral -> expr.entries.mapValues { evaluate(it.value, bindings) }
            is CypherExpr.ListComprehension -> evaluateListComprehension(expr, bindings)
            is CypherExpr.Subscript -> evaluateSubscript(expr, bindings)
            else -> evaluateSlice(expr as CypherExpr.Slice, bindings)
        }

    private fun evaluateBoolean(expr: CypherExpr, bindings: Map<String, Any?>): Any? =
        when (expr) {
            is CypherExpr.Not -> {
                val value = evaluate(expr.expression, bindings)
                if (value == null) null else !(value as Boolean)
            }
            is CypherExpr.And -> {
                val left = evaluate(expr.left, bindings)
                val right = evaluate(expr.right, bindings)
                threeValuedAnd(left as? Boolean, right as? Boolean)
            }
            is CypherExpr.Or -> {
                val left = evaluate(expr.left, bindings)
                val right = evaluate(expr.right, bindings)
                threeValuedOr(left as? Boolean, right as? Boolean)
            }
            else -> {
                expr as CypherExpr.Xor
                val left = evaluate(expr.left, bindings) as? Boolean
                val right = evaluate(expr.right, bindings) as? Boolean
                if (left == null || right == null) null else left xor right
            }
        }

    private fun evaluateNullCheck(expr: CypherExpr, bindings: Map<String, Any?>): Any? =
        when (expr) {
            is CypherExpr.IsNull -> !isPropertyPresent(expr.expression, bindings, ::evaluate, ::resolveProperty, graph)
            is CypherExpr.IsNotNull -> isPropertyPresent(expr.expression, bindings, ::evaluate, ::resolveProperty, graph)
            else -> error("Expression does not belong to evaluateNullCheck")
        }

    private fun evaluateCall(expr: CypherExpr.FunctionCall, bindings: Map<String, Any?>): Any? {
        checkCancelled?.invoke()
        val args = expr.args.map { evaluate(it, bindings) }
        val result =
            if (facts != null && expr.name.equals(FUNCTION_FACTS, ignoreCase = true)) {
                val work = factWork?.invoke()
                facts.select(args, if (work == null) checkCancelled else work::consume, work)
            } else {
                CypherFunctions.call(expr.name, args, checkCancelled, graph)
            }
        return result.also { checkCancelled?.invoke() }
    }

    private fun evaluatePredicate(expr: CypherExpr.PredicateFunction, bindings: Map<String, Any?>): Any? {
        val plan = dynamicPropertyContainsCache.get(expr)
        val target = plan?.let { bindings[it.nodeVariable] }
        val nodeTarget = target is Node || target is QualifiedNode || target is MethodValue
        // The legacy evaluator resolves parameters from the inner ANY binding when
        // no explicit parameter resolver was supplied. Preserve iterator shadowing.
        val shadowedParameter = parameterResolver == null && (plan?.term as? CypherExpr.Parameter)?.name == plan?.keyVariable
        return if (plan != null && nodeTarget && !shadowedParameter) {
            plan.evaluate(checkNotNull(target), evaluate(plan.term, bindings), ::resolveProperty, checkCancelled, graph)
        } else {
            evaluatePredicateFunction(expr, bindings, { expression, row -> evaluate(expression, row) }, checkCancelled)
        }
    }

    // ========================================================================
    // Binary operations (arithmetic)
    // ========================================================================

    private fun evaluateBinaryOp(expr: CypherExpr.BinaryOp, bindings: Map<String, Any?>): Any? {
        val left = evaluate(expr.left, bindings)
        val right = evaluate(expr.right, bindings)
        if (left == null || right == null) return null

        return when (expr.op) {
            "+" -> addValues(left, right, checkCancelled)
            "-" -> integerOrFloat(left, right, Math::subtractExact) { a, b -> a - b }
            "*" -> integerOrFloat(left, right, Math::multiplyExact) { a, b -> a * b }
            "/" -> integerOrFloat(left, right, ::divideExact, ::divideFloat)
            "%" -> integerOrFloat(left, right, ::remainderExact, ::remainderFloat)
            "^" -> Math.pow(expressionNumber(left), expressionNumber(right))
            else -> throw CypherException("Unknown operator: ${expr.op}")
        }
    }

    private fun evaluateUnaryOp(expr: CypherExpr.UnaryOp, bindings: Map<String, Any?>): Any? {
        val value = evaluate(expr.expression, bindings) ?: return null
        return when (expr.op) {
            "-" ->
                when (value) {
                    is Int -> -value
                    is Long -> -value
                    is Float -> -value
                    is Double -> -value
                    else -> -expressionNumber(value)
                }
            "+" -> value
            else -> throw CypherException("Unknown unary operator: ${expr.op}")
        }
    }

    // ========================================================================
    // Comparison
    // ========================================================================

    private fun evaluateComparison(expr: CypherExpr.Comparison, bindings: Map<String, Any?>): Any? {
        val left = evaluate(expr.left, bindings)
        val right = evaluate(expr.right, bindings)

        return when (expr.op) {
            "=" -> cypherEquals(left, right)
            "<>" -> cypherEquals(left, right)?.not()
            else ->
                if (left == null || right == null) {
                    null
                } else {
                    when (expr.op) {
                        "<" -> compareExpressionValues(left, right) < 0
                        ">" -> compareExpressionValues(left, right) > 0
                        "<=" -> compareExpressionValues(left, right) <= 0
                        ">=" -> compareExpressionValues(left, right) >= 0
                        else -> throw CypherException("Unknown comparison: ${expr.op}")
                    }
                }
        }
    }

    // ========================================================================
    // String operations
    // ========================================================================

    private fun evaluateStringOp(expr: CypherExpr.StringOp, bindings: Map<String, Any?>): Any? {
        val left = evaluate(expr.left, bindings) as? String ?: return null
        val right = evaluate(expr.right, bindings) as? String

        return right?.let {
            when (expr.op) {
                "STARTS WITH" -> left.startsWith(right)
                "ENDS WITH" -> left.endsWith(right)
                "CONTAINS" -> left.contains(right)
                else -> throw CypherException("Unknown string op: ${expr.op}")
            }
        }
    }

    // ========================================================================
    // List operations
    // ========================================================================

    private fun evaluateListOp(expr: CypherExpr.ListOp, bindings: Map<String, Any?>): Any? {
        return when (expr.op) {
            "IN" -> {
                val element = evaluate(expr.left, bindings)
                val list = evaluate(expr.right, bindings) as? List<*> ?: return null
                evaluateMembership(list, element, checkCancelled)
            }
            else -> throw CypherException("Unknown list op: ${expr.op}")
        }
    }

    // ========================================================================
    // Regex
    // ========================================================================

    private fun evaluateRegex(expr: CypherExpr.RegexMatch, bindings: Map<String, Any?>): Any? {
        val value = evaluate(expr.left, bindings) as? String ?: return null
        val pattern = evaluate(expr.right, bindings) as? String
        return pattern?.let { text ->
            val regex = synchronized(regexCache) { regexCache.getOrPut(text) { compileCypherRegex(text) } }
            regex.matches(value, checkCancelled).also { checkCancelled?.invoke() }
        }
    }

    // ========================================================================
    // CASE expression
    // ========================================================================

    private fun evaluateCase(expr: CypherExpr.CaseExpr, bindings: Map<String, Any?>): Any? {
        val testValue = expr.test?.let { evaluate(it, bindings) }

        for ((condition, result) in expr.whenClauses) {
            val matches =
                if (expr.test != null) {
                    cypherEquals(testValue, evaluate(condition, bindings)) == true
                } else evaluate(condition, bindings) == true
            if (matches) return evaluate(result, bindings)
        }

        return expr.elseExpr?.let { evaluate(it, bindings) }
    }

    // ========================================================================
    // List comprehension: [x IN list WHERE predicate | expression]
    // ========================================================================

    private fun evaluateListComprehension(expr: CypherExpr.ListComprehension, bindings: Map<String, Any?>): Any? {
        val list = evaluate(expr.listExpr, bindings) as? List<*> ?: return null
        val results = mutableListOf<Any?>()

        for ((index, element) in list.withIndex()) {
            if ((index and CANCELLATION_POLL_MASK) == 0) checkCancelled?.invoke()
            val innerBindings = bindings.toMutableMap()
            innerBindings[expr.variable] = element

            // Apply filter if present
            if (expr.predicate != null) {
                val keep = evaluate(expr.predicate, innerBindings)
                if (keep != true) continue
            }

            // Apply mapping if present, otherwise use element
            val value =
                if (expr.mapExpr != null) {
                    evaluate(expr.mapExpr, innerBindings)
                } else {
                    element
                }
            results.add(value)
        }

        checkCancelled?.invoke()
        return results
    }

    // ========================================================================
    // Subscript and slice
    // ========================================================================

    private fun evaluateSubscript(expr: CypherExpr.Subscript, bindings: Map<String, Any?>): Any? {
        val collection = evaluate(expr.expression, bindings)
        val key = evaluate(expr.index, bindings)
        return when (key) {
            is String -> resolveProperty(collection, key)
            is Number -> {
                val index = key.toInt()
                when (collection) {
                    is List<*> -> collection.getOrNull(if (index < 0) collection.size + index else index)
                    is String -> collection.getOrNull(if (index < 0) collection.length + index else index)?.toString()
                    else -> null
                }
            }
            else -> null
        }
    }

    private fun evaluateSlice(expr: CypherExpr.Slice, bindings: Map<String, Any?>): Any? {
        val collection = evaluate(expr.expression, bindings)
        val from = expr.from?.let { (evaluate(it, bindings) as? Number)?.toInt() }
        val to = expr.to?.let { (evaluate(it, bindings) as? Number)?.toInt() }

        return when (collection) {
            is List<*> -> {
                val start = from ?: 0
                val end = to ?: collection.size
                collection.subList(maxOf(0, start), minOf(collection.size, end))
            }
            is String -> {
                val start = from ?: 0
                val end = to ?: collection.length
                collection.substring(maxOf(0, start), minOf(collection.length, end))
            }
            else -> null
        }
    }

    // ========================================================================
    // Property resolution
    // ========================================================================

    private fun resolveProperty(obj: Any?, propertyName: String): Any? = propertyResolver.resolveProperty(obj, propertyName)

    // ========================================================================
    // Three-valued logic (Cypher null semantics)
    // ========================================================================

}

internal fun concatenateLists(left: List<*>, right: List<*>, checkCancelled: (() -> Unit)?): List<Any?> {
    if (checkCancelled == null) return left + right
    val result = ArrayList<Any?>(left.size + right.size)
    appendWithCancellation(result, left, checkCancelled)
    appendWithCancellation(result, right, checkCancelled)
    checkCancelled()
    return result
}

private fun appendWithCancellation(target: MutableList<Any?>, source: List<*>, checkCancelled: () -> Unit) {
    if (source is RandomAccess) {
        var start = 0
        while (start < source.size) {
            checkCancelled()
            val end = minOf(start + CANCELLABLE_COLLECTION_CHUNK_SIZE, source.size)
            target.addAll(source.subList(start, end))
            start = end
        }
        return
    }

    var index = 0
    val iterator = source.listIterator()
    while (iterator.hasNext()) {
        if ((index and CANCELLATION_POLL_MASK) == 0) checkCancelled()
        target.add(iterator.next())
        index++
    }
}

@Suppress("ReturnCount")
private fun evaluateMembership(list: List<*>, element: Any?, checkCancelled: (() -> Unit)?): Boolean? {
    if (list.isEmpty()) return false
    if (element == null) {
        checkCancelled?.invoke()
        return null
    }
    if (list is CypherRangeValues && element is Number) {
        return evaluateRangeMembership(list, element, checkCancelled)
    }

    if (checkCancelled == null) return evaluateMembershipUntracked(list, element)
    return if (list is RandomAccess) {
        evaluateRandomAccessMembership(list, element, checkCancelled)
    } else {
        evaluateSequentialMembership(list, element, checkCancelled)
    }
}

@Suppress("ReturnCount")
private fun evaluateRangeMembership(list: CypherRangeValues, element: Number, checkCancelled: (() -> Unit)?): Boolean {
    val target = element.toExactLongOrNull()
    if (target == null) {
        checkCancelled?.invoke()
        return false
    }
    if (checkCancelled == null) return list.contains(target)

    var start = 0
    while (start < list.size) {
        checkCancelled()
        val end = minOf(start + CANCELLABLE_COLLECTION_CHUNK_SIZE, list.size)
        if (list.subList(start, end).contains(target)) return true
        start = end
    }
    checkCancelled()
    return false
}

private fun evaluateMembershipUntracked(list: List<*>, element: Any): Boolean? {
    var containsNullComparison = false
    for (candidate in list) {
        when (cypherMembershipEquals(element, candidate)) {
            true -> return true
            null -> containsNullComparison = true
            false -> Unit
        }
    }
    return if (containsNullComparison) null else false
}

private fun evaluateRandomAccessMembership(list: List<*>, element: Any, checkCancelled: () -> Unit): Boolean? {
    var containsNullComparison = false
    var start = 0
    while (start < list.size) {
        checkCancelled()
        val end = minOf(start + CANCELLABLE_COLLECTION_CHUNK_SIZE, list.size)
        var index = start
        while (index < end) {
            when (cypherMembershipEquals(element, list[index])) {
                true -> return true
                null -> containsNullComparison = true
                false -> Unit
            }
            index++
        }
        start = end
    }
    checkCancelled()
    return if (containsNullComparison) null else false
}

private fun evaluateSequentialMembership(list: List<*>, element: Any, checkCancelled: () -> Unit): Boolean? {
    var containsNullComparison = false
    var index = 0
    val iterator = list.listIterator()
    while (iterator.hasNext()) {
        if ((index and CANCELLATION_POLL_MASK) == 0) checkCancelled()
        when (cypherMembershipEquals(element, iterator.next())) {
            true -> return true
            null -> containsNullComparison = true
            false -> Unit
        }
        index++
    }
    checkCancelled()
    return if (containsNullComparison) null else false
}

private fun cypherMembershipEquals(element: Any, candidate: Any?): Boolean? = cypherEquals(element, candidate)

private const val CANCELLABLE_COLLECTION_CHUNK_SIZE = 4 * (CANCELLATION_POLL_MASK + 1)

private sealed interface CompiledCypherRegex {
    fun matches(value: String, checkCancelled: (() -> Unit)?): Boolean
}

private class JavaCypherRegex(pattern: String) : CompiledCypherRegex {
    // A pattern that does not compile fails the query with the one-line message the Rust engine gives, not the multi-line
    // PatternSyntaxException text whose last line is a caret.
    private val pattern =
        try {
            Pattern.compile(pattern)
        } catch (_: java.util.regex.PatternSyntaxException) {
            throw CypherException("Unsupported regex construct in pattern: $pattern")
        }

    override fun matches(value: String, checkCancelled: (() -> Unit)?): Boolean {
        val input = checkCancelled?.let { CancellationAwareCharSequence(value, it) } ?: value
        return pattern.matcher(input).matches()
    }
}

private class LiteralCypherRegex(private val literal: String, private val prefix: Boolean) : CompiledCypherRegex {
    @Suppress("ReturnCount")
    override fun matches(value: String, checkCancelled: (() -> Unit)?): Boolean {
        if (checkCancelled == null) {
            return if (prefix) {
                value.startsWith(literal) && value.indexOfJavaRegexLineTerminator(literal.length) < 0
            } else {
                value == literal
            }
        }
        if (value.length < literal.length || !prefix && value.length != literal.length) return false
        for (index in literal.indices) {
            if ((index and CANCELLATION_POLL_MASK) == 0) checkCancelled()
            if (value[index] != literal[index]) return false
        }
        if (prefix) {
            for (index in literal.length until value.length) {
                if ((index and CANCELLATION_POLL_MASK) == 0) checkCancelled()
                if (value[index].isJavaRegexLineTerminator()) return false
            }
        }
        return true
    }
}

private class AsciiRangeSequenceCypherRegex(private val ranges: IntArray) : CompiledCypherRegex {
    override fun matches(value: String, checkCancelled: (() -> Unit)?): Boolean {
        return if (checkCancelled == null || value.length <= CANCELLATION_POLL_MASK) {
            matchesUnchecked(value)
        } else {
            matchesWithCancellation(value, checkCancelled)
        }
    }

    private fun matchesUnchecked(value: String): Boolean {
        var index = 0
        var rangeIndex = 0
        while (rangeIndex < ranges.size) {
            val startIndex = index
            val rangeStart = ranges[rangeIndex++]
            val rangeEnd = ranges[rangeIndex++]
            while (index < value.length && value[index].code in rangeStart..rangeEnd) {
                index++
            }
            if (index == startIndex) return false
        }
        return index == value.length
    }

    private fun matchesWithCancellation(value: String, checkCancelled: () -> Unit): Boolean {
        var accesses = 0
        var index = 0
        var rangeIndex = 0
        while (rangeIndex < ranges.size) {
            val startIndex = index
            val rangeStart = ranges[rangeIndex++]
            val rangeEnd = ranges[rangeIndex++]
            while (index < value.length && value[index].code in rangeStart..rangeEnd) {
                if (++accesses > CANCELLATION_POLL_MASK) {
                    accesses = 0
                    checkCancelled()
                }
                index++
            }
            if (index == startIndex) return false
        }
        return index == value.length
    }
}

private fun compileCypherRegex(pattern: String): CompiledCypherRegex {
    val prefix = pattern.endsWith(REGEX_ANY_SUFFIX)
    val literalPattern = if (prefix) pattern.dropLast(REGEX_ANY_SUFFIX.length) else pattern
    val literal = parseRegexLiteral(literalPattern)
    val ranges = if (literal == null) parseAsciiRangeSequence(pattern) else null
    return when {
        literal != null -> LiteralCypherRegex(literal, prefix)
        ranges != null -> AsciiRangeSequenceCypherRegex(ranges)
        else -> JavaCypherRegex(pattern)
    }
}

@Suppress("ReturnCount")
private fun parseAsciiRangeSequence(pattern: String): IntArray? {
    val ranges = mutableListOf<Int>()
    val matcher = ASCII_RANGE_SEQUENCE_TOKEN.matcher(pattern)
    var endIndex = 0
    while (matcher.find()) {
        if (matcher.start() != endIndex) return null
        val rangeStart = matcher.group(1)[0].code
        val rangeEnd = matcher.group(2)?.get(0)?.code ?: rangeStart
        if (rangeStart > rangeEnd || ranges.chunked(2).any { rangeStart <= it[1] && rangeEnd >= it[0] }) return null
        ranges += rangeStart
        ranges += rangeEnd
        endIndex = matcher.end()
    }
    return ranges.takeIf { endIndex == pattern.length && it.isNotEmpty() }?.toIntArray()
}

@Suppress("ReturnCount")
private fun parseRegexLiteral(pattern: String): String? {
    val literal = StringBuilder(pattern.length)
    var index = 0
    while (index < pattern.length) {
        val current = pattern[index++]
        if (current == '\\') {
            if (index == pattern.length) return null
            val escaped = pattern[index++]
            if (escaped !in REGEX_META_CHARACTERS) return null
            literal.append(escaped)
        } else {
            if (current in REGEX_META_CHARACTERS) return null
            literal.append(current)
        }
    }
    return literal.toString()
}

private fun String.indexOfJavaRegexLineTerminator(startIndex: Int): Int {
    for (index in startIndex until length) {
        if (this[index].isJavaRegexLineTerminator()) return index
    }
    return -1
}

private fun Char.isJavaRegexLineTerminator(): Boolean =
    this == '\n' || this == '\r' || this == '\u0085' || this == '\u2028' || this == '\u2029'

internal class CancellationAwareCharSequence(private val value: String, private val checkCancelled: () -> Unit) : CharSequence {
    private var accesses = 0

    override val length: Int
        get() = value.length

    override fun get(index: Int): Char {
        if (++accesses > CANCELLATION_POLL_MASK) {
            accesses = 0
            checkCancelled()
        }
        return value[index]
    }

    override fun subSequence(startIndex: Int, endIndex: Int): CharSequence =
        CancellationAwareCharSequence(value.substring(startIndex, endIndex), checkCancelled)

    override fun toString(): String = value
}

private fun evaluatePredicateFunction(
    expr: CypherExpr.PredicateFunction,
    bindings: Map<String, Any?>,
    evaluate: (CypherExpr, Map<String, Any?>) -> Any?,
    checkCancelled: (() -> Unit)?
): Any? {
    val list = evaluate(expr.listExpr, bindings) as? List<*> ?: return null
    val results =
        list.mapIndexed { index, element ->
            if ((index and CANCELLATION_POLL_MASK) == 0) checkCancelled?.invoke()
            val innerBindings = bindings + (expr.variable to element)
            val value = expr.predicate?.let { evaluate(it, innerBindings) } ?: element
            value as? Boolean
        }
    checkCancelled?.invoke()
    return evaluatePredicateResults(expr.name, results)
}

private fun evaluatePredicateResults(name: String, results: List<Boolean?>): Any? {
    return when (name.lowercase()) {
        PREDICATE_ANY -> evaluateAnyPredicate(results)
        PREDICATE_ALL -> evaluateAllPredicate(results)
        PREDICATE_NONE -> evaluateNonePredicate(results)
        PREDICATE_SINGLE -> evaluateSinglePredicate(results)
        else -> throw CypherException("$UNKNOWN_PREDICATE_FUNCTION: $name")
    }
}

private fun evaluateAnyPredicate(results: List<Boolean?>): Boolean? =
    when {
        results.any { it == true } -> true
        results.any { it == null } -> null
        else -> false
    }

private fun evaluateAllPredicate(results: List<Boolean?>): Boolean? =
    when {
        results.any { it == false } -> false
        results.any { it == null } -> null
        else -> true
    }

private fun evaluateNonePredicate(results: List<Boolean?>): Boolean? =
    when {
        results.any { it == true } -> false
        results.any { it == null } -> null
        else -> true
    }

private fun evaluateSinglePredicate(results: List<Boolean?>): Boolean? =
    when {
        results.count { it == true } > 1 -> false
        results.any { it == null } -> null
        else -> results.count { it == true } == 1
    }

/** AST for Cypher expressions. Produced by the ANTLR-based Cypher parser adapter. */
sealed class CypherExpr {
    data class Literal(val value: Any?) : CypherExpr()

    data class Variable(val name: String) : CypherExpr()

    data class Property(val expression: CypherExpr, val propertyName: String) : CypherExpr() {
        /** Which declared-type method property this names, classified once per node ([methodPropertyKind]). */
        internal var declaredMethodKind: Int = DeclaredTypeProperties.KIND_UNRESOLVED
    }

    data class Parameter(val name: String) : CypherExpr()

    data class FunctionCall(val name: String, val args: List<CypherExpr>, val distinct: Boolean = false) : CypherExpr()

    data class BinaryOp(val op: String, val left: CypherExpr, val right: CypherExpr) : CypherExpr()

    data class UnaryOp(val op: String, val expression: CypherExpr) : CypherExpr()

    data class Comparison(val op: String, val left: CypherExpr, val right: CypherExpr) : CypherExpr()

    data class StringOp(val op: String, val left: CypherExpr, val right: CypherExpr) : CypherExpr()

    data class ListOp(val op: String, val left: CypherExpr, val right: CypherExpr) : CypherExpr()

    data class RegexMatch(val left: CypherExpr, val right: CypherExpr) : CypherExpr()

    data class IsNull(val expression: CypherExpr) : CypherExpr()

    data class IsNotNull(val expression: CypherExpr) : CypherExpr()

    data class Not(val expression: CypherExpr) : CypherExpr()

    data class And(val left: CypherExpr, val right: CypherExpr) : CypherExpr()

    data class Or(val left: CypherExpr, val right: CypherExpr) : CypherExpr()

    data class Xor(val left: CypherExpr, val right: CypherExpr) : CypherExpr()

    data class CaseExpr(val test: CypherExpr?, val whenClauses: List<Pair<CypherExpr, CypherExpr>>, val elseExpr: CypherExpr?) :
        CypherExpr()

    data class ListLiteral(val elements: List<CypherExpr>) : CypherExpr()

    data class MapLiteral(val entries: Map<String, CypherExpr>) : CypherExpr()

    data class ListComprehension(val variable: String, val listExpr: CypherExpr, val predicate: CypherExpr?, val mapExpr: CypherExpr?) :
        CypherExpr()

    data class PredicateFunction(val name: String, val variable: String, val listExpr: CypherExpr, val predicate: CypherExpr?) :
        CypherExpr()

    data class Subscript(val expression: CypherExpr, val index: CypherExpr) : CypherExpr()

    data class Slice(val expression: CypherExpr, val from: CypherExpr?, val to: CypherExpr?) : CypherExpr()

    data class Distinct(val expression: CypherExpr) : CypherExpr()

    object CountStar : CypherExpr()
}

/**
 * Render a [CypherExpr] back to a human-readable Cypher string.
 *
 * Used primarily for generating column names in query results when no explicit alias is provided.
 */
fun CypherExpr.toCypherString(): String =
    when (this) {
        is CypherExpr.Literal ->
            when (value) {
                null -> "null"
                is String -> "'${value.replace("'", "\\'")}'"
                is Boolean -> value.toString()
                else -> value.toString()
            }
        is CypherExpr.Variable -> name
        is CypherExpr.Property -> "${expression.toCypherString()}.$propertyName"
        is CypherExpr.Parameter -> "\$$name"
        is CypherExpr.FunctionCall -> {
            val distinctStr = if (distinct) "DISTINCT " else ""
            "$name($distinctStr${args.joinToString(", ") { it.toCypherString() }})"
        }
        is CypherExpr.BinaryOp,
        is CypherExpr.UnaryOp,
        is CypherExpr.Comparison,
        is CypherExpr.StringOp,
        is CypherExpr.ListOp,
        is CypherExpr.RegexMatch,
        is CypherExpr.IsNull,
        is CypherExpr.IsNotNull,
        is CypherExpr.Not,
        is CypherExpr.And,
        is CypherExpr.Or,
        is CypherExpr.Xor,
        is CypherExpr.Distinct -> renderOperatorExpression()
        is CypherExpr.CaseExpr,
        is CypherExpr.ListLiteral,
        is CypherExpr.MapLiteral,
        is CypherExpr.ListComprehension,
        is CypherExpr.PredicateFunction,
        is CypherExpr.Subscript,
        is CypherExpr.Slice -> renderCollectionExpression()
        is CypherExpr.CountStar -> "count(*)"
    }

// toCypherString exhaustively routes the sealed expression variants to these helpers.
private fun CypherExpr.renderOperatorExpression(): String =
    when (this) {
        is CypherExpr.BinaryOp -> renderInfix(left, op, right)
        is CypherExpr.UnaryOp -> "$op${expression.toCypherString()}"
        is CypherExpr.Comparison -> renderInfix(left, op, right)
        is CypherExpr.StringOp -> renderInfix(left, op, right)
        is CypherExpr.ListOp -> renderInfix(left, op, right)
        is CypherExpr.RegexMatch -> "${left.toCypherString()} =~ ${right.toCypherString()}"
        is CypherExpr.IsNull -> "${expression.toCypherString()} IS NULL"
        is CypherExpr.IsNotNull -> "${expression.toCypherString()} IS NOT NULL"
        is CypherExpr.Not -> "NOT ${expression.toCypherString()}"
        is CypherExpr.And -> "${left.toCypherString()} AND ${right.toCypherString()}"
        is CypherExpr.Or -> "${left.toCypherString()} OR ${right.toCypherString()}"
        is CypherExpr.Xor -> "${left.toCypherString()} XOR ${right.toCypherString()}"
        else -> "DISTINCT ${(this as CypherExpr.Distinct).expression.toCypherString()}"
    }

private fun CypherExpr.renderCollectionExpression(): String =
    when (this) {
        is CypherExpr.CaseExpr -> renderCaseExpression()
        is CypherExpr.ListLiteral -> "[${elements.joinToString(", ") { it.toCypherString() }}]"
        is CypherExpr.MapLiteral -> "{${entries.entries.joinToString(", ") { "${it.key}: ${it.value.toCypherString()}" }}}"
        is CypherExpr.ListComprehension ->
            buildString {
                append("[$variable IN ${listExpr.toCypherString()}")
                if (predicate != null) append(" WHERE ${predicate.toCypherString()}")
                if (mapExpr != null) append(" | ${mapExpr.toCypherString()}")
                append("]")
            }
        is CypherExpr.PredicateFunction ->
            buildString {
                append("${name.lowercase()}($variable IN ${listExpr.toCypherString()}")
                if (predicate != null) append(" WHERE ${predicate.toCypherString()}")
                append(")")
            }
        is CypherExpr.Subscript -> "${expression.toCypherString()}[${index.toCypherString()}]"
        else -> {
            val slice = this as CypherExpr.Slice
            buildString {
                append("${slice.expression.toCypherString()}[")
                append(slice.from?.toCypherString() ?: "")
                append("..")
                append(slice.to?.toCypherString() ?: "")
                append("]")
            }
        }
    }

private fun CypherExpr.CaseExpr.renderCaseExpression(): String = buildString {
    append("CASE")
    if (test != null) append(" ${test.toCypherString()}")
    for ((cond, result) in whenClauses) {
        append(" WHEN ${cond.toCypherString()} THEN ${result.toCypherString()}")
    }
    if (elseExpr != null) append(" ELSE ${elseExpr.toCypherString()}")
    append(" END")
}

private fun renderInfix(left: CypherExpr, op: String, right: CypherExpr): String = "${left.toCypherString()} $op ${right.toCypherString()}"
