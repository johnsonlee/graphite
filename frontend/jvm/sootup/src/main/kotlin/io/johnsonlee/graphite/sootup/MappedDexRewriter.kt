package io.johnsonlee.graphite.sootup

import io.johnsonlee.graphite.bytecode.ProguardMapping
import io.johnsonlee.graphite.graph.MemberTypeKey
import java.util.concurrent.ConcurrentHashMap
import org.jf.dexlib2.Opcode
import org.jf.dexlib2.ReferenceType
import org.jf.dexlib2.base.reference.BaseFieldReference
import org.jf.dexlib2.base.reference.BaseMethodReference
import org.jf.dexlib2.dexbacked.instruction.DexBackedInstruction35c
import org.jf.dexlib2.iface.ClassDef
import org.jf.dexlib2.iface.Field
import org.jf.dexlib2.iface.Method
import org.jf.dexlib2.iface.debug.DebugItem
import org.jf.dexlib2.iface.instruction.DualReferenceInstruction
import org.jf.dexlib2.iface.instruction.Instruction
import org.jf.dexlib2.iface.instruction.ReferenceInstruction
import org.jf.dexlib2.iface.reference.FieldReference
import org.jf.dexlib2.iface.reference.MethodReference
import org.jf.dexlib2.iface.reference.TypeReference
import org.jf.dexlib2.immutable.debug.ImmutableDebugItem
import org.jf.dexlib2.rewriter.Rewriter
import org.jf.dexlib2.rewriter.RewriterModule
import org.jf.dexlib2.rewriter.RewriterUtils
import org.jf.dexlib2.rewriter.Rewriters
import org.jf.dexlib2.rewriter.TypeRewriter

/** Declarations and instructions share the same reference rewriters. Look up each name with its original DEX key. */
internal class MappedDexRewriter(
    private val mapping: ProguardMapping,
    private val rawClasses: Map<String, ClassDef>
) : RewriterModule() {
    private val inheritedNames = ConcurrentHashMap<MemberTypeKey, String>()

    override fun getTypeRewriter(rewriters: Rewriters): Rewriter<String> = object : TypeRewriter() {
        override fun rewriteUnwrappedType(type: String): String = if (type.startsWith('L')) mapping.originalType(type) else type
    }

    override fun getFieldReferenceRewriter(rewriters: Rewriters): Rewriter<FieldReference> = Rewriter { field ->
        object : BaseFieldReference() {
            override fun getDefiningClass(): String = rewriters.typeRewriter.rewrite(field.definingClass)
            override fun getType(): String = rewriters.typeRewriter.rewrite(field.type)
            override fun getName(): String = memberName(field.definingClass, field.name, field.type, field is Field)
        }
    }

    override fun getMethodReferenceRewriter(rewriters: Rewriters): Rewriter<MethodReference> = Rewriter { method ->
        object : BaseMethodReference() {
            override fun getDefiningClass(): String = rewriters.typeRewriter.rewrite(method.definingClass)
            override fun getReturnType(): String = rewriters.typeRewriter.rewrite(method.returnType)
            override fun getParameterTypes(): List<String> = method.parameterTypes.map { rewriters.typeRewriter.rewrite(it.toString()) }
            override fun getName(): String = memberName(method.definingClass, method.name, method.descriptor(), method is Method)
        }
    }

    private fun memberName(owner: String, name: String, descriptor: String, declaration: Boolean): String {
        val original = mapping.originalMember(owner, name, descriptor)
        if (declaration || original != name || owner !in rawClasses) return original
        return inheritedNames.computeIfAbsent(MemberTypeKey(owner, name, descriptor), ::inheritedName)
    }

    // An instruction can spell Child.b even though only Base declares b. Resolve the name
    // before rewriting the hierarchy, retaining the instruction owner for Graphite's normal
    // method, static field and instance field resolution. An unmapped declaration hides its parents.
    private fun inheritedName(key: MemberTypeKey): String {
        val method = key.descriptor.startsWith('(')
        val visited = HashSet<String>()
        val pending = ArrayDeque<String>()
        pending.add(key.owner)
        while (pending.isNotEmpty()) {
            val owner = pending.removeFirst()
            val type = rawClasses[owner]
            if (type == null || !visited.add(owner)) continue
            val declares = if (method) {
                type.methods.any { it.name == key.name && it.descriptor() == key.descriptor }
            } else {
                type.fields.any { it.name == key.name && it.type == key.descriptor }
            }
            if (declares) return mapping.originalMember(owner, key.name, key.descriptor)
            // Methods search superclasses first. Fields search direct superinterfaces
            // recursively in declaration order before the superclass.
            type.superclass?.let(pending::addFirst)
            if (method) pending.addAll(type.interfaces) else type.interfaces.asReversed().forEach(pending::addFirst)
        }
        return key.name
    }

    private fun MethodReference.descriptor(): String = parameterTypes.joinToString("", "(", ")$returnType")

    override fun getDebugItemRewriter(rewriters: Rewriters): Rewriter<DebugItem> {
        // SootUp's DexBody only recognizes the immutable local-variable debug items.
        val delegate = super.getDebugItemRewriter(rewriters)
        return Rewriter { ImmutableDebugItem.of(delegate.rewrite(it)) }
    }

    override fun getInstructionRewriter(rewriters: Rewriters): Rewriter<Instruction> {
        val delegate = super.getInstructionRewriter(rewriters)
        return Rewriter { instruction ->
            when {
                // dexlib2 2.5.2 rejects dual references and call-site, method-handle and proto constants.
                instruction !is ReferenceInstruction || instruction is DualReferenceInstruction -> instruction
                instruction is DexBackedInstruction35c && instruction.opcode == Opcode.FILLED_NEW_ARRAY ->
                    mappedArray(instruction, rewriters)
                instruction.referenceType == ReferenceType.TYPE || instruction.referenceType == ReferenceType.FIELD ||
                    instruction.referenceType == ReferenceType.METHOD -> delegate.rewrite(instruction)
                else -> instruction
            }
        }
    }

    // SootUp's FilledNewArrayInstruction casts its input to this concrete instruction class.
    private fun mappedArray(input: DexBackedInstruction35c, rewriters: Rewriters): Instruction =
        object : DexBackedInstruction35c(input.dexFile, input.opcode, input.instructionStart) {
            override fun getReference(): TypeReference =
                RewriterUtils.rewriteTypeReference(rewriters.typeRewriter, input.reference as TypeReference)
        }
}
