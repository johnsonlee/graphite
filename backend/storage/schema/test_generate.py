#!/usr/bin/env python3
"""Mutation checks for the authoritative universal-schema specializations.

The adjacent node-records.txt remains an independent legacy byte oracle, not a
second production catalogue. Evolution rehearsal exercises compiled consumers.
"""
import copy
import pathlib
import re
import sys
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "schema"))
import generate_legacy_nodes as generate
from legacy_record_codecs import rust_codec, rust_bounded_codec, kotlin_codec
from legacy_spill_bindings import spill_codec
from legacy_json_bindings import json_node_source
from legacy_string_projections import projection_positions


class SharedGeneratorTest(unittest.TestCase):
    def setUp(self):
        self.nodes = copy.deepcopy(generate.catalogue())

    def test_optional_field_reaches_read_write_collection_spill_and_bounded_reader(self):
        node = next(n for n in self.nodes if n['name'] == 'FieldNode')
        node['fields'].append({'name': 'extensionText', 'rustName': 'extension_text',
                               'wire': 'optional-string',
                               'role': {'name': 'extension_text', 'as': 'optional-text'}})
        generate.validate_layout(node)
        kotlin = kotlin_codec(self.nodes, generate.symbol, generate.HEADER)
        rust = rust_codec(self.nodes, generate.symbol, generate.HEADER)
        spill = spill_codec(self.nodes, generate.symbol, generate.HEADER)
        bounded = rust_bounded_codec(self.nodes, generate.symbol)
        self.assertIn('node.extensionText', kotlin)
        self.assertIn('writeOptionalString(dos, node.extensionText, strings)', kotlin)
        self.assertIn('extension_text: read_optional_string(c)?', rust)
        self.assertIn('extension_text: read_optional_string(c).ok()?', bounded)
        self.assertIn('extensionText', spill)
        imported = json_node_source(self.nodes, generate.symbol, generate.HEADER)
        self.assertIn('extension_text: Option<String>', imported)
        self.assertIn('optional_string(extension_text.as_deref())', imported)
        original = generate.catalogue()
        before_return = rust_codec(original, generate.symbol, generate.HEADER).split('TAG_RETURN_NODE =>')[1].split('TAG_')[0]
        after_return = rust.split('TAG_RETURN_NODE =>')[1].split('TAG_')[0]
        self.assertEqual(before_return, after_return)


    def test_bounded_summary_does_not_admit_unbounded_value_families(self):
        text = rust_bounded_codec(self.nodes, generate.symbol)
        self.assertIn('NodeKind::Field', text)
        self.assertIn('NodeKind::Parameter', text)
        self.assertIn('NodeKind::Return', text)
        self.assertNotIn('NodeKind::Annotation', text)
        self.assertNotIn('NodeKind::CallSite', text)
        self.assertIn('_ => return None', text)

    def test_fixed_projection_offsets_follow_inserted_field_width(self):
        node = next(n for n in self.nodes if n['name'] == 'FieldNode')
        before = projection_positions(node)
        node['fields'].insert(0, {'name': 'prefix', 'wire': 'i32', 'role': {'name': 'prefix', 'as': 'i32'}})
        generate.validate_layout(node)
        after = projection_positions(node)
        self.assertEqual([(name, base, offset + 1) for name, base, offset in before], after)

    def test_invalid_layouts_are_rejected_before_generation(self):
        original = next(n for n in self.nodes if n['name'] == 'FieldNode')
        for mutation in [
            lambda n: n['fields'].append(copy.deepcopy(n['fields'][0])),
            lambda n: n['fields'][0].update(wire='not-a-wire'),
            lambda n: n['fields'][0].update(rustName='not-a-rust-name'),
            lambda n: n.update(stringOrder=['missing']),
        ]:
            node = copy.deepcopy(original)
            mutation(node)
            with self.assertRaises(ValueError):
                generate.validate_layout(node)

    def test_writer_rejects_uncollected_strings(self):
        text = kotlin_codec(self.nodes, generate.symbol, generate.HEADER)
        self.assertIn('strings.idOf(', text)
        self.assertNotIn('strings.indexOf(', text)

    def test_sealed_inventory_matches_both_generated_languages(self):
        required = [line.split()[1] for line in (ROOT / 'backend/storage/schema/graph-files.txt').read_text().splitlines()
                    if line.startswith('required ')]
        self.assertEqual(9, len(required))
        self.assertEqual(len(required), len(set(required)))
        for relative in ['backend/storage/src/required_files.rs',
                         'frontend/jvm/webgraph/src/main/kotlin/io/johnsonlee/graphite/webgraph/RequiredGraphFiles.kt']:
            text = (ROOT / relative).read_text()
            self.assertEqual(required, re.findall(r'^\s+"([^"]+)",$', text, re.MULTILINE))


    def test_fact_base_inventory_matches_the_frozen_digest_contract(self):
        text = (ROOT / 'backend/storage/schema/graph-files.txt').read_text()
        _, binding = generate.graph_file_inventory(text)
        expected = [
            ('forward.graph', True), ('forward.properties', True),
            ('graph.branchdefs', False), ('graph.callsite-ordinals', False),
            ('graph.comparisons', False), ('graph.completeness', False),
            ('graph.labels', True), ('graph.metadata', True), ('graph.nodedata', True),
            ('graph.nodeoffsets', False), ('graph.resources', False),
            ('graph.strings', True), ('graph.types', False),
        ]
        self.assertEqual(expected, binding)
        rust = (ROOT / 'backend/storage/src/required_files.rs').read_text()
        kotlin = (ROOT / 'frontend/jvm/webgraph/src/main/kotlin/io/johnsonlee/graphite/webgraph/RequiredGraphFiles.kt').read_text()
        rust_entries = re.findall(r'\("([^"]+)", (true|false)\)', rust)
        kotlin_entries = re.findall(r'"([^"]+)" to (true|false)', kotlin)
        for entries in (rust_entries, kotlin_entries):
            self.assertEqual(binding, [(name, flag == 'true') for name, flag in entries])


if __name__ == '__main__':
    unittest.main()
