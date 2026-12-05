package it.unimi.dsi.webgraph;

import it.unimi.dsi.fastutil.longs.AbstractLongBigList;
import it.unimi.dsi.fastutil.longs.LongBigList;
import it.unimi.dsi.fastutil.longs.LongBigListIterator;
import it.unimi.dsi.sux4j.util.EliasFanoMonotoneLongBigList;

/** Internal bridge to the pinned WebGraph dependency; not a Graphite public API.
 * The caller must exclusively own the graph throughout this operation.
 */
public final class GraphiteDegreePrefix {
    private GraphiteDegreePrefix() {}

    static final class SequentialOffsets extends AbstractLongBigList {
        private final LongBigList original;
        private final LongBigListIterator cursor;
        private long next;

        SequentialOffsets(LongBigList original) {
            this.original = original;
            this.cursor = original.listIterator();
        }

        @Override public long size64() { return original.size64(); }
        @Override public long getLong(long index) {
            if (index == next && cursor.hasNext()) {
                long value = cursor.nextLong();
                next++;
                return value;
            }
            return original.getLong(index);
        }
    }

    /** Fresh offsets excludes any deserialized .obl cache, including a stale cache. */
    public static int[] build(ImmutableGraph graph, boolean freshOffsets) {
        int numNodes = graph.numNodes();
        int[] cumulative = new int[numNodes + 1];
        if (numNodes == 0) return cumulative;
        BVGraph bv = graph.getClass() == BVGraph.class ? (BVGraph) graph : null;
        LongBigList original = bv == null ? null : bv.offsets;
        try {
            if (freshOffsets && original != null
                    && original.getClass() == EliasFanoMonotoneLongBigList.class) {
                bv.offsets = new SequentialOffsets(original);
            }
            for (int node = 0; node < numNodes; node++) {
                long next = (long) cumulative[node] + graph.outdegree(node);
                if (next > Integer.MAX_VALUE) {
                    throw new IllegalArgumentException("Graph has too many edges for byte-addressed labels: " + next);
                }
                cumulative[node + 1] = (int) next;
            }
            return cumulative;
        } finally {
            if (bv != null) bv.offsets = original;
        }
    }
}
