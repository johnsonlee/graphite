import java.util.zip.ZipFile

description = "Graphite WebGraph Store - Disk-backed graph storage using WebGraph compression"

plugins {
    id("io.johnsonlee.sonatype-publish-plugin")
    id("org.jetbrains.kotlinx.kover") version "0.9.1"
    id("me.champeau.jmh")
}

// Shared JUnit/JMH assertions are harness code, never application classes. Keep this
// explicit so unrelated test output cannot silently enter the benchmark fat JAR.
val sharedWholeJarHarnessClasses = listOf(
    "ApprovedCorpusCounts",
    "CorpusBaseline",
    "DefinitionFingerprint",
    "EdgeCounts",
    "GateMeasurement",
    "LargeCorpusBaselines",
    "LargeCorpusValidation",
    "LargeCorpusValidationKt",
    "LongArrayBuilder",
    "PeakHeapSampler"
).map { "io.johnsonlee.graphite.webgraph.$it" }

fun isSharedWholeJarHarnessClass(entry: String): Boolean {
    if (!entry.endsWith(".class")) return false
    val className = entry.removeSuffix(".class").replace('/', '.')
    return sharedWholeJarHarnessClasses.any { className == it || className.startsWith("$it\$") }
}

kover {
    currentProject {
        instrumentation {
            disabledForTestTasks.add("largeCorpusTest")
        }
    }
    reports {
        total {
            binary { file = layout.buildDirectory.file("reports/kover/platform.ic") }
        }
        filters {
            excludes {
                classes(*sharedWholeJarHarnessClasses.flatMap { listOf(it, "$it\$*") }.toTypedArray())
                classes(
                    "*Benchmark*",
                    "*Fixture64GraphPreparation*",
                    "*LargeBroadQueryPressureCounters",
                    "*GraphBuildPersist*",
                    // JMH-only helpers without Benchmark in their names; absent from the application JAR.
                    "io.johnsonlee.graphite.webgraph.SlowQueryShapesCorrectness",
                    "io.johnsonlee.graphite.webgraph.SlowQueryShapesWorkload",
                    "io.johnsonlee.graphite.webgraph.SlowQueryShapeCase",
                    "io.johnsonlee.graphite.webgraph.BroadQuery*",
                    "io.johnsonlee.graphite.webgraph.GcSnapshot"
                )
            }
        }
    }
}

// Share complete whole-JAR invariants between the JUnit entry points and isolated JMH forks.
kotlin.sourceSets.named("test") { kotlin.srcDir(rootProject.file("benchmark/jvm/src/main/kotlin")) }
kotlin.sourceSets.named("jmh") { kotlin.srcDir(rootProject.file("benchmark/jvm/src/main/kotlin")) }

tasks.processTestResources {
    from(rootProject.file("backend/schema/tests/fixtures")) {
        include("qualification_*.jsonl", "projection_v1.json")
    }
}

// Test the compiled fork hook under the ordinary test worker and coverage agent.
kotlin.target.compilations.named("test") {
    associateWith(kotlin.target.compilations.getByName("jmh"))
}

val androidIntegrationFixture: Configuration by configurations.creating
androidIntegrationFixture.isTransitive = false
val androidDeclaredTypesFixture: Configuration by configurations.creating
androidDeclaredTypesFixture.isTransitive = false
val largeCorpusFixtures: Configuration by configurations.creating
largeCorpusFixtures.isTransitive = false
val asmVersion = libs.versions.asm.get()
val graphOverrideProperties = listOf(
    "android.graph.path",
    "tika.graph.path",
    "hive.graph.path",
    "kotlin.compiler.graph.path"
)

// The writer records its version in every graph manifest (`@producer graphite-jvm <version>`).
tasks.named<ProcessResources>("processResources") {
    val producerVersion = project.version.toString()
    inputs.property("producerVersion", producerVersion)
    filesMatching("io/johnsonlee/graphite/webgraph/producer.properties") { expand("version" to producerVersion) }
}

