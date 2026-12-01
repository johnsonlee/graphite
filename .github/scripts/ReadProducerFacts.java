import io.johnsonlee.graphite.ir.v1.Chunk;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Base64;

/** Test-only extraction using the generated wire messages, before any importer mapping. */
class ReadProducerFacts {
    private static String encoded(byte[] bytes) {
        return Base64.getEncoder().encodeToString(bytes);
    }

    public static void main(String[] args) throws Exception {
        boolean header = false, dataset = false, trailer = false;
        long records = 0;
        try (var input = Files.newInputStream(Path.of(args[0]))) {
            Chunk chunk;
            while ((chunk = Chunk.parseDelimitedFrom(input)) != null) {
                if (trailer) throw new IllegalArgumentException("IR data after trailer");
                switch (chunk.getChunkCase()) {
                    case HEADER -> {
                        if (header || chunk.getHeader().getSchemaVersion() != 3)
                            throw new IllegalArgumentException("Expected one v3 producer header");
                        header = true;
                    }
                    case DATASET -> {
                        if (!header || dataset) throw new IllegalArgumentException("Unexpected dataset");
                        dataset = true;
                        var spec = chunk.getDataset();
                        System.out.println("D\t" + encoded(spec.getSpecJson().toByteArray()) + "\t"
                            + encoded(spec.getProducerRecordScopeBytes().toByteArray()) + "\t"
                            + encoded(spec.getProducerNodeScopeBytes().toByteArray()));
                    }
                    case FACT_RECORD -> {
                        if (!dataset) throw new IllegalArgumentException("Record before inventory");
                        records++;
                        System.out.println("R\t" + encoded(chunk.getFactRecord().toByteArray()));
                    }
                    case TRAILER -> {
                        if (!dataset || !chunk.getTrailer().hasFactCount()
                            || chunk.getTrailer().getFactCount() != records)
                            throw new IllegalArgumentException("Producer fact count mismatch");
                        trailer = true;
                    }
                    default -> { } // Existing handoff checks validate other IR components.
                }
            }
        }
        if (!trailer) throw new IllegalArgumentException("Missing IR trailer");
    }
}
