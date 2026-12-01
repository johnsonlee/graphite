# Legacy Graph client ABI fixture

This fixture verifies linking and behavior across the addition of Graph.preservation, without reflection or recompiling the old Graph contract from candidate sources.

## Evidence, not interchangeable bytecode

`classes/` contains the already compiled OldClientGraph, OldClientKt and OldDefaultCalls, copied unchanged from `/private/tmp/graphite-preservation-core-abi/old-client/`. Their exact original sources are in `source/`, and file hashes are in `provenance.json`. The Kotlin client was compiled using Kotlin2.0.21's old JVM-default disabled mode against the sealed contract, not the current Graph. The Java helper makes three historical static calls to Graph.DefaultImpls: edgeCount, classOrigins and declaredTypes. Neither client source is recompiled by the normal test build.

`contract/old-core.jar` is the exact923,373-byte prior artifact, SHA256 `a9e258a69093f4664afe04229b971129fce0b23ff35ba647fe0294a2c97a62ff`. It came from the earlier cached worker build recorded in the provenance file. Its source Git revision was not independently bound: this is an exact binary-contract fixture, not a claim of a particular release build. Its Graph interface has no preservation method. This JAR is used ONLY to compile supplementary client source and is absent from test/runtime dependencies; the runtime Graph and its DefaultImpls always come from the current core module.

`source/LegacyDefaults.kt` is supplementary client source, not historically pre-existing bytes. It implements the old abstract Graph operations and lets the old-contract compiler generate ordinary default forwarders. `LegacyDefinitions` supplies a real override to prove the default localDefinitionsFor path retains ordered writes and dynamically dispatches. Unlike the sealed historical class files, this supplementary source is compiled by the test build. The ordinary `compileLegacyGraphFixtureKotlin` task compiles it against the hash-checked old JAR and external compile dependencies, with the old JVM-default mode. It does not read the candidate core class output. No production compiler mode changes.

The new preservation static bridge never existed in the old contract. `CurrentPreservationCaller.java` is explicitly a CURRENT Java caller; it must not be described as an old binary. The old binary inherits the new interface's null capability, while recompiled Kotlin delegation forwards a capability. Both behaviors have separate assertions.

## Reproduction and intended execution

When a validation window is available, normal execution is:

```
./gradlew :core:test --tests '*LegacyGraphAbiTest' --no-daemon --max-workers=2 \
  '-Dorg.gradle.jvmargs=-Xmx4g -XX:+UseG1GC -XX:+ExitOnOutOfMemoryError' \
  -Pkotlin.compiler.execution.strategy=in-process
```

Use JDK17 and the same4GiB/G1 ceiling for the test worker. This runs the supplementary old-contract compilation before the ordinary instrumented core tests; Kover instruments current application code, not this external fixture as application coverage. It retains the unchanged historical client classes.

For an independent regeneration of the three original classes, invoke Kotlin2.0.21 K2JVMCompiler on ONLY `OldClient.kt` with `-no-stdlib -no-reflect`, classpath consisting of `contract/old-core.jar`, Kotlin stdlib2.0.21 and Fastutil, default target1.8 and JVM-default disabled mode. Then javac17 compiles ONLY OldDefaultCalls.java against that same contract/dependency classpath. Use a fresh output directory; compare the resulting client code/provenance instead of overwriting the sealed bytes blindly. Compiler runtime dependencies are the official compiler-embeddable2.0.21, script-runtime2.0.21, reflect1.6.10, trove4j, coroutines and annotations used by the original isolated probe. Absolute source locations may affect debug metadata, so a byte mismatch is not authorization to silently replace the fixture.

## Deliberate scope and pending evidence

The five tests cover old linking, old/new delegation, unknown optional indexes versus available traversal, absent metadata versus recorded writes, exact method identity and cancellation propagation. They target Graph's18 old defaults plus the separately identified new preservation default/bridge. No claim is made about the other25 core compatibility bridge lines or whole-module100% coverage. Measured bridge coverage is reported separately; source-only assertions are not proof those bridges executed.
