package preservation.abi;
import io.johnsonlee.graphite.graph.Graph;
public final class OldDefaultCalls {
    private OldDefaultCalls() {}
    public static void verify(Graph graph) {
        if (Graph.DefaultImpls.edgeCount(graph) != null) throw new AssertionError("old edgeCount default");
        if (!Graph.DefaultImpls.classOrigins(graph).isEmpty()) throw new AssertionError("old classOrigins default");
        if (Graph.DefaultImpls.declaredTypes(graph) == null) throw new AssertionError("old declaredTypes default");
    }
}
