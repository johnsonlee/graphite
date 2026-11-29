#!/usr/bin/env python3
"""The generator's contract: one line of the schema reaches every codec of the record.

    python3 backend/storage/schema/test_generate.py
"""
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import generate  # noqa: E402

SCHEMA, FILES = generate.read("node-records.txt"), generate.read("graph-files.txt")
KOTLIN, RUST = generate.read("bindings.kotlin.txt"), generate.read("bindings.rust.txt")


def edited(text, old, new):
    assert text.count(old) == 1, old
    return text.replace(old, new)


def outputs(schema=SCHEMA, files=FILES, kotlin=KOTLIN, rust=RUST):
    return generate.generate(schema, files, kotlin, rust)


def function(text, opening):
    """The text of the function or match arm that starts with `opening`, up to its closing line."""
    start = text.index(opening)
    line_start = text.rfind("\n", 0, start) + 1
    indent = text[line_start:start]
    return text[start:text.index("\n" + indent + "}", start)]


def in_order(text, *parts):
    at = -1
    for part in parts:
        found = text.find(part, at + 1)
        if found < 0:
            return False
        at = found
    return True


class CheckedInFiles(unittest.TestCase):
    def test_the_generated_files_in_the_tree_are_what_the_schema_generates(self):
        for path, text in outputs().items():
            with open(os.path.join(generate.ROOT, path), encoding="utf-8") as f:
                self.assertEqual(text, f.read(), f"{path}: run backend/storage/schema/generate.py")


class OneFieldOneLine(unittest.TestCase):
    """The worked example: a parameter's optional name, added to the schema and nowhere else."""

    @classmethod
    def setUpClass(cls):
        cls.before = outputs()
        cls.after = outputs(edited(
            SCHEMA, "kind 10 Parameter index:i32 type:type method:method",
            "kind 10 Parameter index:i32 type:type method:method name:sid?"))

    def changed(self, path):
        self.assertNotEqual(self.before[path], self.after[path], path)
        return self.after[path]

    def test_every_generated_file_changes(self):
        self.assertEqual(
            sorted(self.after), sorted(path for path in self.after if self.before[path] != self.after[path]))

    def test_the_jvm_writer_reader_and_string_collection_of_graph_nodedata_take_it(self):
        text = self.changed(generate.WEBGRAPH)
        writer = function(text, "private fun writeParameterNode(")
        self.assertTrue(in_order(
            writer, "dos.writeInt(node.index)", "writeGraphMethodDescriptor(dos, node.method, strings)",
            "node.name.let { dos.writeBoolean(it != null); if (it != null) dos.writeInt(strings.indexOf(it)) }"), writer)
        reader = function(text, "private fun readParameterNode(")
        self.assertTrue(in_order(
            reader, "val method = readGraphMethodDescriptor(dis, strings)",
            "val name = if (dis.readBoolean()) strings.get(dis.readInt()) else null",
            "return ParameterNode(id, index, type, method, name)"), reader)
        strings = function(text, "        is ParameterNode -> {")
        self.assertTrue(in_order(strings, "collectGraphMethodStrings(node.method, dest)", "node.name?.let(dest::add)"), strings)

    def test_the_build_spill_takes_it(self):
        text = self.changed(generate.SPILL)
        writer = function(text, "private fun writeParameterNode(")
        self.assertTrue(in_order(
            writer, "builder.writeMethodDescriptor(dos, node.method)",
            "node.name.let { dos.writeBoolean(it != null); if (it != null) MmapGraphBuilder.writeString(dos, it) }"), writer)
        reader = function(text, "private fun readParameterNode(")
        self.assertTrue(in_order(
            reader, "val method = MmapGraphBuilder.readMethodDescriptor(s, nodeMethods)",
            "val name = if (s.readBoolean()) MmapGraphBuilder.readString(s) else null",
            "return ParameterNode(id, index, type, method, name)"), reader)

    def test_the_rust_reader_takes_it(self):
        arm = function(self.changed(generate.RUST), "        TAG_PARAMETER_NODE => {")
        self.assertTrue(in_order(
            arm, "let method = MethodDesc::read(c)?;", "let name = if c.bool()? { Some(c.u32()?) } else { None };",
            "NodeKind::Parameter {", "method,", "name,"), arm)

    def test_the_importers_string_collection_and_writer_take_it(self):
        text = self.changed(generate.RUST_INTERCHANGE)
        # Review of #229: the writer looked the new string up and the collection, written by hand, never added it,
        # so an import with a name no other record held panicked on the missing dictionary entry.
        collector = function(text, "        InputNode::Parameter { index: _")
        self.assertTrue(in_order(
            collector, "name: v_name }", "collect_method_strings(v_method, strings);",
            "strings.extend(v_name.as_deref());"), collector)
        writer = function(text, "        InputNode::Parameter { index: v_index")
        self.assertTrue(in_order(
            writer, "name: v_name }", "method(data, v_method, dictionary);", "data.push(u8::from(v_name.is_some()));",
            "if let Some(text) = v_name {", "sid(data, text);"), writer)

    def test_every_string_the_importers_writer_looks_up_is_collected(self):
        # For the schema as it is and as evolved: a field the writer encodes through the dictionary (`sid(...)`,
        # `method(...)`) is a field the collection adds, kind by kind.
        for text in (self.before[generate.RUST_INTERCHANGE], self.after[generate.RUST_INTERCHANGE]):
            collectors, writers = text.split("fn encode_input_fields")
            for kind in ("StringConstant", "LocalVariable", "Field", "Parameter", "Return", "CallSite", "ClassConstant"):
                written = function(writers, f"        InputNode::{kind} {{")
                collected = function(collectors.split("fn collect_input_strings")[1], f"        InputNode::{kind} {{")
                looked_up = []
                for line in (line.strip() for line in written.split("\n")):
                    if line.startswith(("sid(data, v_", "method(data, v_")):
                        looked_up.append(line.split("(data, ")[1].split(")")[0].split(",")[0])
                    elif line.startswith("if let Some(text) = "):  # an optional string: `sid(data, text)` inside
                        looked_up.append(line.split(" = ")[1].split(" ")[0])
                self.assertTrue(looked_up, kind)
                for name in looked_up:
                    uses = [line for line in collected.split("\n") if "=>" not in line and name + ("." if "as_" in line else ",") in line]
                    self.assertTrue(uses, f"{kind}: {name} is written and not collected")

    def test_the_bounded_reader_takes_it(self):
        arm = function(self.changed(generate.RUST), "        TAG_PARAMETER_NODE => NodeKind::Parameter {")
        self.assertTrue(in_order(
            arm, "method: method(c)?,", "name: if c.bool().ok()? { Some(c.u32().ok()?) } else { None },"), arm)

    def test_no_other_kind_changes(self):
        for path in self.after:
            before, after = self.before[path].split("\n"), self.after[path].split("\n")
            changed = [line for line in after if line not in before]
            for line in changed:
                self.assertTrue("name" in line or "Parameter" in line, f"{path}: {line}")


