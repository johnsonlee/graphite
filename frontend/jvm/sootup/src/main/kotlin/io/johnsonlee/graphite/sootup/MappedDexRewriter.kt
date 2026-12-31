package io.johnsonlee.graphite.sootup

import io.johnsonlee.graphite.bytecode.ProguardMapping
import org.jf.dexlib2.Opcode
import org.jf.dexlib2.ReferenceType
import org.jf.dexlib2.base.reference.BaseFieldReference
import org.jf.dexlib2.base.reference.BaseMethodReference
import org.jf.dexlib2.dexbacked.instruction.DexBackedInstruction35c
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
internal class MappedDexRewriter(private val mapping: ProguardMapping) : RewriterModule() {
    override fun getTypeRewriter(rewriters: Rewriters): Rewriter<String> = object : TypeRewriter() {
        override fun rewriteUnwrappedType(type: String): String = if (type.startsWith('L')) mapping.originalType(type) else type
    }

    override fun getFieldReferenceRewriter(rewriters: Rewriters): Rewriter<FieldReference> = Rewriter { field ->
        object : BaseFieldReference() {
            override fun getDefiningClass(): String = rewriters.typeRewriter.rewrite(field.definingClass)
            override fun getType(): String = rewriters.typeRewriter.rewrite(field.type)
            override fun getName(): String = mapping.originalMember(field.definingClass, field.name, field.type)
        }
    }

    override fun getMethodReferenceRewriter(rewriters: Rewriters): Rewriter<MethodReference> = Rewriter { method ->
        object : BaseMethodReference() {
            override fun getDefiningClass(): String = rewriters.typeRewriter.rewrite(method.definingClass)
            override fun getReturnType(): String = rewriters.typeRewriter.rewrite(method.returnType)
            override fun getParameterTypes(): List<String> = method.parameterTypes.map { rewriters.typeRewriter.rewrite(it.toString()) }
            override fun getName(): String {
                val descriptor = method.parameterTypes.joinToString("", "(", ")${method.returnType}")
                return mapping.originalMember(method.definingClass, method.name, descriptor)
            }
        }
    }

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
