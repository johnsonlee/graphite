import importlib.util
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

SPEC = importlib.util.spec_from_file_location("verify_affected", Path(__file__).with_name("verify-affected.py"))
affected = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(affected)


class AffectedPlanTest(unittest.TestCase):
    def test_a_storage_change_reaches_every_crate_that_reads_graphs(self):
        crates, modules, web = affected.plan(["backend/storage/src/graph.rs"])
        self.assertEqual({"graphite-storage", "graphite-native", "graphite-cypher", "graphite-explore", "graphite-cli", "graphite-tck"}, crates)
        self.assertEqual(set(), modules)
        self.assertFalse(web)

    def test_native_go_frontend_reaches_the_cli(self):
        self.assertEqual(({"graphite-native", "graphite-cli"}, set(), False),
                         affected.plan(["frontend/native/src/image.rs"]))

    def test_a_jvm_module_change_reaches_its_dependents_only(self):
        _, modules, _ = affected.plan(["frontend/jvm/cypher/src/main/kotlin/X.kt"])
        self.assertEqual({"cypher", "webgraph", "query", "explore"}, modules)
        _, modules, _ = affected.plan(["frontend/jvm/ir/src/main/kotlin/X.kt"])
        self.assertEqual({"ir", "cypher", "webgraph", "query", "explore"}, modules)

    def test_docs_need_nothing_and_build_files_need_everything(self):
        self.assertEqual((set(), set(), False), affected.plan(["docs/webgraph-storage.md", "README.md"]))
        crates, modules, web = affected.plan(["Cargo.lock"])
        self.assertIn("graphite-benchmark", crates)
        self.assertEqual(set(affected.GRADLE_DEPENDENTS), modules)
        self.assertTrue(web)

    def test_the_storage_schema_reaches_both_languages(self):
        # A field added to node-records.txt changes the generated Kotlin of core and webgraph as well as the Rust.
        crates, modules, _ = affected.plan(["backend/storage/schema/node-records.txt"])
        self.assertIn("graphite-storage", crates)
        self.assertEqual(set(affected.GRADLE_DEPENDENTS), modules)

    def test_proto_and_graph_fixtures_reach_their_consumers(self):
        storage = affected.plan(["backend/storage/src/facts.rs"])[0]
        readers = {"ir", "cypher", "webgraph", "query", "explore"}
        self.assertEqual((storage, readers, False), affected.plan(["ir/graphite_facts.proto"]))
        self.assertEqual((set(), readers, False), affected.plan(["ir/graphite_ir.proto"]))
        self.assertEqual((storage, {"webgraph", "query", "explore"}, False),
                         affected.plan(["backend/storage/fixtures/importer-graph/graph.metadata"]))

    def test_benchmark_inputs_outside_src_also_rebuild_the_controller(self):
        for path in ("benchmark/Cargo.toml", "benchmark/tests/phase_resources.rs"):
            with self.subTest(path=path):
                self.assertEqual(({"graphite-benchmark"}, set(), False), affected.plan([path]))
        self.assertEqual(({"graphite-benchmark", "graphite-cypher", "graphite-explore", "graphite-cli", "graphite-tck"},
                          set(), False), affected.plan(["benchmark/complex_aggregation_queries.json"]))
        self.assertEqual(({"graphite-benchmark"}, {"webgraph", "query", "explore"}, False),
                         affected.plan(["benchmark/jvm/fork-resource-launcher.sh"]))
        self.assertEqual((set(), set(), False), affected.plan(["benchmark/README.md"]))

    def test_all_checks_everything_even_with_no_changed_paths(self):
        crates, modules, web = affected.plan([], everything=True)
        self.assertEqual(crates, set(affected.CARGO_DEPENDENTS) | {c for d in affected.CARGO_DEPENDENTS.values() for c in d})
        self.assertEqual(modules, set(affected.GRADLE_DEPENDENTS))
        self.assertTrue(web)
        self.assertEqual([name for name, _ in affected.commands(crates, modules, web)], ["rust", "jvm", "web"])
        self.assertEqual(affected.plan([]), (set(), set(), False))

    def test_renames_and_untracked_paths_keep_both_consumers_and_exact_names(self):
        with tempfile.TemporaryDirectory() as directory, patch.object(affected, "ROOT", Path(directory)):
            def git(*args):
                subprocess.run(["git", *args], cwd=directory, check=True)

            git("init", "-q")
            old = Path("backend/storage/src/old name.rs")
            new = Path("cli/src/new name.rs")
            extra = Path("frontend/web/src/naïve file.ts")
            for path in (old, new, extra):
                (affected.ROOT / path).parent.mkdir(parents=True)
            (affected.ROOT / old).write_text("fn example() {}")
            git("add", ".")
            git("-c", "user.name=Test", "-c", "user.email=test@example.invalid", "commit", "-qm", "base")
            git("mv", str(old), str(new))
            (affected.ROOT / extra).touch()
            self.assertEqual(sorted(map(str, (old, new, extra))), affected.changed_files("HEAD"))

    def test_groups_run_rust_jvm_and_web_side_by_side(self):
        groups = affected.commands({"graphite-cli"}, {"query"}, True)
        self.assertEqual(["rust", "jvm", "web"], [name for name, _ in groups])
        self.assertEqual(["cargo", "test", "--locked", "-p", "graphite-cli"], groups[0][1][1])
        self.assertEqual(["./gradlew", ":query:test", "--continue"], groups[1][1][0])


if __name__ == "__main__":
    unittest.main()
