package io.johnsonlee.graphite.cli

import io.johnsonlee.graphite.input.AnalysisIdentity
import io.johnsonlee.graphite.input.FoldProvenance
import io.johnsonlee.graphite.input.FoldSites
import io.johnsonlee.graphite.input.LoaderConfig
import io.johnsonlee.graphite.sootup.androidPlatformJar
import io.johnsonlee.graphite.schema.InputContentDigest
import java.nio.file.Path

/** The existing fold-key content identity shared with producer provenance. */
object InputDigest {
    fun sha256(input: Path): String = InputContentDigest.sha256(input)
}

/** Where the keys of a `select` rule come from, and whether they may be folded on this build. */
internal object SelectionProvenance {

    /**
     * The provenance a key read off a graph of [input] built by this frontend with [config]
     * carries: the input's digest, the frontend's version and the options that decide which
     * classes the build reads (package filters, libraries, and the platform jar an APK build
     * reads, by content).
     */
    fun of(input: Path, config: LoaderConfig = LoaderConfig()): FoldProvenance = FoldProvenance(
        InputDigest.sha256(input),
        GraphiteVersionProvider().version.single().removePrefix("graphite "),
        AnalysisIdentity.of(config, androidPlatformJar(input, config)?.let(InputDigest::sha256))
    )

    /**
     * Why the keys of a resolved [fold] cannot be folded on the build [current] describes, or
     * `null` when they can (or the rule is not resolved): what differs, each as `this vs that`.
     */
    fun staleness(fold: FoldSites, current: FoldProvenance): String? {
        val provenance = fold.provenance
        return when {
            !fold.resolved -> null
            provenance == null -> "its '${FoldSites.SELECTED_KEY}' call sites carry no '${FoldSites.PROVENANCE_KEY}'"
            provenance != current -> "its '${FoldSites.SELECTED_KEY}' call sites were read off a build that differs from " +
                "this one in ${provenance.differences(current).joinToString("; ")} (theirs vs this build's)"
            else -> null
        }
    }
}
