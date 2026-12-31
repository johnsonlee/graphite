package sootup.apk.frontend.dexpler

import java.nio.file.Path
import sootup.core.inputlocation.AnalysisInputLocation
import sootup.core.types.ClassType
import sootup.core.views.View

/**
 * SootUp keeps the selected definition package-private. Install a per-source view of it,
 * never changing the raw definition in DexResolver's process-wide APK cache.
 */
internal class GraphiteDexClassSource(
    view: View,
    location: AnalysisInputLocation,
    type: ClassType,
    path: Path,
    definition: DexLibWrapper.ClassInformation
) : DexClassSource(view, location, type, path) {
    init {
        classInformation = definition
    }
}

internal fun DexClassSource.selectedDefinition(): DexLibWrapper.ClassInformation? = classInformation
