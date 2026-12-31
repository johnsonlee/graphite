package io.johnsonlee.graphite.input

import java.nio.file.Path
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue

class LoaderConfigTest {

    @Test
    fun `default values`() {
        val config = LoaderConfig()
        assertFalse(config.includeLibraries)
        assertTrue(config.includePackages.isEmpty())
        assertTrue(config.excludePackages.isEmpty())
        assertTrue(config.libraryFilters.isEmpty())
        assertFalse(config.buildCallGraph)
        assertTrue(config.extractAnnotations)
        assertTrue(config.trackCrossMethodFunctionalDispatch)
        assertEquals(CallGraphAlgorithm.CHA, config.callGraphAlgorithm)
        assertNull(config.androidSdk)
        assertNull(config.mappingFile)
        assertFalse(config.interproceduralDataflow)
        assertEquals(DependencyBodyScope.None, config.dependencyBodies)
        assertNull(config.verbose)
    }

    @Test
    fun `a dependency body scope needs the libraries loaded`() {
        val scope = DependencyBodyScope.Declared(packages = listOf("kotlin."))
        assertEquals(scope, LoaderConfig(includeLibraries = true, dependencyBodies = scope).dependencyBodies)
        assertEquals(
            "dependencyBodies needs includeLibraries: a library's bodies are analysed only once its classes are loaded",
            assertFailsWith<IllegalArgumentException> { LoaderConfig(dependencyBodies = scope) }.message
        )
    }

    @Test
    fun `CallGraphAlgorithm has 4 values`() {
        assertEquals(4, CallGraphAlgorithm.entries.size)
    }

    @Test
    fun `CallGraphAlgorithm values`() {
        val values = CallGraphAlgorithm.entries.map { it.name }
        assertTrue("CHA" in values)
        assertTrue("RTA" in values)
        assertTrue("VTA" in values)
        assertTrue("SPARK" in values)
    }

    @Test
    fun `custom config values`() {
        var verboseCalled = false
        val config = LoaderConfig(
            includeLibraries = true,
            includePackages = listOf("com.example"),
            excludePackages = listOf("com.example.internal"),
            libraryFilters = listOf("modular-*"),
            buildCallGraph = true,
            extractAnnotations = false,
            trackCrossMethodFunctionalDispatch = false,
            callGraphAlgorithm = CallGraphAlgorithm.RTA,
            androidSdk = Path.of("/opt/android-sdk"),
            mappingFile = Path.of("release/mapping.txt"),
            interproceduralDataflow = true,
            verbose = { verboseCalled = true }
        )

        assertTrue(config.includeLibraries)
        assertEquals(listOf("com.example"), config.includePackages)
        assertEquals(listOf("com.example.internal"), config.excludePackages)
        assertEquals(listOf("modular-*"), config.libraryFilters)
        assertTrue(config.buildCallGraph)
        assertFalse(config.extractAnnotations)
        assertFalse(config.trackCrossMethodFunctionalDispatch)
        assertEquals(CallGraphAlgorithm.RTA, config.callGraphAlgorithm)
        assertEquals(Path.of("/opt/android-sdk"), config.androidSdk)
        assertEquals(Path.of("release/mapping.txt"), config.mappingFile)
        assertTrue(config.interproceduralDataflow)

        config.verbose?.invoke("test")
        assertTrue(verboseCalled)
    }
}
