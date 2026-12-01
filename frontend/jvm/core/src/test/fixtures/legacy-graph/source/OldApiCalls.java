package preservation.abi;

import io.johnsonlee.graphite.core.Node;
import io.johnsonlee.graphite.core.MethodDescriptor;
import io.johnsonlee.graphite.graph.*;
import io.johnsonlee.graphite.input.JvmMethodIdentity;
import io.johnsonlee.graphite.input.MethodFoldObservation;
import io.johnsonlee.graphite.schema.*;
import io.johnsonlee.graphite.schema.qualification.*;
import java.util.List;
import kotlin.sequences.Sequence;

/** Compiled against the frozen old core only; runtime must resolve these old invokestatic calls in current core. */
public final class OldApiCalls {
    private OldApiCalls() {}

    public static String identity(JvmMethodIdentity value) {
        return JvmMethodIdentity.DefaultImpls.getIdentity(value);
    }
    public static boolean agrees(MethodFoldObservation left, MethodFoldObservation right) {
        return MethodFoldObservation.DefaultImpls.agreesWith(left, right);
    }
    public static void charge(GraphWorkBatchConsumer value) { GraphWorkBatchConsumer.DefaultImpls.consume(value); }
    public static void charge(ParallelGraphWorkBatchConsumer value) { ParallelGraphWorkBatchConsumer.DefaultImpls.consume(value); }
    public static void charge(SerialGraphWorkBatchConsumer value) { SerialGraphWorkBatchConsumer.DefaultImpls.consume(value); }
    public static void charge(PreferredRawGraphWorkBatchConsumer value) { PreferredRawGraphWorkBatchConsumer.DefaultImpls.consume(value); }
    public static void charge(PreferredPersistedStringIndexGraphWorkBatchConsumer value) {
        PreferredPersistedStringIndexGraphWorkBatchConsumer.DefaultImpls.consume(value);
    }
    public static void charge(SplitGraphWorkBatchConsumer value) { SplitGraphWorkBatchConsumer.DefaultImpls.consume(value); }
    public static void charge(PreferredMappedStringIndexViewGraphWorkBatchConsumer value) {
        PreferredMappedStringIndexViewGraphWorkBatchConsumer.DefaultImpls.consume(value);
    }
    public static <T extends Node> Sequence<T> candidates(
            NodePropertyTextCandidates value, Class<T> type, List<String> fragments, GraphWorkConsumer work) {
        if (NodePropertyTextCandidates.DefaultImpls.getIncludesDeclaredTypeProperties(value)) {
            throw new AssertionError("Old provider cannot claim complete declared-type coverage");
        }
        return NodePropertyTextCandidates.DefaultImpls.propertyTextCandidates(value, type, fragments, work);
    }
    public static int presence(DeclaredTypeBinding value, Node node) {
        return DeclaredTypeBinding.DefaultImpls.nodePresence(value, node);
    }
    public static boolean immutable(ImmutableDeclaredTypeStorage value, DeclaredTypeTable table) {
        return ImmutableDeclaredTypeStorage.DefaultImpls.isImmutableTable(value, table);
    }
    public static List<MethodDescriptor> slice(
            StreamingMethodLookup value, MethodPattern pattern, int limit, MethodMetadataScanConsumer work) {
        return StreamingMethodLookup.DefaultImpls.methodSlice(value, pattern, limit, work);
    }
    public static void verifyAbsentMetadata(FactDataset value) {
        if (!FactDataset.DefaultImpls.getProjectionApplicability(value).isEmpty()
                || !FactDataset.DefaultImpls.getProjections(value).isEmpty()
                || FactDataset.DefaultImpls.qualificationItems(value).iterator().hasNext()
                || !FactDataset.DefaultImpls.getDependencies(value).isEmpty()
                || FactDataset.DefaultImpls.getQualification(value) != null) {
            throw new AssertionError("Old dataset defaults invented metadata");
        }
    }
    public static Support recordSupport(Resolver value, RecordRef reference, Work work) {
        return Resolver.DefaultImpls.externalRecordSupport(value, reference, work);
    }
    public static boolean hasClaim(Resolver value, Key key) { return Resolver.DefaultImpls.hasExternalClaim(value, key); }
    public static boolean hasBasis(Resolver value, Key key) { return Resolver.DefaultImpls.hasExternalBasis(value, key); }
    public static RunProvenance run(Resolver value, Key key) { return Resolver.DefaultImpls.externalRun(value, key); }
    public static Support claimSupport(Resolver value, Key key, Work work) {
        return Resolver.DefaultImpls.externalClaimSupport(value, key, work);
    }
    public static Support basisSupport(Resolver value, Key key, Work work) {
        return Resolver.DefaultImpls.externalBasisSupport(value, key, work);
    }
}
