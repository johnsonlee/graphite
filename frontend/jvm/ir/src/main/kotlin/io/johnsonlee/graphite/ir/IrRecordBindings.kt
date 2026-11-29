// Generated from schema/legacy-ir-bindings.json and the legacy node/edge catalogues.
package io.johnsonlee.graphite.ir

import io.johnsonlee.graphite.core.AnnotationNode
import io.johnsonlee.graphite.core.BooleanConstant
import io.johnsonlee.graphite.core.BranchComparison
import io.johnsonlee.graphite.core.CallEdge
import io.johnsonlee.graphite.core.CallSiteNode
import io.johnsonlee.graphite.core.ClassConstant
import io.johnsonlee.graphite.core.ControlFlowEdge
import io.johnsonlee.graphite.core.DataFlowEdge
import io.johnsonlee.graphite.core.DoubleConstant
import io.johnsonlee.graphite.core.Edge
import io.johnsonlee.graphite.core.EnumConstant
import io.johnsonlee.graphite.core.FieldNode
import io.johnsonlee.graphite.core.FloatConstant
import io.johnsonlee.graphite.core.IntConstant
import io.johnsonlee.graphite.core.LocalVariable
import io.johnsonlee.graphite.core.LongConstant
import io.johnsonlee.graphite.core.Node
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.NullConstant
import io.johnsonlee.graphite.core.ParameterNode
import io.johnsonlee.graphite.core.ResourceEdge
import io.johnsonlee.graphite.core.ResourceFileNode
import io.johnsonlee.graphite.core.ResourceValueNode
import io.johnsonlee.graphite.core.ReturnNode
import io.johnsonlee.graphite.core.StringConstant
import io.johnsonlee.graphite.core.TypeEdge

private fun IrReader.decodeIrComparison(p: io.johnsonlee.graphite.ir.v1.BranchComparison) =
    BranchComparison(comparisonOp(p.operator), reference(p.comparand))

