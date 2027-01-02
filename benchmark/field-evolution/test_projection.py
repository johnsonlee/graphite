"""Functional checks only. None of these inputs may be used for performance."""
from copy import deepcopy
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from projection import canonical, expected, truth, unique


class ProjectionTest(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.table = Path(directory.name) / "native.tsv"
        self.edge = (123456789 << 33) | (345678901 << 4) | 1
        self.table.write_text("".join(
            f"g{i:02}\t12\t0\t{self.edge}\t2\t9\t4\t11\n" for i in range(64)
        ))
        self.rows = truth(self.table)

    def test_full_key_and_missing_vs_zero(self):
        response = expected(self.rows, "S2", False)
        first = response["rows"][0]
        self.assertEqual((123456789, 345678901, "PARAMETER_PASS"),
                         (first["source"], first["target"], first["kind"]))
        self.assertEqual({"family": 1, "key": 12, "value": 0, "reads": 1, "hits": 1}, first["values"][0])
        self.assertEqual({"family": 2, "key": self.edge, "value": 2, "reads": 1, "hits": 1}, first["values"][1])
        original = canonical(response)
        for invalid in (False, None, 0.0, "0"):
            first["values"][0]["value"] = invalid
            self.assertNotEqual(original, canonical(response))
        del first["values"][0]["value"]
        self.assertNotEqual(original, canonical(response))

    def test_only_one_stored_cell_changes(self):
        self.assertEqual(expected(self.rows, "S0", False), expected(self.rows, "S1", True))
        before = expected(self.rows, "S2", False)
        changed = deepcopy(before)
        changed["rows"][0]["values"][2]["value"] = 10
        self.assertEqual(changed, expected(self.rows, "S2", True))
        self.assertNotEqual(changed, before)
        for state in ("S0", "S1", "S2"):
            for row in expected(self.rows, state, False)["rows"]:
                self.assertEqual([1, 2, 3, 4, 5], [v["family"] for v in row["values"]])
                for value in row["values"]:
                    self.assertEqual(int(state == "S2"), value["reads"])
                    self.assertEqual(value["reads"], value["hits"])

    def test_partial_or_duplicate_inputs_fail(self):
        with self.assertRaises(ValueError):
            unique([("source", 1), ("source", 2)])
        lines = self.table.read_text().splitlines()
        for invalid in (lines[:-1], lines + [lines[0]], lines[:-1] + [lines[0]]):
            self.table.write_text("\n".join(invalid))
            with self.assertRaises(ValueError):
                truth(self.table)
