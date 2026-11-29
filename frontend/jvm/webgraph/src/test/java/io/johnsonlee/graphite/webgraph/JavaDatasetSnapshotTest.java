package io.johnsonlee.graphite.webgraph;

import io.johnsonlee.graphite.graph.DefaultGraph;
import org.junit.Rule;
import org.junit.Test;
import org.junit.rules.TemporaryFolder;

import java.nio.file.Path;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertNotNull;

public class JavaDatasetSnapshotTest {
    @Rule public final TemporaryFolder temporary = new TemporaryFolder();

    @Test
    public void opensThePublishedInventoryWithAnExplicitLoadMode() throws Exception {
        Path target = temporary.getRoot().toPath().resolve("graph");
        DefaultGraph.Builder builder = new DefaultGraph.Builder();
        builder.addClassOrigin("sample.Main", "main.jar");
        GraphStore store = GraphStore.INSTANCE;
        try (FactBuildSession session = store.newFactSession()) {
            store.save(builder.build(), session, target, 1, false);
        }
        try (GraphDatasetSnapshot snapshot = store.openDataset(target, GraphStore.LoadMode.MAPPED)) {
            assertEquals("main.jar", snapshot.getGraph().classOrigin("sample.Main"));
            assertNotNull(snapshot.getFacts());
            assertNotNull(snapshot.getSnapshot());
        }
    }
}
