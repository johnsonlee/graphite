import org.gradle.api.component.AdhocComponentWithVariants
import org.jetbrains.kotlin.gradle.dsl.KotlinJvmProjectExtension
import org.jetbrains.kotlin.gradle.tasks.KotlinCompile

description = "Graphite SootUp Adapter - SootUp-based bytecode analysis backend"

plugins {
    id("io.johnsonlee.sonatype-publish-plugin")
    id("java-test-fixtures")
    id("org.jetbrains.kotlinx.kover") version "0.9.1"
    id("me.champeau.jmh")
}

// Test fixtures are shared inside this build but are not part of the published SootUp API.
(components["java"] as AdhocComponentWithVariants).apply {
    withVariantsFromConfiguration(configurations["testFixturesApiElements"]) { skip() }
    withVariantsFromConfiguration(configurations["testFixturesRuntimeElements"]) { skip() }
}

kover {
    currentProject {
        instrumentation {
            // Instrument project code, including our classes in SootUp's namespace. Transforming
            // external APK dependencies can overflow the coverage agent's stack and leave the
            // upstream identifier cache locked, blocking later concurrent loads.
            includedClasses.addAll(
                "io.johnsonlee.graphite.*",
                "sootup.apk.frontend.dexpler.Graphite*",
                "sootup.java.bytecode.frontend.conversion.Graphite*",
                "sootup.java.bytecode.frontend.conversion.ParsedDeclarationSource*",
                "sootup.java.core.Graphite*"
            )
        }
    }
    reports {
        filters {
            excludes {
                classes("*Benchmark*")
                // Kotlin lambda fixtures are loaded as bytecode by tests, never executed
                classes("sample.kotlinlambda.*")
                // Frontend correctness fixtures are analyzed as external applications, never executed
                classes("fixture.frontend.*")
            }
        }
    }
}

val integrationFixtures: Configuration by configurations.creating
integrationFixtures.isTransitive = false
val asmVersion = libs.versions.asm.get()

// Small, deliberately controlled programs used by FrontendCorrectnessGateTest. They are kept
// outside the test runtime classpath so the only way the test can observe them is through the
// frontend under test. Their expected semantics live in a separate, hand-authored manifest.
val frontendCorrectnessJavaFixtures = sourceSets.create("frontendCorrectnessJavaFixtures")
val frontendCorrectnessAndroidFixtures = sourceSets.create("frontendCorrectnessAndroidFixtures") {
    java.setSrcDirs(listOf("src/fixtures/android/java"))
}
val frontendCorrectnessKotlinFixtures = sourceSets.create("frontendCorrectnessKotlinFixtures") {
    java.setSrcDirs(emptyList<String>())
    resources.setSrcDirs(emptyList<String>())
}
extensions.getByType(KotlinJvmProjectExtension::class.java).sourceSets
    .getByName(frontendCorrectnessKotlinFixtures.name)
    .kotlin.setSrcDirs(listOf("src/fixtures/kotlin"))

