package io.johnsonlee.graphite.cli

import io.johnsonlee.graphite.cypher.DeclaredTypeProperties
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.graph.MethodPattern

internal class EndpointExtractor {
    internal fun extract(graph: Graph): List<Map<String, Any?>> {
        val mappingAnnotations = setOf(
            "org.springframework.web.bind.annotation.RequestMapping",
            "org.springframework.web.bind.annotation.GetMapping",
            "org.springframework.web.bind.annotation.PostMapping",
            "org.springframework.web.bind.annotation.PutMapping",
            "org.springframework.web.bind.annotation.DeleteMapping",
            "org.springframework.web.bind.annotation.PatchMapping"
        )

        // A legacy name-only entry is evidence for a method only when it names one descriptor.
        val mapped = graph.memberAnnotationIndex()?.filterValues { annotations ->
            annotations.keys.any { it in mappingAnnotations }
        }?.keys?.mapTo(hashSetOf()) { it.substringBefore('(') }
        val methods = graph.methods(MethodPattern())
            .filter { mapped == null || "${it.declaringClass.className}#${it.name}" in mapped }
            .groupBy { it.declaringClass.className to it.name }
        return methods.values.asSequence()
            .flatMap { overloads -> overloads.asSequence().map { it to (overloads.size == 1) } }
            .flatMap { (method, unique) ->
                val className = method.declaringClass.className
                val classAnnotations = graph.memberAnnotations(className, "<class>")
                val exact = graph.memberAnnotations(className, method.name + method.descriptor)
                val memberAnnotations = if (unique) graph.memberAnnotations(className, method.name) + exact else exact
                val classBasePaths = extractPaths(classAnnotations["org.springframework.web.bind.annotation.RequestMapping"])
                val mappingEntries = memberAnnotations
                    .filterKeys { it in mappingAnnotations }
                    .entries

                mappingEntries.asSequence().flatMap { (annotationName, values) ->
                    val methodPaths = extractPaths(values)
                    val httpMethods = extractHttpMethods(annotationName, values)
                    combinePaths(classBasePaths, methodPaths).asSequence().flatMap { path ->
                        httpMethods.asSequence().map { httpMethod ->
                            mapOf(
                                "class" to className,
                                "member" to method.name,
                                "signature" to method.signature,
                                "httpMethod" to httpMethod,
                                "path" to path,
                                "annotation" to annotationName,
                                "returns" to method.returnType.className,
                                "parameters" to method.parameterTypes.map { it.className },
                                "annotations" to memberAnnotations.keys.sorted()
                            ) + DeclaredTypeProperties.methodProperties(method, graph)
                        }
                    }
                }
            }
            .sortedWith(
                compareBy<Map<String, Any?>>(
                    { it["path"] as String },
                    { it["httpMethod"] as String },
                    { it["signature"] as String }
                )
            )
            .toList()
    }

    private fun extractPaths(annotationValues: Map<String, Any?>?): List<String> {
        val paths = extractStringValues(annotationValues?.get("path")) + extractStringValues(annotationValues?.get("value"))
        return if (paths.isEmpty()) listOf("/") else paths
    }

    private fun extractHttpMethods(annotationName: String, annotationValues: Map<String, Any?>): List<String> {
        return when (annotationName) {
            "org.springframework.web.bind.annotation.GetMapping" -> listOf("GET")
            "org.springframework.web.bind.annotation.PostMapping" -> listOf("POST")
            "org.springframework.web.bind.annotation.PutMapping" -> listOf("PUT")
            "org.springframework.web.bind.annotation.DeleteMapping" -> listOf("DELETE")
            "org.springframework.web.bind.annotation.PatchMapping" -> listOf("PATCH")
            else -> extractStringValues(annotationValues["method"]).ifEmpty { listOf("REQUEST") }
        }
    }

    private fun extractStringValues(value: Any?): List<String> = when (value) {
        null -> emptyList()
        is String -> listOf(value)
        is Iterable<*> -> value.filterIsInstance<String>()
        is Array<*> -> value.filterIsInstance<String>()
        else -> emptyList()
    }

    private fun combinePaths(basePaths: List<String>, methodPaths: List<String>): List<String> {
        val bases = if (basePaths.isEmpty()) listOf("/") else basePaths
        val methods = if (methodPaths.isEmpty()) listOf("/") else methodPaths
        return bases.asSequence()
            .flatMap { base -> methods.asSequence().map { method -> normalizePath(base, method) } }
            .distinct()
            .toList()
    }

    private fun normalizePath(base: String, method: String): String {
        val basePart = base.trim().trim('/')
        val methodPart = method.trim().trim('/')
        return when {
            basePart.isEmpty() && methodPart.isEmpty() -> "/"
            basePart.isEmpty() -> "/$methodPart"
            methodPart.isEmpty() -> "/$basePart"
            else -> "/$basePart/$methodPart"
        }
    }
}
