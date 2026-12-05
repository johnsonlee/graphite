import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import io.johnsonlee.graphite.webgraph.BuildPhaseResources;
import java.nio.file.Files;
import java.nio.file.Path;

/** Checks the actual compiled fork hook without constructing graphs or collecting performance samples. */
class BuildPhaseSmoke {
    public static void main(String[] args) throws Exception {
        Path receipt = Path.of(args[0]);
        String mode = args[1];
        if (!mode.equals("aborted")) {
            var phase = new BuildPhaseResources(receipt);
            phase.begin();
            // The child exits before finish. Its CPU is still charged to the fork's cgroup.
            int status = new ProcessBuilder("sh", "-c",
                    "i=0; while [ \"$i\" -lt 10000 ]; do i=$((i+1)); done")
                    .inheritIO().start().waitFor();
            if (status != 0) throw new AssertionError("child failed");
            phase.finish(true);
        }
        JsonObject row = JsonParser.parseString(Files.readString(receipt)).getAsJsonObject();
        if (row.get("pidStartTicks").getAsLong() <= 0 || row.get("bootId").isJsonNull())
            throw new AssertionError("missing fork identity");
        if (mode.equals("aborted")) {
            if (row.get("executionValid").getAsBoolean()) throw new AssertionError("aborted save passed");
            return;
        }
        if (!row.get("executionValid").getAsBoolean() || row.get("peakProcessRssBytes").getAsLong() <= 0)
            throw new AssertionError("missing successful fork observation");
        if (row.get("forkProcessCpuSeconds").getAsDouble() < 0 ||
                row.getAsJsonObject("rssEndBytes").get("RssFile").getAsLong() < 0)
            throw new AssertionError("missing fork-only CPU or boundary RSS");
        if (mode.equals("unavailable")) {
            if (!row.get("cpuSeconds").isJsonNull() || !row.getAsJsonObject("issues").has("cpuStart"))
                throw new AssertionError("missing cgroup reported as CPU");
        } else if (row.get("cpuSeconds").getAsDouble() <= 0 || !row.getAsJsonObject("issues").isEmpty()) {
            throw new AssertionError("incomplete delegated observation");
        }
    }
}