class FixedOffsets(unittest.TestCase):
    def raw(self, text):
        table = function(text, "pub const RAW_STRING_FIELDS")
        rows = [row.split() for row in table.replace("\n", " ").split("RawStringField {")[1:]]
        return [(row[1].rstrip(","), row[3].strip('",'), int(row[5].rstrip(","))) for row in rows]

    def test_the_table_is_every_string_id_no_variable_width_field_precedes(self):
        fields = self.raw(outputs()[generate.RUST])
        self.assertIn(("TAG_FIELD_NODE", "type", 8), fields)
        self.assertIn(("TAG_PARAMETER_NODE", "type", 4), fields)
        # Behind a method or a tagged value, or optional: not at one offset in every record.
        for absent in (("TAG_RETURN_NODE", "actual_type"), ("TAG_RESOURCE_VALUE_NODE", "format"),
                       ("TAG_RESOURCE_FILE_NODE", "profile"), ("TAG_CALL_SITE_NODE", "caller")):
            self.assertFalse([f for f in fields if f[:2] == absent], absent)

    def test_a_field_added_in_front_moves_the_offsets_behind_it(self):
        text = outputs(edited(SCHEMA, "kind 15 ResourceFile path:sid", "kind 15 ResourceFile owner:sid path:sid"),
                       kotlin=KOTLIN)[generate.RUST]
        fields = [f for f in self.raw(text) if f[0] == "TAG_RESOURCE_FILE_NODE"]
        self.assertEqual([("owner", 0), ("path", 4), ("source", 8), ("format", 12)], [f[1:] for f in fields])


class RequiredFiles(unittest.TestCase):
    def test_a_file_made_mandatory_is_mandatory_in_both_languages(self):
        after = outputs(files=FILES + "required graph.extra\n")
        self.assertIn('    "graph.extra",\n)', after[generate.WEBGRAPH])
        self.assertIn('    "graph.extra",\n];', after[generate.RUST])
        self.assertIn("pub const REQUIRED_ENTRIES: [&str; 10]", after[generate.RUST])


class Refusals(unittest.TestCase):
    def refused(self, message, **inputs):
        with self.assertRaises(generate.SchemaError) as raised:
            outputs(**inputs)
        self.assertIn(message, str(raised.exception))

    def test_an_encoding_no_codec_knows(self):
        self.refused("`flags:u16` has no known encoding",
                     schema=edited(SCHEMA, "kind 16 ClassConstant value:sid", "kind 16 ClassConstant value:sid flags:u16"))

    def test_a_field_named_twice(self):
        self.refused("ResourceFile names `path` twice",
                     schema=edited(SCHEMA, "kind 15 ResourceFile path:sid", "kind 15 ResourceFile path:sid path:sid"))

    def test_a_tag_used_twice_or_skipped(self):
        self.refused("tag 16 is already ClassConstant", schema=SCHEMA + "kind 16 Other value:i32\n")
        self.refused("tags are not 0..17", schema=SCHEMA + "kind 18 Other value:i32\n")

    def test_a_binding_for_a_field_the_schema_does_not_have(self):
        self.refused("the schema has no `Field.owner`", kotlin=KOTLIN + "access Field.owner descriptor.owner\n")
        self.refused("the schema has no `Field.owner`", rust=RUST + "rename Field.owner declaring\n")

    def test_a_custom_constructor_that_leaves_a_new_field_out(self):
        # FieldNode is built through a FieldDescriptor: its constructor line must say where the new field goes.
        self.refused("construct Field does not use {deprecated}",
                     schema=edited(SCHEMA, "name:sid type:type is_static:bool", "name:sid type:type is_static:bool deprecated:bool"))

    def test_a_field_whose_name_rust_cannot_spell(self):
        self.refused("`ResourceFile.type` needs a `rename`",
                     schema=edited(SCHEMA, "kind 15 ResourceFile path:sid", "kind 15 ResourceFile type:sid path:sid"))

    def test_an_encoding_the_interchange_writer_has_no_code_for(self):
        self.refused("the interchange writer has no `values`",
                     schema=edited(SCHEMA, "kind 0 IntConstant value:i32", "kind 0 IntConstant value:i32 notes:values"))

    def test_a_carried_field_without_its_sidecar_expression(self):
        self.refused("no `sidecar CallSite.origin <expression>`",
                     kotlin="\n".join(line for line in KOTLIN.split("\n") if not line.startswith("sidecar CallSite.origin")))


if __name__ == "__main__":
    unittest.main()
