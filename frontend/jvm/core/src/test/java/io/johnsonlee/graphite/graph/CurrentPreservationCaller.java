package io.johnsonlee.graphite.graph;

/** A current Java compatibility-default call, not a pre-preservation client. */
public final class CurrentPreservationCaller {
    private CurrentPreservationCaller() {}

    public static GraphPreservation defaultPreservation(Graph graph) {
        return Graph.DefaultImpls.preservation(graph);
    }
}
