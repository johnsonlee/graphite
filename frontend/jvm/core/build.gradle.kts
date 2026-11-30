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