dependencies {
    add("jmhImplementation", kotlin("test"))
    testImplementation("com.google.jimfs:jimfs:1.3.0")
    add("jmhImplementation", libs.gson)
    testImplementation(libs.gson)
    api(project(":core"))
    implementation(libs.webgraph)
    implementation(libs.guava)
    implementation(libs.gson)
    implementation(libs.jna)
    testImplementation(project(":cypher"))
    testImplementation(project(":sootup"))
    testImplementation(testFixtures(project(":sootup")))
    add(
        androidDeclaredTypesFixture.name,
        project(path = ":sootup", configuration = "frontendCorrectnessAndroidApk")
    )
    testImplementation(libs.asm)
    testImplementation("org.ow2.asm:asm-tree:$asmVersion")
    add(androidIntegrationFixture.name, libs.android.all)
    add(largeCorpusFixtures.name, libs.tika.app)
    add(largeCorpusFixtures.name, libs.hive.exec)
    add(largeCorpusFixtures.name, libs.kotlin.compiler.embeddable)

    jmh(project(":cypher"))
    jmh(project(":sootup"))
    jmh(libs.jmh.core)
    jmhAnnotationProcessor(libs.jmh.generator)
    jmh("org.ow2.asm:asm:$asmVersion")
    jmh("org.ow2.asm:asm-tree:$asmVersion")
    jmh("org.ow2.asm:asm-util:$asmVersion")
    jmh("org.ow2.asm:asm-commons:$asmVersion")
    jmh("org.ow2.asm:asm-analysis:$asmVersion")
}

configurations.matching { it.name.startsWith("jmh", ignoreCase = true) }.configureEach {
    resolutionStrategy.force(
        "org.ow2.asm:asm:$asmVersion",
        "org.ow2.asm:asm-tree:$asmVersion",
        "org.ow2.asm:asm-util:$asmVersion",
        "org.ow2.asm:asm-commons:$asmVersion",
        "org.ow2.asm:asm-analysis:$asmVersion"
    )
}

// The benchmarks compile against the versions they run with. `:sootup` exposes sootup.core as API
// (its extension SPI names SootClass and SootMethod), and on a compile classpath alone sootup.core's
// guava selects error_prone_annotations 2.47.0, where the runtime classpath, which also holds
// `:sootup`'s implementation dependencies, selects 2.48.0. A build that had only ever resolved the
// runtime versions then needed one more download for a jar nothing runs with, and the benchmark
// job, which restores its dependency cache read-only, lost its head build to that download.
configurations.named("jmhCompileClasspath") {
    shouldResolveConsistentlyWith(configurations.getByName("jmhRuntimeClasspath"))
}

val integrationFixtureJvmArgs = providers.provider {
    val fixtures = (androidIntegrationFixture.resolve() + largeCorpusFixtures.resolve()).associateBy { it.name }
    fun fixturePath(property: String, matcher: (String) -> Boolean): String {
        return System.getProperty(property)
            ?: fixtures.entries.single { matcher(it.key) }.value.absolutePath
    }
    buildList {
        add("-Dandroid.jar.path=${fixturePath("android.jar.path") { it.startsWith("android-all-") }}")
        add("-Dtika.jar.path=${fixturePath("tika.jar.path") { it.startsWith("tika-app-") }}")
        add("-Dhive.jar.path=${fixturePath("hive.jar.path") { it.startsWith("hive-exec-") }}")
        add(
            "-Dkotlin.compiler.jar.path=" + fixturePath("kotlin.compiler.jar.path") {
                it.startsWith("kotlin-compiler-embeddable-")
            }
        )
        graphOverrideProperties.forEach { property ->
            System.getProperty(property)?.let { value -> add("-D$property=$value") }
        }
    }
}

val prepareBenchmarkFixtures by tasks.registering(Sync::class) {
    description = "Resolves all real-corpus JARs for external benchmark harnesses"
    group = "benchmark"
    from(androidIntegrationFixture)
    from(largeCorpusFixtures)
    into(layout.buildDirectory.dir("benchmark-fixtures"))
}

// Correctness entrypoints remain in the standalone harness JAR and are exercised by unit tests.
// includeTests=false below prevents the reverse dependency or packaging tests into that JAR.
sourceSets.test {
    // The node record's one definition, which the codecs of both languages are tested against.
    resources.srcDir(rootProject.file("backend/storage/schema"))
    // The graph directory the Rust importer writes (`importer-graph/`), which the JVM reader must open.
    resources.srcDir(rootProject.file("backend/storage/fixtures"))
    compileClasspath += sourceSets.named("jmh").get().output
    runtimeClasspath += sourceSets.named("jmh").get().runtimeClasspath
}

jmh {
    includeTests.set(false)
    val filter = project.findProperty("jmh.filter") as String?
    if (filter != null) {
        includes.set(listOf(filter))
    }
    failOnError.set(true)
    jvmArgsAppend.addAll(integrationFixtureJvmArgs)
}

