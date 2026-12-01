import java.security.MessageDigest

description = "Graphite Core - A graph-based static analysis framework"

plugins {
    id("io.johnsonlee.sonatype-publish-plugin")
    id("org.jetbrains.kotlinx.kover") version "0.9.1"
    id("me.champeau.jmh")
}

kover {
    reports {
        filters {
            excludes {
                classes("*Benchmark*")
            }
        }
    }
}

dependencies {
    // Fastutil for memory-efficient primitive collections
    // This is the only external dependency - justified for performance
    api(libs.fastutil)

    testImplementation(libs.gson)

    jmh(libs.jmh.core)
    jmhAnnotationProcessor(libs.jmh.generator)
}

tasks.processTestResources {
    from(rootProject.file("backend/schema/tests/fixtures")) {
        include("*_producer.jsonl", "qualification_*.jsonl", "projection_*.json")
    }
}


// Publish the same generated historical contracts as the native reader.
tasks.processResources {
    from(rootProject.file("backend/schema/src/projection/legacy_capabilities.json")) {
        into("io/johnsonlee/graphite/schema/projection")
    }
}

// Preserve DefaultImpls entry points for existing binaries while new Graph capabilities
// use JVM defaults and remain forwardable by recompiled Kotlin Graph delegation.
tasks.withType<org.jetbrains.kotlin.gradle.tasks.KotlinCompile>().configureEach {
    compilerOptions.freeCompilerArgs.add("-Xjvm-default=all-compatibility")
}

// Compile the supplementary client against the frozen OLD contract, never this project's main output.
// Keep the historical client bytecode separately: its sources are documentation, not compilation inputs.
val legacyGraphFixture = kotlin.target.compilations.create("legacyGraphFixture") {
    val contract = layout.projectDirectory.file("src/test/fixtures/legacy-graph/contract/old-core.jar")
    defaultSourceSet.kotlin.apply {
        setSrcDirs(listOf("src/test/fixtures/legacy-graph/source"))
        setIncludes(setOf("LegacyDefaults.kt"))
    }
    // Do not associate this compilation with main/test: only the old contract and external dependencies are visible.
    compileDependencyFiles = files(contract, project.configurations.getByName("compileClasspath"))
    compileTaskProvider.configure {
        val options = compilerOptions as org.jetbrains.kotlin.gradle.dsl.KotlinJvmCompilerOptions
        options.freeCompilerArgs.set(listOf("-Xjvm-default=disable"))
        options.jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17)
        options.moduleName.set("legacy_graph_default_client")
        doFirst {
            val hash = MessageDigest.getInstance("SHA-256").digest(contract.asFile.readBytes())
                .joinToString("") { "%02x".format(it) }
            check(hash == "a9e258a69093f4664afe04229b971129fce0b23ff35ba647fe0294a2c97a62ff") {
                "Legacy Graph contract changed"
            }
            check(compilerOptions.freeCompilerArgs.get() == listOf("-Xjvm-default=disable")) {
                "Legacy fixture must retain the old compiler mode"
            }
        }
    }
}

dependencies {
    testImplementation(files("src/test/fixtures/legacy-graph/classes"))
    testImplementation(files(legacyGraphFixture.output.classesDirs))
}

// Exercise old static default-method call sites without placing the old contract on test runtime.
val compileLegacyApiCalls by tasks.registering(JavaCompile::class) {
    source(layout.projectDirectory.file("src/test/fixtures/legacy-graph/source/OldApiCalls.java"))
    classpath = files(layout.projectDirectory.file("src/test/fixtures/legacy-graph/contract/old-core.jar"),
        configurations.getByName("compileClasspath"))
    destinationDirectory.set(layout.buildDirectory.dir("classes/legacyApiCalls"))
    options.release.set(17)
    dependsOn(legacyGraphFixture.compileTaskProvider) // Reuse the frozen contract hash check.
}
dependencies {
    testImplementation(files(compileLegacyApiCalls.flatMap { it.destinationDirectory }))
}
tasks.test {
    doFirst {
        val oldContract = layout.projectDirectory.file("src/test/fixtures/legacy-graph/contract/old-core.jar").asFile.canonicalFile
        check(classpath.files.none { it.canonicalFile == oldContract }) {
            "The old contract must not be present at runtime; ABI calls must resolve against current core"
        }
    }
}