@Suppress("CyclomaticComplexMethod", "LongMethod") // Static protobuf oneof dispatch.
internal fun IrReader.decodeIrNode(input: io.johnsonlee.graphite.ir.v1.Node, id: NodeId): Node =
    when (input.kindCase) {
        io.johnsonlee.graphite.ir.v1.Node.KindCase.INT_CONSTANT -> {
            val p = input.intConstant
            IntConstant(id, p.value)
        }
        io.johnsonlee.graphite.ir.v1.Node.KindCase.STRING_CONSTANT -> {
            val p = input.stringConstant
            StringConstant(id, string(p.value))
        }
        io.johnsonlee.graphite.ir.v1.Node.KindCase.LONG_CONSTANT -> {
            val p = input.longConstant
            LongConstant(id, p.value)
        }
        io.johnsonlee.graphite.ir.v1.Node.KindCase.FLOAT_CONSTANT -> {
            val p = input.floatConstant
            FloatConstant(id, p.value)
        }
        io.johnsonlee.graphite.ir.v1.Node.KindCase.DOUBLE_CONSTANT -> {
            val p = input.doubleConstant
            DoubleConstant(id, p.value)
        }
        io.johnsonlee.graphite.ir.v1.Node.KindCase.BOOLEAN_CONSTANT -> {
            val p = input.booleanConstant
            BooleanConstant(id, p.value)
        }
        io.johnsonlee.graphite.ir.v1.Node.KindCase.NULL_CONSTANT -> {
            NullConstant(id)
        }
        io.johnsonlee.graphite.ir.v1.Node.KindCase.ENUM_CONSTANT -> {
            val p = input.enumConstant
            EnumConstant(id, type(p.enumType), string(p.enumName), p.constructorArgsList.map(::value))
        }
        io.johnsonlee.graphite.ir.v1.Node.KindCase.LOCAL_VARIABLE -> {
            val p = input.localVariable
            LocalVariable(id, string(p.name), type(p.type), method(p.method))
        }
        io.johnsonlee.graphite.ir.v1.Node.KindCase.FIELD -> {
            val p = input.field
            FieldNode(id, field(p.field), p.isStatic)
        }
        io.johnsonlee.graphite.ir.v1.Node.KindCase.PARAMETER -> {
            val p = input.parameter
            ParameterNode(id, p.index, type(p.type), method(p.method))
        }
        io.johnsonlee.graphite.ir.v1.Node.KindCase.RETURN -> {
            val p = input.`return`
            ReturnNode(id, method(p.method), if (p.hasActualType()) type(p.actualType) else null)
        }
        io.johnsonlee.graphite.ir.v1.Node.KindCase.CALL_SITE -> {
            val p = input.callSite
            if (p.hasOrdinal() || p.hasOrigin()) requireIrVersion(2)
            val ordinal = if (p.hasOrdinal()) p.ordinal else null
            val origin = if (p.hasOrigin()) derivedOrigin(ordinal, p.origin) else null
            CallSiteNode(
                id,
                method(p.caller),
                method(p.callee),
                if (p.hasLine()) p.line else null,
                if (p.hasReceiver()) reference(p.receiver) else null,
                p.argumentsList.map(::reference),
                ordinal,
                origin)
        }
        io.johnsonlee.graphite.ir.v1.Node.KindCase.ANNOTATION -> {
            val p = input.annotation
            AnnotationNode(
                id,
                p.name,
                p.className,
                p.memberName,
                p.valuesList.associate { it.name to value(it.value) }).also(::registerAnnotation)
        }
        io.johnsonlee.graphite.ir.v1.Node.KindCase.RESOURCE_VALUE -> {
            val p = input.resourceValue
            ResourceValueNode(
                id,
                p.path,
                p.key,
                value(p.value),
                p.format,
                if (p.hasProfile()) p.profile else null)
        }
        io.johnsonlee.graphite.ir.v1.Node.KindCase.RESOURCE_FILE -> {
            val p = input.resourceFile
            ResourceFileNode(id, p.path, p.source, p.format, if (p.hasProfile()) p.profile else null)
        }
        io.johnsonlee.graphite.ir.v1.Node.KindCase.CLASS_CONSTANT -> {
            requireIrVersion(2)
            val p = input.classConstant
            ClassConstant(id, string(p.descriptorString))
        }
        io.johnsonlee.graphite.ir.v1.Node.KindCase.KIND_NOT_SET ->
            throw IrFormatException("IR node ${input.id} has no kind")
    }

@Suppress("CyclomaticComplexMethod", "LongMethod") // Static protobuf oneof dispatch.
internal fun IrReader.decodeIrEdge(input: io.johnsonlee.graphite.ir.v1.Edge, from: NodeId, to: NodeId): Edge =
    when (input.kindCase) {
        io.johnsonlee.graphite.ir.v1.Edge.KindCase.DATA_FLOW -> {
            val p = input.dataFlow
            DataFlowEdge(from, to, dataFlowKind(p.kind))
        }
        io.johnsonlee.graphite.ir.v1.Edge.KindCase.CALL -> {
            val p = input.call
            CallEdge(from, to, p.isVirtual, p.isDynamic)
        }
        io.johnsonlee.graphite.ir.v1.Edge.KindCase.TYPE -> {
            val p = input.type
            TypeEdge(from, to, typeRelation(p.kind))
        }
        io.johnsonlee.graphite.ir.v1.Edge.KindCase.CONTROL_FLOW -> {
            val p = input.controlFlow
            ControlFlowEdge(
                from,
                to,
                controlFlowKind(p.kind),
                if (p.hasComparison()) decodeIrComparison(p.comparison) else null)
        }
        io.johnsonlee.graphite.ir.v1.Edge.KindCase.RESOURCE -> {
            val p = input.resource
            ResourceEdge(from, to, resourceRelation(p.kind))
        }
        io.johnsonlee.graphite.ir.v1.Edge.KindCase.KIND_NOT_SET ->
            throw IrFormatException("IR edge ${input.from} -> ${input.to} has no kind")
    }