dependencies {
    api(project(":core"))

    // GraphiteExtension.visit(SootClass, ...) and GraphiteContext.toMethodDescriptor(SootMethod) are this module's
    // extension SPI: a module that implements an extension compiles against these types, so they are API.
    api(libs.sootup.core)
    implementation(libs.sootup.java.core)
    implementation(libs.sootup.java.bytecode.frontend)
    implementation(libs.sootup.apk.frontend)
    implementation(libs.sootup.callgraph)
    implementation(libs.dexlib2)  // For generic Signature annotations in DEX files
    implementation(libs.asm)  // For parsing generic signatures from bytecode
    implementation(libs.gson)

    // Test dependencies - real libraries for integration testing
    testImplementation(libs.ff4j.core)
    testImplementation(libs.spring.web)
    testImplementation(libs.jackson.annotations)
    testImplementation(libs.gson)
    testImplementation(libs.guava)

    // Lombok for testing Lombok-generated code analysis
    testCompileOnly(libs.lombok)
    testAnnotationProcessor(libs.lombok)

    // JMH benchmark dependencies
    jmh(libs.jmh.core)
    jmhAnnotationProcessor(libs.jmh.generator)
    jmh("org.ow2.asm:asm:$asmVersion")
    jmh("org.ow2.asm:asm-tree:$asmVersion")
    jmh("org.ow2.asm:asm-util:$asmVersion")
    jmh("org.ow2.asm:asm-commons:$asmVersion")
    jmh("org.ow2.asm:asm-analysis:$asmVersion")
    add(integrationFixtures.name, libs.android.all)
    add(integrationFixtures.name, libs.tika.app)
    add(integrationFixtures.name, libs.hive.exec)
    add(integrationFixtures.name, libs.kotlin.compiler.embeddable)
    add(frontendCorrectnessKotlinFixtures.implementationConfigurationName, "org.jetbrains.kotlin:kotlin-stdlib:$embeddedKotlinVersion")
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

val integrationFixtureJvmArgs = providers.provider {
    val fixtures = integrationFixtures.resolve().associateBy { it.name }
    fun fixturePath(property: String, matcher: (String) -> Boolean): String {
        return System.getProperty(property)
            ?: fixtures.entries.single { matcher(it.key) }.value.absolutePath
    }
    listOf(
        "-Dandroid.jar.path=${fixturePath("android.jar.path") { it.startsWith("android-all-") }}",
        "-Dtika.jar.path=${fixturePath("tika.jar.path") { it.startsWith("tika-app-") }}",
        "-Dhive.jar.path=${fixturePath("hive.jar.path") { it.startsWith("hive-exec-") }}",
        "-Dkotlin.compiler.jar.path=" + fixturePath("kotlin.compiler.jar.path") {
            it.startsWith("kotlin-compiler-embeddable-")
        }
    )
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

// Kotlin lambda fixtures, compiled once per code-generation strategy: `indy` (the Kotlin 2.x
// default, `invokedynamic` through LambdaMetafactory) and `class` (the Kotlin 1.x default, a
// synthetic class per lambda). Tests load both outputs as bytecode; neither is on a classpath.
val kotlinLambdaFixtureModes = mapOf(
    "Indy" to listOf("-Xlambdas=indy", "-Xsam-conversions=indy"),
    "Class" to listOf("-Xlambdas=class", "-Xsam-conversions=class")
)
val kotlinLambdaFixtureSets = kotlinLambdaFixtureModes.map { (mode, flags) ->
    val set = sourceSets.create("kotlinLambda${mode}Fixtures") {
        java.setSrcDirs(emptyList<String>())
        resources.setSrcDirs(emptyList<String>())
    }
    extensions.getByType(KotlinJvmProjectExtension::class.java).sourceSets.getByName(set.name)
        .kotlin.setSrcDirs(listOf("src/kotlinLambdaFixtures/kotlin"))
    dependencies.add(set.implementationConfigurationName, "org.jetbrains.kotlin:kotlin-stdlib:$embeddedKotlinVersion")
    val compile = tasks.named<KotlinCompile>(set.getCompileTaskName("kotlin")) {
        compilerOptions.freeCompilerArgs.addAll(flags)
    }
    Triple(mode, set, compile)
}

// The Kotlin `indy` fixtures desugared by D8 the way an Android build does (`--min-api 21`):
// every `invokedynamic` lambda becomes a synthetic `Outer$$ExternalSyntheticLambda<n>` class.
val d8: Configuration by configurations.creating { isTransitive = false }
dependencies { d8(libs.r8) }

// Produce a real DEX-bearing APK for the Android frontend. The fixture intentionally uses only
// java.lang and primitive arrays, so the correctness test can supply a deterministic empty
// platform JAR instead of depending on a developer machine's Android SDK.
val androidCorrectnessDexDir = layout.buildDirectory.dir("frontend-correctness/android-dex")
val buildFrontendCorrectnessAndroidDex by tasks.registering(JavaExec::class) {
    dependsOn(frontendCorrectnessAndroidFixtures.classesTaskName)
    val classes = frontendCorrectnessAndroidFixtures.output.classesDirs
    inputs.files(classes).withPropertyName("androidCorrectnessClasses")
    outputs.dir(androidCorrectnessDexDir)
    classpath = d8
    mainClass.set("com.android.tools.r8.D8")
    argumentProviders += CommandLineArgumentProvider {
        val output = androidCorrectnessDexDir.get().asFile
        listOf("--min-api", "21", "--output", output.absolutePath, "--lib", System.getProperty("java.home")) +
            classes.asFileTree.matching { include("**/*.class") }.files.map { it.absolutePath }
    }
    doFirst { androidCorrectnessDexDir.get().asFile.run { deleteRecursively(); mkdirs() } }
}

val packageFrontendCorrectnessAndroidApp by tasks.registering(Zip::class) {
    dependsOn(buildFrontendCorrectnessAndroidDex)
    from(androidCorrectnessDexDir)
    destinationDirectory.set(layout.buildDirectory.dir("frontend-correctness"))
    archiveFileName.set("frontend-correctness.apk")
}
val frontendCorrectnessAndroidApk by configurations.creating {
    isCanBeConsumed = true
    isCanBeResolved = false
}
artifacts {
    add(frontendCorrectnessAndroidApk.name, packageFrontendCorrectnessAndroidApp.flatMap { it.archiveFile }) {
        builtBy(packageFrontendCorrectnessAndroidApp)
    }
}
val packageFrontendCorrectnessJavaApp by tasks.registering(Jar::class) {
    dependsOn(frontendCorrectnessJavaFixtures.classesTaskName)
    from(frontendCorrectnessJavaFixtures.output)
    destinationDirectory.set(layout.buildDirectory.dir("frontend-correctness"))
    archiveFileName.set("frontend-correctness-java.jar")
}
val packageFrontendCorrectnessKotlinApp by tasks.registering(Jar::class) {
    dependsOn(frontendCorrectnessKotlinFixtures.classesTaskName)
    from(frontendCorrectnessKotlinFixtures.output)
    destinationDirectory.set(layout.buildDirectory.dir("frontend-correctness"))
    archiveFileName.set("frontend-correctness-kotlin.jar")
}
val (_, indyFixtureSet, indyFixtureCompile) = kotlinLambdaFixtureSets.single { it.first == "Indy" }
val desugarKotlinLambdaFixtures by tasks.registering(JavaExec::class) {
    val input = indyFixtureCompile.flatMap { it.destinationDirectory }
    val output = layout.buildDirectory.dir("classes/kotlin/kotlinLambdaDesugaredFixtures")
    val libraries = indyFixtureSet.compileClasspath
    inputs.dir(input).withPropertyName("classes")
    inputs.files(libraries).withPropertyName("libraries")
    outputs.dir(output)
    classpath = d8
    mainClass.set("com.android.tools.r8.D8")
    argumentProviders += CommandLineArgumentProvider {
        val out = output.get().asFile
        listOf("--classfile", "--min-api", "21", "--output", out.absolutePath, "--lib", System.getProperty("java.home")) +
            libraries.files.flatMap { listOf("--classpath", it.absolutePath) } +
            input.get().asFileTree.matching { include("**/*.class") }.files.map { it.absolutePath }
    }
    doFirst { output.get().asFile.run { deleteRecursively(); mkdirs() } }
}

tasks.test {
    val javaApp = packageFrontendCorrectnessJavaApp.flatMap { it.archiveFile }
    val kotlinApp = packageFrontendCorrectnessKotlinApp.flatMap { it.archiveFile }
    val androidApk = packageFrontendCorrectnessAndroidApp.flatMap { it.archiveFile }
    dependsOn(packageFrontendCorrectnessJavaApp)
    dependsOn(packageFrontendCorrectnessKotlinApp)
    dependsOn(packageFrontendCorrectnessAndroidApp)
    inputs.file(javaApp).withPropertyName("frontendCorrectnessJavaFixtures")
    inputs.file(kotlinApp).withPropertyName("frontendCorrectnessKotlinFixtures")
    inputs.file(androidApk).withPropertyName("frontendCorrectnessAndroidFixture")
    jvmArgumentProviders += CommandLineArgumentProvider {
        listOf(
            "-Dfrontend.correctness.java=${javaApp.get().asFile.absolutePath}",
            "-Dfrontend.correctness.kotlin=${kotlinApp.get().asFile.absolutePath}",
            "-Dfrontend.correctness.android=${androidApk.get().asFile.absolutePath}"
        )
    }
    kotlinLambdaFixtureSets.forEach { (mode, _, compile) ->
        val classesDir = compile.flatMap { it.destinationDirectory }
        inputs.files(classesDir).withPropertyName("kotlinLambda${mode}Fixtures")
        jvmArgumentProviders += CommandLineArgumentProvider {
            listOf("-Dkotlin.lambda.${mode.lowercase()}.fixtures=${classesDir.get().asFile.absolutePath}")
        }
    }
    val desugaredDir = desugarKotlinLambdaFixtures.map { it.outputs.files.singleFile }
    inputs.files(desugarKotlinLambdaFixtures).withPropertyName("kotlinLambdaDesugaredFixtures")
    jvmArgumentProviders += CommandLineArgumentProvider {
        listOf("-Dkotlin.lambda.desugared.fixtures=${desugaredDir.get().absolutePath}")
    }
}

// ResourceBundle's optional parent inspection is supported only when the caller opens java.util.
// Keep that JVM configuration isolated: the normal suite still verifies the closed-module fallback.
val resourceBundleOpenModulesTest by tasks.registering(Test::class) {
    description = "Verifies ResourceBundle parent traversal with the supported java.util module opening"
    group = "verification"
    testClassesDirs = sourceSets.test.get().output.classesDirs
    classpath = sourceSets.test.get().runtimeClasspath
    include("**/ResourceBundleOpenModulesTest.class")
    maxHeapSize = "4g"
    jvmArgs("--add-opens=java.base/java.util=ALL-UNNAMED")
    shouldRunAfter(tasks.test)
}
tasks.test { exclude("**/ResourceBundleOpenModulesTest.class") }
tasks.check { dependsOn(resourceBundleOpenModulesTest) }
