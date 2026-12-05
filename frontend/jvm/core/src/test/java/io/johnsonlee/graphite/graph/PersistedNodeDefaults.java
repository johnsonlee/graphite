package io.johnsonlee.graphite.graph;

import io.johnsonlee.graphite.core.Node;
import java.util.List;
import kotlin.Unit;
import kotlin.jvm.functions.Function0;
import kotlin.sequences.Sequence;

/** Current compatibility entry points; these new APIs are not claimed to exist in the frozen old contract. */
public final class PersistedNodeDefaults {
    private PersistedNodeDefaults() {}

    public static boolean columns(PersistedNodeIntegrity graph, Class<? extends Node> type, Function0<Unit> check) {
        return PersistedNodeIntegrity.DefaultImpls.checkedColumnLayout(graph, type, check);
    }
    public static <T extends Node> Sequence<T> strings(
            PersistedNodeIntegrity graph, Class<T> type, StringPropertyPredicate predicate,
            int limit, GraphWorkConsumer work, Function0<Unit> check) {
        return PersistedNodeIntegrity.DefaultImpls.checkedStringNodes(graph, type, predicate, limit, work, check);
    }
    public static <T extends Node> Sequence<T> strings(
            PersistedNodeIntegrity graph, Class<T> type, List<StringPropertyPredicate> predicates,
            int limit, GraphWorkConsumer work, Function0<Unit> check) {
        return PersistedNodeIntegrity.DefaultImpls.checkedStringNodes(graph, type, predicates, limit, work, check);
    }
    public static List<StringPropertyProjectionRow> rows(
            PersistedNodeIntegrity graph, Class<? extends Node> type, List<StringPropertyPredicate> predicates,
            List<String> properties, int limit, GraphWorkConsumer work, Function0<Unit> check) {
        return PersistedNodeIntegrity.DefaultImpls.checkedStringRows(graph, type, predicates, properties, limit, work, check);
    }
}