val verifyJmhJarExcludesTests by tasks.registering {
    description = "Rejects test leakage into JMH and shared harness leakage into the application JAR"
    group = "verification"
    val jmhJar = tasks.named<Jar>("jmhJar")
    val applicationJar = tasks.named<Jar>("jar")
    val testOutput = sourceSets.test.get().output
    dependsOn(jmhJar, applicationJar, tasks.named("testClasses"))
    inputs.file(jmhJar.flatMap { it.archiveFile })
    inputs.file(applicationJar.flatMap { it.archiveFile })
    inputs.files(testOutput)

    doLast {
        val testEntries = testOutput.files.flatMap { root ->
            if (!root.exists()) {
                emptyList()
            } else {
                root.walkTopDown()
                    .filter(File::isFile)
                    .map { it.relativeTo(root).invariantSeparatorsPath }
                    .toList()
            }
        }.toSet()
        val archive = jmhJar.get().archiveFile.get().asFile
        val leakedEntries = ZipFile(archive).use { zip ->
            zip.entries().asSequence()
                .map { it.name }
                .filter(testEntries::contains)
                .filterNot(::isSharedWholeJarHarnessClass)
                .sorted()
                .toList()
        }
        check(leakedEntries.isEmpty()) {
            "JMH JAR contains test output:\n${leakedEntries.joinToString("\n")}"
        }
        val leakedHarness = ZipFile(applicationJar.get().archiveFile.get().asFile).use { zip ->
            zip.entries().asSequence()
                .map { it.name }
                .filter(::isSharedWholeJarHarnessClass)
                .sorted()
                .toList()
        }
        check(leakedHarness.isEmpty()) {
            "Application JAR contains shared benchmark harness:\n${leakedHarness.joinToString("\n")}"
        }
    }
}

val validateJmhGraphOverrides by tasks.registering(JavaExec::class) {
    description = "Validates explicit persisted-graph JMH overrides before benchmark forks start"
    group = "verification"
    classpath = sourceSets.named("jmh").get().runtimeClasspath
    mainClass.set("io.johnsonlee.graphite.webgraph.BenchmarkCorpusPreflight")
    graphOverrideProperties.forEach { property ->
        System.getProperty(property)?.let { value -> systemProperty(property, value) }
    }
    onlyIf { graphOverrideProperties.any { property -> System.getProperty(property) != null } }
}

tasks.named("jmh") {
    dependsOn(validateJmhGraphOverrides)
}

tasks.test {
    maxHeapSize = "4g"
    // The Android fixture must prove the 4 GiB gate without inheriting heap from prior tests.
    forkEvery = 1
    // Two classes at a time, each still in its own fresh JVM. The Android gate is one class and
    // more than half of this task's test time; run alone it left the other classes waiting behind
    // it, and the task took 9 minutes where 5 do. Two 4 GiB heaps stay within a 16 GiB runner.
    maxParallelForks = 2
    exclude("**/*CorpusPerformanceGateTest.class")
    inputs.files(androidDeclaredTypesFixture).withPropertyName("androidDeclaredTypesFixture")
    doFirst {
        // The Gradle test worker's java.class.path may contain only the worker bootstrap JAR.
        systemProperty("graphite.lease.test.classpath", classpath.asPath)
        systemProperty(
            "android.declared.types.fixture",
            androidDeclaredTypesFixture.singleFile.absolutePath
        )
        androidIntegrationFixture.resolve().forEach { jar ->
            when {
                jar.name.startsWith("android-all-") -> systemProperty("android.jar.path", jar.absolutePath)
            }
        }
    }
}

val largeCorpusTest by tasks.registering(Test::class) {
    description = "Runs Tika, Hive, and Kotlin compiler gates in isolated 4 GiB JVMs"
    group = "verification"
    testClassesDirs = sourceSets.test.get().output.classesDirs
    classpath = sourceSets.test.get().runtimeClasspath
    include("**/*CorpusPerformanceGateTest.class")
    maxHeapSize = "4g"
    maxParallelForks = 1
    forkEvery = 1
    failFast = true
    doNotTrackState("Large-corpus timing and heap gates must execute on every invocation")
    shouldRunAfter(tasks.test)
    systemProperty("large.corpus.record", System.getProperty("large.corpus.record", "false"))
    testLogging {
        events("passed", "skipped", "failed", "standardOut")
        showStandardStreams = true
        showExceptions = true
        showStackTraces = true
    }
    doFirst {
        largeCorpusFixtures.resolve().forEach { jar ->
            when {
                jar.name.startsWith("tika-app-") -> systemProperty("tika.jar.path", jar.absolutePath)
                jar.name.startsWith("hive-exec-") -> systemProperty("hive.jar.path", jar.absolutePath)
                jar.name.startsWith("kotlin-compiler-embeddable-") ->
                    systemProperty("kotlin.compiler.jar.path", jar.absolutePath)
            }
        }
    }
}

tasks.named("check") {
    dependsOn(largeCorpusTest, verifyJmhJarExcludesTests)
}
