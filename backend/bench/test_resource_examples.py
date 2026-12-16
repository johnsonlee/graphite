"""Check both README resource examples against the shared relationship schema."""
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def resource_section(name, heading):
    text = (ROOT / name).read_text(encoding="utf-8")
    return text.split("### " + heading + "\n", 1)[1].split("\n### ", 1)[0]


def examples(section):
    return re.findall(r"```cypher\n(.*?)\n```", section, re.DOTALL)


class ResourceExamples(unittest.TestCase):
    sections = (resource_section("README.md", "Query Resources With Cypher"),
                resource_section("README.zh.md", "使用 Cypher 查询资源"))

    def test_relationship_tables_follow_the_shared_edge_labels(self):
        schema = (ROOT / "backend/storage/schema/edge-labels.txt").read_text()
        row, = (line for line in schema.splitlines() if line.startswith("kinds Resource "))
        supported = [item.split("=")[1] for item in row.split()[3:]]
        for section in self.sections:
            documented = re.findall(r"^\| `(RESOURCE_\w+)` \|", section, re.MULTILINE)
            self.assertCountEqual(documented, supported)

    def test_examples_distinguish_file_links_from_bundle_values(self):
        english, chinese = map(examples, self.sections)
        self.assertEqual(english, chinese)
        self.assertEqual(len(english), 2)
        jvm, apple = english
        self.assertRegex(jvm, r"\(\w+:ResourceFile\b.*\)-\[.*:RESOURCE_LOOKUP\]->\(\w+:CallSite\)")
        self.assertIn("application.properties", jvm)
        self.assertIn("ResourceValue", apple)
        self.assertNotIn("->", apple)
        for section in self.sections:
            self.assertIn("--resource-bundle", section)
            self.assertIn("Info.plist", section)
