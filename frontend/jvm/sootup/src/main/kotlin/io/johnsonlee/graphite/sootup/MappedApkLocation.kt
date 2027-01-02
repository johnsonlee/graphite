package io.johnsonlee.graphite.sootup

import io.johnsonlee.graphite.bytecode.ClassDeclarations
import io.johnsonlee.graphite.bytecode.ProguardMapping
import java.nio.file.Path
import java.util.Optional
import java.util.stream.Stream
import org.jf.dexlib2.iface.ClassDef
import org.jf.dexlib2.rewriter.DexRewriter
import sootup.apk.frontend.Util.DexUtil
import sootup.apk.frontend.dexpler.DexFileProvider
import sootup.apk.frontend.dexpler.DexLibWrapper.ClassInformation
import sootup.apk.frontend.dexpler.GraphiteDexClassSource
import sootup.apk.frontend.main.AndroidVersionInfo
import sootup.core.frontend.SootClassSource
import sootup.core.inputlocation.AnalysisInputLocation
import sootup.core.interceptor.BodyInterceptor
import sootup.core.model.SourceType
import sootup.core.types.ClassType
import sootup.core.views.View

/**
 * Expose the APK under original names before SootUp resolves classes or converts bodies.
 * The DEX wrappers are lazy and local to this load. Resources still come from the input APK.
 */
internal class MappedApkLocation(
    private val path: Path,
    version: AndroidVersionInfo,
    private val interceptors: List<BodyInterceptor>,
    private val mapping: ProguardMapping
) : AnalysisInputLocation {
    private val definitions = HashMap<String, ClassInformation>()

    init {
        // Follow ApkAnalysisInputLocation and DexLibWrapper's multidex order (last definition wins).
        DexUtil.setAndroidVersionInfo(version)
        // DEX references are rewritten lazily, after every class in every DEX has been indexed.
        val rawClasses = HashMap<String, ClassDef>()
        val rewriter = DexRewriter(MappedDexRewriter(mapping, rawClasses)).classDefRewriter
        for (dex in DexFileProvider.getInstance().getDexFromSource(path.toFile(), version.api_version)) {
            for (raw in dex.base.dexFile.classes) {
                val definition = rewriter.rewrite(raw)
                val name = DexUtil.dottedClassName(definition.type)
                val previous = rawClasses.put(raw.type, raw)
                require(previous != null || name !in definitions) {
                    "--mapping would merge distinct DEX classes into $name"
                }
                definitions[name] = ClassInformation(dex.base, definition)
            }
        }
    }

    override fun getClassSource(type: ClassType, view: View): Optional<out SootClassSource> =
        Optional.ofNullable(definitions[type.fullyQualifiedName]?.let { GraphiteDexClassSource(view, this, type, path, it) })

    override fun getClassSources(view: View): Stream<out SootClassSource> =
        definitions.entries.stream().map { (name, definition) ->
            GraphiteDexClassSource(view, this, view.identifierFactory.getClassType(name), path, definition)
        }

    override fun getSourceType(): SourceType = SourceType.Application

    override fun getBodyInterceptors(): List<BodyInterceptor> = interceptors

    fun declarations(names: Set<String>, warning: (String) -> Unit): Map<String, ClassDeclarations> =
        DexClassDeclarations.read(
            definitions.values.asSequence().map { it.classDefinition }, names, warning,
            signatureClassName = mapping::originalClass
        ).onEach { (owner, declaration) ->
            // A partial mapping may rename a member onto a DEX declaration missing from the map.
            val identities = HashSet<Pair<String, String>>()
            for (member in declaration.fields.asSequence() + declaration.methods.asSequence()) {
                require(identities.add(member.name to member.descriptor)) {
                    "--mapping would merge DEX members into $owner.${member.name} ${member.descriptor}"
                }
            }
        }
}
