#!/usr/bin/env python3
"""The generator's contract: one line of the schema reaches every codec of the record.

    python3 backend/storage/schema/test_generate.py
"""
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import generate  # noqa: E402
import field_registry  # noqa: E402

SCHEMA, FILES = generate.read("node-records.txt"), generate.read("graph-files.txt")
# Mutation tests start from the first 74 native records and two columns.
# Future allocations may use the example IDs without changing these tests.
FIELD_IDS = "\n".join(field_registry.Registry(generate.read("field-ids.txt")).allocations[:76]) + "\n"
KOTLIN, RUST = generate.read("bindings.kotlin.txt"), generate.read("bindings.rust.txt")
PROJECTION, IR = generate.read("projection.txt"), generate.read("bindings.ir.txt")


def edited(text, old, new):
    assert text.count(old) == 1, old
    return text.replace(old, new)


EDGES = generate.read("edge-labels.txt")


FACTS = generate.read("fact-definitions.txt")


def outputs(schema=SCHEMA, files=FILES, kotlin=KOTLIN, rust=RUST, projection=PROJECTION, ir=IR, edges=EDGES, facts=FACTS):
    return generate.generate(schema, files, kotlin, rust, projection, ir, edges, facts)


def function(text, opening):
    """The text of the function or match arm that starts with `opening`, up to its closing line."""
    start = text.index(opening)
    line_start = text.rfind("\n", 0, start) + 1
    indent = text[line_start:start]
    return text[start:text.index("\n" + indent + "}", start)]


def between(text, opening, closing):
    """The text from `opening` up to the next `closing` after it."""
    start = text.index(opening)
    return text[start:text.index(closing, start + len(opening))]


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
        for path, text in generate.generate(SCHEMA, FILES, KOTLIN, RUST, verify_native=True).items():
            with open(os.path.join(generate.ROOT, path), encoding="utf-8") as f:
                self.assertEqual(text, f.read(), f"{path}: run backend/storage/schema/generate.py")


class StableFieldIds(unittest.TestCase):
    def test_both_readers_get_the_same_permanent_numbers(self):
        generated = outputs()
        rust, kotlin = generated[generate.RUST_FIELD_IDS], generated[generate.KOTLIN_FIELD_IDS]
        for name, number in dict(NODE=1, EDGE=2, METADATA=3, TYPE=4, INDEX=5, SPARSE_I32=1, OPAQUE=2).items():
            self.assertIn(f"pub const {name}: u8 = {number};", rust)
            self.assertIn(f"const val {name} = {number}\n", kotlin)
        for name, number in dict(FIRST_EXTENSION=65536, NODE_CALL_SITE=12, NODE_CALL_SITE_ORDINAL=8,
                                 EDGE_CONTROL_FLOW_COMPARISON=5, METADATA_GRAPH_FACT_INVENTORY=9,
                                 TYPE_DECLARED_ARGUMENTS=8, INDEX_TYPE_INDEX_OFFSET=3).items():
            self.assertIn(f"pub const {name}: u32 = {number};", rust)
            self.assertIn(f"const val {name} = {number}\n", kotlin)
        self.assertIn("Some(SPARSE_I32)", rust)
        self.assertIn("-> SPARSE_I32", kotlin)
        self.assertIn("_ => None", rust)
        self.assertIn("else -> null", kotlin)

    def test_native_layout_and_enum_drifts_fail_even_when_the_codecs_are_regenerated(self):
        for before, after in (
                ("index:i32 type:type", "type:type index:i32"),
                ("kind 0 IntConstant value:i32", "kind 0 IntConstant value:i64"),
                ("ordinal:i32?min origin:id?", "origin:id? ordinal:i32?min")):
            with self.subTest(after=after), self.assertRaisesRegex(generate.SchemaError, "native layout"):
                generate.generate(edited(SCHEMA, before, after), FILES, KOTLIN, RUST, verify_native=True)
        for before, after in (("EXTENDS IMPLEMENTS", "IMPLEMENTS EXTENDS"),
                              ("virtual_bit=6 dynamic_bit=7", "virtual_bit=7 dynamic_bit=6")):
            with self.subTest(after=after), self.assertRaisesRegex(generate.SchemaError, "edge-labels.txt changed"):
                generate.generate(SCHEMA, FILES, KOTLIN, RUST, edge_labels=edited(EDGES, before, after), verify_native=True)
        wider = edited(EDGES, "EXTENDS IMPLEMENTS", "EXTENDS IMPLEMENTS PERMITS")
        generate.generate(SCHEMA, FILES, KOTLIN, RUST, edge_labels=wider, verify_native=True)

    def test_original_formats_and_nested_value_codes_are_preserved(self):
        for before, after in (("format 4 16-16", "format 5 16-16"), ("value 1 Long i64", "value 1 Long i32"),
                              ("value 7 EnumRef sid sid", "value 8 EnumRef sid sid")):
            with self.subTest(after=after), self.assertRaisesRegex(generate.SchemaError, "node-records.txt changed"):
                generate.generate(edited(SCHEMA, before, after), FILES, KOTLIN, RUST, verify_native=True)

    def test_growth_in_each_family_is_independent_of_the_other_families_and_native_codecs(self):
        registry = field_registry.Registry(FIELD_IDS)
        before = registry.native
        names = ("NODE_INT_CONSTANT", "EDGE_DATA_FLOW", "METADATA_GRAPH", "TYPE_DECLARED", "INDEX_NODE")
        entries = [f"column {family} 0 65536 example opaque" for family in field_registry.FAMILIES]
        grown = field_registry.Registry(FIELD_IDS + "\n" + "\n".join(entries))
        grown.check_history()
        self.assertEqual(before, grown.native)
        rust, kotlin = grown.render()
        for owner in names:
            self.assertIn(f"pub const {owner}_EXAMPLE: u32 = 65536;", rust)
            self.assertIn(f"{owner}_EXAMPLE) => Some(OPAQUE)", rust)
            self.assertIn(f"const val {owner}_EXAMPLE = 65536", kotlin)
            self.assertIn(f"{owner}_EXAMPLE -> OPAQUE", kotlin)

    def test_a_well_formed_reassignment_removal_or_new_wire_cannot_replace_the_original(self):
        for before, after in (
                ("3:offset:i64 4:nodes:ids", "3:offset:i32 4:nodes:ids"),
                ("1:producer:text 2:storage_format:decimal", "1:storage_format:decimal 2:producer:text"),
                ("7:component:i32? 8:arguments:ids", "7:component:i32? 9:arguments:ids"),
                ("65537 end_column sparse_i32", "65537 end_column opaque"),
                ("65537 end_column sparse_i32", "65537 another_column sparse_i32"),
                ("column node 12 65537 end_column sparse_i32", "")):
            with self.subTest(after=after), self.assertRaisesRegex(ValueError, "changed an existing allocation"):
                field_registry.Registry(edited(FIELD_IDS, before, after)).check_history()

    def test_duplicate_keys_names_and_invalid_allocations_are_rejected(self):
        for entry in ("column node 12 65536 other opaque", "column node 12 65538 column opaque",
                      "column node 12 65538 caller opaque", "column node 12 65535 extension opaque",
                      "column node 12 065538 extension opaque", "column node 12 2147483648 extension opaque",
                      "column node 999 65538 extension opaque", "column node 12 65538 extension unknown",
                      "index 0 Duplicate 1:value:i32", "index 123 Test 1:value:i32 1:more:i32",
                      "index 123 Test 0:value:i32", "index 123 Test 65536:value:i32", "index -1 Test 1:value:i32",
                      "retire metadata 0 65536", "retire node 12 65536\nretire node 12 65536"):
            with self.subTest(entry=entry), self.assertRaises(ValueError):
                field_registry.Registry(FIELD_IDS + "\n" + entry)

    def test_appending_and_retiring_keeps_the_wire_and_reserves_the_key_and_name(self):
        extra = FIELD_IDS + "\ncolumn metadata 0 65536 example opaque\n"
        active = field_registry.Registry(extra)
        active.check_history()
        rust, kotlin = active.render()
        self.assertIn("pub const METADATA_GRAPH_EXAMPLE: u32 = 65536;", rust)
        self.assertIn("const val METADATA_GRAPH_EXAMPLE = 65536", kotlin)
        tombstone = extra + "retire metadata 0 65536\n"
        retired = field_registry.Registry(tombstone)
        retired.check_history()
        rust, kotlin = retired.render()
        self.assertNotIn("pub const METADATA_GRAPH_EXAMPLE", rust)
        self.assertIn("private const val METADATA_GRAPH_EXAMPLE = 65536", kotlin)
        self.assertIn("(METADATA, METADATA_GRAPH, METADATA_GRAPH_EXAMPLE) => Some(OPAQUE)", rust)
        self.assertIn("METADATA_GRAPH_EXAMPLE -> OPAQUE", kotlin)
        for replacement in ("65536 other opaque", "65536 example sparse_i32", "65537 example opaque"):
            with self.subTest(replacement=replacement), self.assertRaises(ValueError):
                field_registry.Registry(tombstone + "column metadata 0 " + replacement)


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

    def test_every_codec_of_the_record_changes_and_no_public_projection_does(self):
        changed = sorted(path for path in self.after if self.before[path] != self.after[path])
        self.assertEqual(
            sorted([generate.WEBGRAPH, generate.SPILL, generate.RUST, generate.RUST_INTERCHANGE, generate.KOTLIN_IR]), changed)
        # A field the projection does not name is stored and carried, and no query sees it: `keys(n)`,
        # `properties(n)` and every read stay what they were until projection.txt says otherwise.
        for path in (generate.RUST_PROJECTION, generate.KOTLIN_PROJECTION):
            self.assertEqual(self.before[path], self.after[path], path)

    def test_the_graph_ir_importer_takes_it(self):
        branch = between(self.changed(generate.KOTLIN_IR), "IrNode.KindCase.PARAMETER ->", "IrNode.KindCase.RETURN ->")
        self.assertIn(
            "ParameterNode(id, m.index, r.type(m.type), r.method(m.method), if (m.hasName()) r.string(m.name) else null)",
            branch)

    def test_the_jvm_writer_reader_and_string_collection_of_graph_nodedata_take_it(self):
        text = self.changed(generate.WEBGRAPH)
        writer = function(text, "private fun writeParameterNode(")
        self.assertTrue(in_order(
            writer, "dos.writeInt(node.index)", "writeGraphMethodDescriptor(dos, node.method, strings)",
            "node.name.let { dos.writeBoolean(it != null); if (it != null) dos.writeInt(strings.idOf(it)) }"), writer)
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


class OnePropertyOneWord(unittest.TestCase):
    """The public counterpart: the stored field of the example above, shown to queries by one word of projection.txt."""

    @classmethod
    def setUpClass(cls):
        schema = edited(
            SCHEMA, "kind 10 Parameter index:i32 type:type method:method",
            "kind 10 Parameter index:i32 type:type method:method name:sid?")
        cls.before = outputs(schema)
        cls.after = outputs(schema, projection=edited(
            PROJECTION, "project Parameter index=index type=type method=method.signature",
            "project Parameter index=index type=type method=method.signature name=name"))

    def test_both_engines_change_and_no_codec_does(self):
        changed = sorted(path for path in self.after if self.before[path] != self.after[path])
        self.assertEqual(sorted([generate.RUST_PROJECTION, generate.KOTLIN_PROJECTION]), changed)

    def test_the_rust_engine_reads_lists_and_maps_it(self):
        text = self.after[generate.RUST_PROJECTION]
        read = between(function(text, "fn kind_property("), "NodeKind::Parameter {", "NodeKind::Return {")
        self.assertIn('"name" => f_name.map(|v| s(g, v)).unwrap_or(Value::Null),', read)
        put = between(function(text, "fn put_kind_properties("), "NodeKind::Parameter {", "NodeKind::Return {")
        self.assertTrue(in_order(
            put, 'm.insert("method".to_string(), sig(g, f_method));',
            'm.insert("name".to_string(), f_name.map(|v| s(g, v)).unwrap_or(Value::Null));'), put)
        self.assertIn('TAG_PARAMETER_NODE => &["id", "index", "type", "method", "name"],', text)

    def test_the_kotlin_engine_reads_lists_and_shows_it(self):
        text = self.after[generate.KOTLIN_PROJECTION]
        for opening in ("internal fun kindProperty(", "internal fun kindProperties(", "internal fun putDisplayProperties("):
            branch = between(function(text, opening), "is ParameterNode ->", "is ReturnNode ->")
            self.assertTrue(in_order(branch, "node.method.signature", '"name"', "node.name"), branch)

    def test_no_other_kind_changes(self):
        for path in (generate.RUST_PROJECTION, generate.KOTLIN_PROJECTION):
            before = self.before[path].split("\n")
            for line in self.after[path].split("\n"):
                self.assertTrue(line in before or "name" in line or "Parameter" in line.replace("PARAMETER", "Parameter"),
                                f"{path}: {line}")


class Projection(unittest.TestCase):
    def test_a_detail_is_left_out_of_the_shown_map_and_its_strings_are_still_checked(self):
        text = outputs()[generate.RUST_PROJECTION]
        put = between(function(text, "fn put_kind_properties("), "NodeKind::CallSite {", "NodeKind::Annotation {")
        self.assertTrue(in_order(
            put, "if details {", 'm.insert("callee_signature"', 'm.insert("callee_descriptor"', "} else {",
            "check_method_detail_strings(g, f_callee);", "if details {", 'm.insert("caller_signature"',
            "check_method_detail_strings(g, f_caller);"), put)
        # A lone detail is built as before and removed from its own kind's map only.
        local = between(function(text, "fn put_kind_properties("), "NodeKind::LocalVariable {", "NodeKind::Field {")
        self.assertIn('m.insert("method".to_string(), sig(g, f_method));', local)
        self.assertNotIn("details", local)
        removal = function(text, "fn remove_details(")
        self.assertTrue(in_order(
            removal, 'm.shift_remove("callee_signature");', 'm.shift_remove("caller_descriptor");',
            "if matches!(node.kind, NodeKind::LocalVariable { .. }) {", 'm.shift_remove("method");'), removal)
        shown = between(function(outputs()[generate.KOTLIN_PROJECTION], "internal fun putDisplayProperties("),
                        "is CallSiteNode ->", "is IntConstant ->")
        self.assertNotIn("signature", shown)
        self.assertNotIn("descriptor", shown)

    def test_a_kinds_own_name_wins_a_read_and_an_entry_of_that_name_overwrites_the_map(self):
        # Annotation values are properties of their own names. Read by name, `name`, `class`, `member` and
        # `values` are the annotation's; in the map the entries follow and replace a value of the same name.
        rust = outputs()[generate.RUST_PROJECTION]
        read = between(function(rust, "fn kind_property("), "NodeKind::Annotation {", "NodeKind::ResourceValue {")
        self.assertTrue(in_order(
            read, '"name" => s(g, *f_name),', '"values" => Value::str(annotation_values_to_string(g, f_values)),',
            "_ => f_values", ".find(|(k, _)| g.str(*k) == key)"), read)
        put = between(function(rust, "fn put_kind_properties("), "NodeKind::Annotation {", "NodeKind::ResourceValue {")
        self.assertTrue(in_order(
            put, 'm.insert("member".to_string(), s(g, *f_member_name));', "for (k, v) in f_values {",
            "m.insert(g.str(*k).to_string(), any_to_value(g, v));"), put)
        self.assertNotIn('"values"', put)
        kotlin = outputs()[generate.KOTLIN_PROJECTION]
        read = function(kotlin, "internal fun kindProperty(")
        read = read[read.index("is AnnotationNode ->"):]
        self.assertTrue(in_order(read, '"values" -> node.values.toString()', "else -> node.values[property]"), read)

    def test_a_label_several_kinds_share_selects_them_all_in_tag_order(self):
        rust = outputs()[generate.RUST_PROJECTION]
        self.assertIn(
            '"constant" | "constantnode" => vec![TAG_INT_CONSTANT, TAG_STRING_CONSTANT, TAG_LONG_CONSTANT, '
            "TAG_FLOAT_CONSTANT, TAG_DOUBLE_CONSTANT, TAG_BOOLEAN_CONSTANT, TAG_NULL_CONSTANT, TAG_ENUM_CONSTANT, "
            "TAG_CLASS_CONSTANT],", rust)
        kotlin = outputs()[generate.KOTLIN_PROJECTION]
        self.assertIn('"constant" to ConstantNode::class.java', kotlin)
        self.assertIn('"constantnode" to ConstantNode::class.java', kotlin)

    def test_a_new_kind_states_its_format_its_projection_and_its_ir_message(self):
        schema = SCHEMA + "kind 17 Symbol name:sid\n"
        with self.assertRaises(generate.SchemaError) as raised:
            outputs(schema)
        self.assertIn("tag 17 (Symbol) is on no `format` line", str(raised.exception))
        schema = edited(schema, "format 4 16-16\n", "format 4 16-16\nformat 5 17-17\n")
        with self.assertRaises(generate.SchemaError) as raised:
            outputs(schema)
        self.assertIn("Symbol has no `labels` or no `project` line", str(raised.exception))
        projection = PROJECTION + "labels Symbol Symbol\nproject Symbol name=name\n"
        with self.assertRaises(generate.SchemaError) as raised:
            outputs(schema, projection=projection)
        self.assertIn("Symbol needs exactly one of `message Symbol <oneof field>` and `absent Symbol`", str(raised.exception))
        # Stated absent, the IR importer has no branch for it and everything else still takes the kind.
        absent = outputs(schema, projection=projection, ir=IR + "absent Symbol\n")
        self.assertNotIn("Symbol", absent[generate.KOTLIN_IR])
        self.assertIn('"symbol" => vec![TAG_SYMBOL],', absent[generate.RUST_PROJECTION])
        after = outputs(schema, projection=projection, ir=IR + "message Symbol symbol\n")
        # The kind reaches every boundary: both codecs, both engines, the importer; and only a graph that holds
        # one is written as the newer format.
        self.assertIn("pub(crate) const NEWEST_NODE_FORMAT: u8 = 5;", after[generate.RUST])
        self.assertIn("pub(crate) const BASE_NODE_FORMAT: u8 = 3;", after[generate.RUST])
        # The class literal keeps the format it has; the new kind is the only one on the later one.
        self.assertIn("pub(crate) const NODE_FORMAT_BY_TAG: [u8; TAG_COUNT] = [3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 4, 5];",
                      after[generate.RUST])
        self.assertIn("internal const val NEWEST_NODE_FORMAT: Int = 5", after[generate.WEBGRAPH])
        self.assertIn("    Symbol::class.java,\n)", after[generate.WEBGRAPH])
        self.assertIn('"symbol" => vec![TAG_SYMBOL],', after[generate.RUST_PROJECTION])
        self.assertIn('TAG_SYMBOL => &["id", "name"],', after[generate.RUST_PROJECTION])
        self.assertIn('"symbol" to Symbol::class.java', after[generate.KOTLIN_PROJECTION])
        self.assertIn("IrNode.KindCase.SYMBOL ->\n            n.symbol.let { m ->\n                Symbol(id, r.string(m.name))",
                      after[generate.KOTLIN_IR])

    def test_what_the_ir_does_not_carry_is_stated_and_only_an_optional_field_can_be_left_out(self):
        current = outputs()[generate.KOTLIN_IR]
        self.assertIn("ClassConstant(id, r.string(m.value))", current)
        self.assertIn("if (m.hasOrdinal()) m.ordinal else null", current)
        self.assertIn("if (m.hasOrigin()) r.reference(m.origin) else null", current)
        legacy = IR.replace("message ClassConstant class_constant\n", "")
        legacy += "absent ClassConstant\nabsent CallSite.ordinal\nabsent CallSite.origin\n"
        text = outputs(ir=legacy)[generate.KOTLIN_IR]
        self.assertNotIn("ClassConstant", text)
        call = between(text, "IrNode.KindCase.CALL_SITE ->", "IrNode.KindCase.ANNOTATION ->")
        self.assertIn("m.argumentsList.map(r::reference), null, null)", call)
        with self.assertRaises(generate.SchemaError) as raised:
            outputs(ir=legacy + "absent CallSite.caller\n")
        self.assertIn("`absent CallSite.caller`: a `method` field cannot be left out", str(raised.exception))
        with self.assertRaises(generate.SchemaError) as raised:
            outputs(ir=legacy + "message ClassConstant class_constant\n")
        self.assertIn("ClassConstant needs exactly one of", str(raised.exception))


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

    def test_a_projection_of_something_the_record_does_not_hold(self):
        self.refused("Field has no field `owner`", projection=PROJECTION.replace("static=is_static", "static=is_static owner=owner"))
        self.refused("`method` cannot be read from a `method` field",
                     projection=PROJECTION.replace("index=index type=type method=method.signature", "index=index type=type method=method"))
        self.refused("`name.first` cannot be read from a `sid` field",
                     projection=PROJECTION.replace("project LocalVariable name=name", "project LocalVariable name=name.first"))
        self.refused("has no known flag", projection=PROJECTION.replace("line=line", "line=line:hidden"))
        self.refused("ResourceFile projects `path` twice",
                     projection=PROJECTION.replace("project ResourceFile path=path", "project ResourceFile path=path path=source"))

    def test_a_pattern_name_two_kinds_would_answer_to(self):
        self.refused("the pattern name `field` is taken", projection=PROJECTION + "alias Parameter Field\n")
        self.refused("the pattern name `node` is taken", projection=PROJECTION + "alias Parameter Node\n")
        self.refused("no two kinds carry that label", projection=PROJECTION + "group Resource Res\n")

    def test_a_shared_label_without_its_kotlin_class(self):
        self.refused("no `groupclass Constant <class>`",
                     kotlin="\n".join(line for line in KOTLIN.split("\n") if not line.startswith("groupclass")))

    def test_formats_that_do_not_partition_the_tags(self):
        self.refused("format 3 must start at tag 0", schema=edited(SCHEMA, "format 3 0-15", "format 3 1-15"))
        self.refused("the `format` lines name tags up to 17", schema=edited(SCHEMA, "format 4 16-16", "format 4 16-17"))
        self.refused("format 3 does not follow format 3", schema=edited(SCHEMA, "format 4 16-16", "format 3 16-16"))

    def test_a_carried_field_without_its_sidecar_expression(self):
        self.refused("no `sidecar CallSite.origin <expression>`",
                     kotlin="\n".join(line for line in KOTLIN.split("\n") if not line.startswith("sidecar CallSite.origin")))

    def test_an_edge_definition_the_hand_written_readers_do_not_implement(self):
        self.refused("families are stated once, numbered from 0 in order", edges=edited(EDGES, "family 2 Type", "family 5 Type"))
        self.refused("one kind mask for both layouts", edges=edited(EDGES, "virtual_bit=3 dynamic_bit=4", "virtual_bit=5 dynamic_bit=4"))
        self.refused("a relationship type name is used twice", edges=edited(EDGES, "family 2 Type TYPE", "family 2 Type TYPE call"))
        self.refused("not a line of the edge definition", edges=EDGES + "legacy rust unknown_family=ControlFlow\n")


class EdgeLabels(unittest.TestCase):
    """One line of edge-labels.txt reaches the generated tables it names, and no node codec or projection moves."""

    def changed(self, **edit):
        before, after = outputs(), outputs(edges=edited(EDGES, *edit["edit"]))
        return {path for path in before if before[path] != after[path]}, after

    def test_a_kind_reaches_the_rust_table_and_the_ir_mapping(self):
        paths, after = self.changed(edit=("CAST PHI", "CAST PHI MERGE"))
        self.assertEqual(paths, {generate.RUST_EDGES, generate.KOTLIN_IR})
        self.assertIn('pub const DATAFLOW_KINDS: [&str; 10] = ["ASSIGN",', after[generate.RUST_EDGES])
        # The model's enum has to take it too: the generated mapping names it there and does not compile until it does.
        self.assertIn("io.johnsonlee.graphite.ir.v1.DataFlowKind.MERGE -> io.johnsonlee.graphite.core.DataFlowKind.MERGE",
                      after[generate.KOTLIN_IR])

    def test_a_pattern_name_reaches_the_names_the_rust_engine_resolves(self):
        paths, after = self.changed(edit=("family 1 Call CALL", "family 1 Call CALL INVOKES"))
        self.assertEqual(paths, {generate.RUST_PROJECTION})
        self.assertIn('"CALL", "INVOKES", "TYPE"', after[generate.RUST_PROJECTION])

    def test_the_layout_reaches_the_constants_of_both_languages(self):
        paths, after = self.changed(edit=("virtual_bit=6 dynamic_bit=7", "virtual_bit=7 dynamic_bit=6"))
        self.assertEqual(paths, {generate.RUST_EDGES, generate.KOTLIN_EDGES})
        self.assertIn("pub(crate) const V2_CALL_VIRTUAL_BIT: u8 = 7;\n", after[generate.RUST_EDGES])
        self.assertIn("internal const val CALL_EDGE_VIRTUAL_SHIFT_V2 = 7\n", after[generate.KOTLIN_EDGES])


class FactDefinitions(unittest.TestCase):
    """A definition a reader derives from a graph's metadata is stated once and reaches both readers alike."""

    def test_the_definitions_are_what_both_readers_answer(self):
        rust, kotlin = outputs()[generate.RUST_FACTS], outputs()[generate.KOTLIN_FACTS]
        for constant, name in (("ENUM_DECLARATION", "enum-declaration"), ("CLASS_ORIGIN", "class-origin"),
                               ("ARTIFACT_DEPENDENCY", "artifact-dependency"), ("ANALYSIS_SCOPE", "analysis-scope"),
                               ("METHOD_ANALYSIS_GAP", "method-analysis-gap"),
                               ("CLASS_ANALYSIS_GAP", "class-analysis-gap"),
                               ("SYNTHETIC_IDENTITY", "synthetic-identity"),
                               ("DUPLICATE_CLASS", "duplicate-class"),
                               ("ANALYSIS_ARTIFACT", "analysis-artifact"),
                               ("TYPE_SUPERTYPES", "type-supertypes"), ("TYPE_SUBTYPES", "type-subtypes"),
                               ("METHOD_GAP_ENUMERATION", "method-gap-enumeration"),
                               ("METHOD_BODY_GAP", "method-body-gap"),
                               ("IR_TYPE_RELATION", "ir-type-relation")):
            self.assertIn(f'pub const {constant}: Identity<\'static> = ("graphite", "{name}", 1);', rust)
            self.assertIn(f"{constant}_IDENTITY: FactIdentity =\n    FactIdentity.newBuilder().setNamespace(NAMESPACE_GRAPHITE)"
                          f'.setName("{name}").setVersion(1).build()', kotlin)
        self.assertIn('private const val NAMESPACE_GRAPHITE = "graphite"\n', kotlin)
        # Three kinds of definition, each in exactly one place. What a reader derives and answers as a family:
        self.assertIn("pub(crate) const DERIVED_DEFINITIONS: [Identity<'static>; 12] = "
                      "[ENUM_DECLARATION, CLASS_ORIGIN, ARTIFACT_DEPENDENCY, ANALYSIS_SCOPE, METHOD_ANALYSIS_GAP, "
                      "CLASS_ANALYSIS_GAP, SYNTHETIC_IDENTITY, DUPLICATE_CLASS, ANALYSIS_ARTIFACT, TYPE_SUPERTYPES, "
                      "TYPE_SUBTYPES, METHOD_BODY_GAP];", rust)
        self.assertIn("DERIVED_IDENTITIES: Set<FactIdentity> =\n    setOf(\n        ENUM_DECLARATION_IDENTITY,\n"
                      "        CLASS_ORIGIN_IDENTITY,\n        ARTIFACT_DEPENDENCY_IDENTITY,\n"
                      "        ANALYSIS_SCOPE_IDENTITY,\n        METHOD_ANALYSIS_GAP_IDENTITY,\n"
                      "        CLASS_ANALYSIS_GAP_IDENTITY,\n        SYNTHETIC_IDENTITY_IDENTITY,\n"
                      "        DUPLICATE_CLASS_IDENTITY,\n        ANALYSIS_ARTIFACT_IDENTITY,\n"
                      "        TYPE_SUPERTYPES_IDENTITY,\n        TYPE_SUBTYPES_IDENTITY,\n"
                      "        METHOD_BODY_GAP_IDENTITY)", kotlin)
        # What is known and read through an access of its own, which is no inventory a reader can hand out:
        self.assertIn("pub(crate) const SPECIALIZED_DEFINITIONS: [Identity<'static>; 1] = [METHOD_DECLARATION];", rust)
        self.assertIn("SPECIALIZED_IDENTITIES: Set<FactIdentity> =\n    setOf(\n        METHOD_DECLARATION_IDENTITY)", kotlin)
        self.assertIn('pub const METHOD_DECLARATION: Identity<\'static> = ("graphite", "method-declaration", 1);', rust)
        # Stored definitions belong to neither list (asserted below).
        # Every role of the definitions in order, written out by hand. The enum declaration's are what both readers
        # answered before the definition was generated: class and name as required string keys, values as a required,
        # repeated, ordered free value. The scope's lists are required and ordered; its digest and budget are optional.
        key, required, strings = {"required", "key"}, {"required"}, {"repeated", "ordered", "required"}
        expected = [("class", "String", "STRING", key), ("name", "String", "STRING", key),
                    ("values", "Value", "VALUE", {"repeated", "ordered", "required"}),
                    ("class", "String", "STRING", key), ("origin", "String", "STRING", required),
                    ("from_artifact", "String", "STRING", key), ("to_artifact", "String", "STRING", key),
                    ("weight", "Int32", "INT32", required),
                    ("include_packages", "String", "STRING", strings), ("exclude_packages", "String", "STRING", strings),
                    ("include_libraries", "Bool", "BOOL", required), ("library_filters", "String", "STRING", strings),
                    ("android_platform_sha256", "String", "STRING", set()), ("dependency_artifacts", "String", "STRING", strings),
                    ("dependency_packages", "String", "STRING", strings), ("dependency_reachable", "Int32", "INT32", set()),
                    ("dependency_roots", "String", "STRING", strings),
                    ("method", "String", "STRING", key), ("status", "String", "STRING", required),
                    ("message", "String", "STRING", set()),
                    # The class exceptions: the class as the key and its recorded status.
                    ("class", "String", "STRING", key), ("status", "String", "STRING", required),
                    ("member", "String", "STRING", key), ("identity", "String", "STRING", required),
                    ("class", "String", "STRING", key), ("sources", "String", "STRING", strings),
                    ("class_origin", "RecordRef", "RECORD_REF", set()),
                    # The recorded artifacts: the producer's name as the key, the role and the flag both required.
                    ("artifact", "String", "STRING", key), ("role", "String", "STRING", required),
                    ("multi_release", "Bool", "BOOL", required),
                    # The two hierarchy tables: the type as the key, and the set of types its entry lists, which is
                    # required (an entry that lists none is an empty list) and has no order.
                    ("type", "String", "STRING", key), ("supertypes", "String", "STRING", {"repeated", "unique", "required"}),
                    ("type", "String", "STRING", key), ("subtypes", "String", "STRING", {"repeated", "unique", "required"}),
                    ("domain", "String", "STRING", key), ("evidence", "String", "STRING", required),
                    # The known gaps of the attested domain: the method, its recorded status, the stated reason, and a
                    # required reference to the producer's statement.
                    ("method", "String", "STRING", key), ("status", "String", "STRING", required),
                    ("reason", "String", "STRING", required), ("enumeration", "RecordRef", "RECORD_REF", required),
                    ("subtype", "Value", "VALUE", required), ("supertype", "Value", "VALUE", required),
                    ("kind", "String", "STRING", required),
                    # The specialized definition: its key is the declaration's whole identity.
                    ("class", "String", "STRING", key), ("name", "String", "STRING", key),
                    ("descriptor", "String", "STRING", key), ("parameter_types", "String", "STRING", strings),
                    ("return_type", "String", "STRING", required)]
        rust_roles, kotlin_roles = rust.split("wire::FactRole {")[1:], kotlin.split("FactRole.newBuilder()")[1:]
        self.assertEqual(len(rust_roles), len(expected))
        self.assertEqual(len(kotlin_roles), len(expected))
        for (name, rust_type, kotlin_type, flags), in_rust, in_kotlin in zip(expected, rust_roles, kotlin_roles):
            self.assertIn(f'name: "{name}".into(),\n            r#type: wire::FactType::{rust_type} as i32,', in_rust)
            # A role name three or more definitions share (`class`, `status`) is spelled once in the Kotlin file and
            # referred to.
            spelled = f"ROLE_{name.upper()}" if name in ("class", "status") else f'"{name}"'
            self.assertIn(f".setName({spelled})\n            .setType(FactType.FACT_TYPE_{kotlin_type})", in_kotlin)
            for flag in generate.FACT_FLAGS:
                self.assertIn(f"is_{flag}: {str(flag in flags).lower()},", in_rust)
                self.assertEqual(f".setIs{flag.capitalize()}(true)" in in_kotlin, flag in flags, f"{name} {flag}")

    @staticmethod
    def with_statement_role(line):
        """The definitions with `line` added to `graphite:method-gap-enumeration@1`, named by its last role."""
        last = "role evidence string required\n"
        assert FACTS.count(last) == 1
        return FACTS.replace(last, last + line)

    def test_a_role_reaches_both_readers_and_nothing_else(self):
        before, after = outputs(), outputs(facts=self.with_statement_role("role origin enum_ref unique repeated\n"))
        self.assertEqual({path for path in before if before[path] != after[path]}, {generate.RUST_FACTS, generate.KOTLIN_FACTS})
        self.assertIn('name: "origin".into(),\n            r#type: wire::FactType::EnumRef as i32,\n            is_repeated: true,\n'
                      "            is_ordered: false,\n            is_unique: true,", after[generate.RUST_FACTS])
        self.assertIn('.setName("origin")\n            .setType(FactType.FACT_TYPE_ENUM_REF)\n            .setIsRepeated(true)\n'
                      "            .setIsUnique(true)\n            .build()", after[generate.KOTLIN_FACTS])

    def test_a_definition_the_contract_would_refuse_is_refused(self):
        def refused(message, text):
            with self.assertRaises(generate.SchemaError) as raised:
                outputs(facts=text)
            self.assertIn(message, str(raised.exception))

        extra = self.with_statement_role
        refused("a key is required and not repeated", extra("role other string key\n"))
        refused("only a repeated role is ordered or unique", extra("role other string ordered\n"))
        refused("a role and each of its flags is stated once", extra("role domain string\n"))
        refused("a role and each of its flags is stated once", extra("role other string required required\n"))
        refused("not a line of a fact definition", extra("role other text\n"))
        refused("not a line of a fact definition", "role class string\n")
        refused("not a line of a fact definition", FACTS + "definition graphite other 0\n")
        refused("a definition is stated once", FACTS + "definition graphite enum-declaration 1\nrole class string\n")
        refused("a definition is stated once", FACTS + "definition graphite other 1\n")
        # `stored` marks a definition once, before its roles, and nothing else.
        refused("not a line of a fact definition", FACTS + "stored\n")
        refused("not a line of a fact definition", FACTS + "definition graphite other 1\nstored\nstored\nrole key string\n")
        refused("not a line of a fact definition", FACTS + "definition graphite other 1\nstored now\nrole key string\n")
        refused("not a line of a fact definition", "stored\n")
        # `specialized` likewise, and a definition is not both.
        refused("not a line of a fact definition", FACTS + "specialized\n")
        refused("not a line of a fact definition", FACTS + "definition graphite other 1\nstored\nspecialized\nrole key string\n")
        refused("not a line of a fact definition", FACTS + "definition graphite other 1\nspecialized\nstored\nrole key string\n")

    def test_the_method_declaration_is_defined_once_and_its_projection_names_only_what_it_states(self):
        rust, kotlin = outputs()[generate.RUST_PROJECTION], outputs()[generate.KOTLIN_PROJECTION]
        # What `keys(m)` lists, in the line's order: the declaration's own, then what the declared-type table answers.
        own = ["signature", "class", "name", "parameter_types", "return_type"]
        declared = ["generic_return_type", "generic_parameter_types", "return_type_info", "parameter_type_info", "type_parameters"]
        quoted = lambda names: ", ".join(f'"{name}"' for name in names)  # noqa: E731
        self.assertIn(f"pub const METHOD_KEYS: [&str; 10] = [{quoted(own + declared)}];", rust)
        self.assertIn(f"pub const GENERIC_METHOD_KEYS: [&str; 5] = [{quoted(declared)}];", rust)
        # One match on the name: the declaration's own in order, then one arm for what the table answers.
        read = function(rust, "fn method_projected_property(")
        arms = [line.split(" => ")[0].strip() for line in read.splitlines() if " => " in line]
        self.assertEqual(arms, [f'"{name}"' for name in own] + [" | ".join(f'"{name}"' for name in declared), "_"])
        self.assertIn(" => declared(),\n        _ => other(),", read)
        self.assertIn('"parameter_types" => Value::list(m.parameter_types.iter().map(|p| s(g, *p)).collect()),', read)
        put = function(rust, "fn put_method_record_properties(")
        self.assertEqual([name for name in own if f'map.insert("{name}".to_string(),' in put], own)
        self.assertNotIn("generic_", put)
        for name in own + declared:
            self.assertIn(f'internal const val METHOD_{name.upper()}_PROPERTY = "{name}"\n', kotlin)
        listed = lambda names: ",\n".join(f"        METHOD_{name.upper()}_PROPERTY" for name in names)  # noqa: E731
        self.assertIn(f"METHOD_RECORD_PROPERTIES: List<String> =\n    listOf(\n{listed(own)})", kotlin)
        self.assertIn(f"METHOD_DECLARED_PROPERTIES: List<String> =\n    listOf(\n{listed(declared)})", kotlin)
        self.assertIn("METHOD_PARAMETER_TYPES_PROPERTY -> method.parameterTypes.map { it.className }\n", kotlin)
        self.assertIn("METHOD_RETURN_TYPE_PROPERTY to method.returnType.className)", kotlin)
        # The descriptor is the definition's key and no property: nothing lists or reads it for a declaration.
        self.assertNotIn("descriptor", read + put)
        self.assertNotIn("METHOD_DESCRIPTOR_PROPERTY", kotlin)

        line = next(text for text in PROJECTION.splitlines() if text.startswith("method "))

        def refused(message, replacement=None, facts=FACTS, projection=None):
            with self.assertRaises(generate.SchemaError) as raised:
                outputs(facts=facts, projection=PROJECTION.replace(line, replacement) if projection is None else projection)
            self.assertIn(message, str(raised.exception))

        # The line names a definition the fact definitions mark specialized, and reads only what that definition states.
        named = "`method` names a definition fact-definitions.txt marks `specialized`"
        refused(named, line.replace("method-declaration 1", "method-declaration 2"))
        refused(named, line.replace("graphite method-declaration 1", "graphite class-origin 1"))
        refused(named, "method signature=signature class=class")
        refused(named, facts=FACTS.replace("definition graphite method-declaration 1\nspecialized\n",
                                           "definition graphite method-declaration 1\n"), replacement=line)
        source = "is not <property>=<source>, a source being a role of graphite:method-declaration@1"
        refused(source, line.replace("return_type=return_type", "return_type=returns"))
        refused(source, line.replace("class=class", "class=origin"))
        # A role the definition loses is a source the line can no longer name.
        refused(source, facts=FACTS.replace("role return_type string required\n", ""), replacement=line)
        # And a role that is no part of a method cannot be read at all.
        refused("has a role that is no part of a method: arity", facts=FACTS + "role arity int32\n", replacement=line)
        # The definition states each part in the shape both engines read it in: a retyped, rescaled or re-keyed role
        # is refused instead of generating reads that answer something other than what it defines.
        def restated(role, as_line):
            stated = next(text for text in FACTS.splitlines() if text.startswith(f"role {role} ") and "string" in text
                          and text in FACTS.split("definition graphite method-declaration 1")[1])
            head, tail = FACTS.split("definition graphite method-declaration 1")
            return head + "definition graphite method-declaration 1" + tail.replace(stated + "\n", as_line)

        shape = "and both engines read a method's `{}` as {}"
        refused("states `parameter_types` as int32 required, " + shape.format("parameter_types", "string ordered repeated required"),
                facts=restated("parameter_types", "role parameter_types int32 required\n"), replacement=line)
        refused(shape.format("parameter_types", "string ordered repeated required"),
                facts=restated("parameter_types", "role parameter_types string repeated required\n"), replacement=line)
        refused(shape.format("return_type", "string required"),
                facts=restated("return_type", "role return_type string repeated ordered required\n"), replacement=line)
        refused(shape.format("return_type", "string required"),
                facts=restated("return_type", "role return_type string\n"), replacement=line)
        refused(shape.format("descriptor", "string key required"),
                facts=restated("descriptor", "role descriptor string required\n"), replacement=line)
        refused(shape.format("class", "string key required"),
                facts=restated("class", "role class value required\n"), replacement=line)
        # The identity is whole: a definition without one of its three parts identifies no declaration.
        refused("has no descriptor: a method declaration is identified by its class, descriptor, name",
                facts=restated("descriptor", ""), replacement=line)
        refused("projects `class` twice", line.replace("name=name", "class=name"))
        refused("lists its own parts, then what the declared-type table answers",
                line.replace("return_type=return_type generic_return_type=@declared",
                             "generic_return_type=@declared return_type=return_type"))
        refused("the method declaration is projected already", projection=PROJECTION + line + "\n")
        refused("no `method` line", projection=PROJECTION.replace(line + "\n", ""))
        # One vocabulary of method parts: a node kind's method field reads the same parts by the same code.
        wider = outputs(projection=PROJECTION.replace("caller_class=caller.class", "caller_class=caller.class callee_returns=callee.return_type"))
        self.assertIn('"callee_returns" => s(g, f_callee.return_type),', wider[generate.RUST_PROJECTION])
        self.assertIn('"callee_returns" -> node.callee.returnType.className', wider[generate.KOTLIN_PROJECTION])

    def test_a_stored_definition_is_named_for_both_readers_and_derived_by_neither(self):
        rust, kotlin = outputs()[generate.RUST_FACTS], outputs()[generate.KOTLIN_FACTS]
        # The one stored definition has its identity and roles like the others (asserted above) and is in neither list
        # of what a reader derives: a family under a derived identity cannot be stored, and this one is.
        derived = rust.split("DERIVED_DEFINITIONS")[1]
        self.assertNotIn("METHOD_GAP_ENUMERATION", derived)
        self.assertNotIn("METHOD_GAP_ENUMERATION_IDENTITY", kotlin.split("DERIVED_IDENTITIES")[1].split("DEFINITION_ROLES")[0])
        # Marking another definition stored takes it out of both lists and changes nothing else about it.
        marked = outputs(facts=FACTS.replace("definition graphite class-origin 1\n", "definition graphite class-origin 1\nstored\n"))
        self.assertNotIn("CLASS_ORIGIN", marked[generate.RUST_FACTS].split("DERIVED_DEFINITIONS")[1])
        derived_kotlin = marked[generate.KOTLIN_FACTS].split("DERIVED_IDENTITIES")[1].split("DEFINITION_ROLES")[0]
        self.assertNotIn("CLASS_ORIGIN_IDENTITY", derived_kotlin)
        self.assertIn('pub const CLASS_ORIGIN: Identity<\'static> = ("graphite", "class-origin", 1);', marked[generate.RUST_FACTS])

    def test_a_record_reference_role_names_its_target_for_both_readers(self):
        rust, kotlin = outputs()[generate.RUST_FACTS], outputs()[generate.KOTLIN_FACTS]
        # The two reference roles of the file, each spelled from its target's own constant in both languages, and no
        # other role names a target: `duplicate-class.class_origin` refers to the derived `class-origin`, and
        # `method-body-gap.enumeration` to the stored `method-gap-enumeration`.
        references = (("class_origin", "CLASS_ORIGIN", ""), ("enumeration", "METHOD_GAP_ENUMERATION", "is_required: true,"))
        for role, target, required in references:
            stated = next(text for text in rust.split("wire::FactRole {")[1:] if f'name: "{role}".into(),' in text)
            self.assertIn("r#type: wire::FactType::RecordRef as i32,", stated)
            self.assertIn(f"target: Some(wire::FactIdentity {{\n                namespace: {target}.0.into(),\n"
                          f"                name: {target}.1.into(),\n                version: {target}.2,\n            }}),", stated)
            self.assertIn(required or "is_required: false,", stated)
            self.assertIn("is_key: false,", stated)
        self.assertEqual(rust.count("target: Some("), len(references))
        self.assertEqual(rust.count("target: None,"), len(rust.split("wire::FactRole {")) - 1 - len(references))
        self.assertIn('.setName("class_origin")\n            .setType(FactType.FACT_TYPE_RECORD_REF)\n'
                      "            .setTarget(CLASS_ORIGIN_IDENTITY)\n            .build()", kotlin)
        self.assertIn('.setName("enumeration")\n            .setType(FactType.FACT_TYPE_RECORD_REF)\n'
                      "            .setIsRequired(true)\n"
                      "            .setTarget(METHOD_GAP_ENUMERATION_IDENTITY)\n            .build()", kotlin)
        self.assertEqual(kotlin.count(".setTarget("), len(references))
        # Every stated definition's roles can be looked up by identity without building a family, the stored one too.
        for constant in ("ENUM_DECLARATION", "CLASS_ORIGIN", "DUPLICATE_CLASS", "METHOD_GAP_ENUMERATION", "METHOD_BODY_GAP"):
            self.assertIn(f"    if id == {constant} {{\n        return Some({constant.lower()}_roles());\n    }}", rust)
            self.assertIn(f"        {constant}_IDENTITY to {constant}_ROLES", kotlin.split("DEFINITION_ROLES")[1])

    def test_a_derived_role_is_one_table_both_readers_compute_by(self):
        rust, kotlin = outputs()[generate.RUST_FACTS], outputs()[generate.KOTLIN_FACTS]
        # `method-body-gap.reason` by the recorded status, written out by hand: every status a method record can carry
        # but ANALYZED, which is no gap, each mapped once and to nothing that says more than the status does.
        table = {"ABSTRACT": "no-analyzable-bytecode", "NATIVE": "no-analyzable-bytecode", "NO_BODY": "no-analyzable-bytecode",
                 "RESOLUTION_FAILED": "body-not-read", "INCOMPLETE": "body-partly-read",
                 "ANALYZED_WITHOUT_CONTROL_FLOW": "control-flow-omitted"}
        read = function(rust, "pub(crate) fn method_body_gap_reason(status: &str) -> Option<&'static str> {")
        self.assertEqual([line.strip() for line in read.splitlines() if " => " in line],
                         [f'"{status}" => "{reason}",' for status, reason in table.items()] + ["_ => return None,"])
        # The Kotlin table is the same pairs grouped by reason, each reason spelled once.
        self.assertIn(
            "internal val METHOD_BODY_GAP_REASON: Map<String, String> =\n    listOf(\n"
            '        "no-analyzable-bytecode" to listOf("ABSTRACT", "NATIVE", "NO_BODY"),\n'
            '        "body-not-read" to listOf("RESOLUTION_FAILED"),\n'
            '        "body-partly-read" to listOf("INCOMPLETE"),\n'
            '        "control-flow-omitted" to listOf("ANALYZED_WITHOUT_CONTROL_FLOW"))\n'
            "        .flatMap { (result, sources) -> sources.map { it to result } }\n        .toMap()\n", kotlin)
        for reason in set(table.values()):
            self.assertEqual(kotlin.count(f'"{reason}"'), 1)
        self.assertNotIn('"ANALYZED" =>', read)
        # The table reaches both readers and nothing else, and is the only derivation of the file.
        self.assertEqual(rust.count("-> Option<&'static str>"), 1)
        derive = next(text for text in FACTS.splitlines() if text.startswith("derive "))
        changed = outputs(facts=FACTS.replace(derive, derive + " UNREAD=body-not-read"))
        self.assertEqual({path for path, text in outputs().items() if text != changed[path]},
                         {generate.RUST_FACTS, generate.KOTLIN_FACTS})
        self.assertIn('"UNREAD" => "body-not-read",', changed[generate.RUST_FACTS])

        def refused(text):
            with self.assertRaises(generate.SchemaError) as raised:
                outputs(facts=FACTS.replace(derive, text))
            self.assertIn("a derivation computes a single string role of the definition and maps each value once",
                          str(raised.exception))

        refused(derive + " ABSTRACT=body-not-read")                       # a status mapped twice
        refused(derive.replace("derive reason ", "derive cause "))        # no such role
        refused(derive.replace("derive reason ", "derive enumeration "))  # a reference is computed by no table
        refused(derive.replace("derive reason ", "derive method ") + "\n" + derive.replace("derive reason ", "derive method "))
        refused(derive + " NATIVE")                                       # a value without its result
        refused(derive.replace("derive reason status", "derive reason Status"))
        refused(derive + "\n" + derive)                                   # the role derived twice

    def test_a_record_reference_refers_to_an_earlier_keyed_definition_and_is_not_a_key(self):
        def refused(message, text):
            with self.assertRaises(generate.SchemaError) as raised:
                outputs(facts=text)
            self.assertIn(message, str(raised.exception))

        link = "definition graphite link 1\nrole id string required key\n"
        # A reference to a definition stated earlier that has a key is generated like any role.
        outputs(facts=FACTS + link + "role origin record_ref graphite class-origin 1 repeated ordered\n")
        earlier = "a record reference names an earlier definition that has a key"
        refused(earlier, FACTS + link + "role origin record_ref graphite absent 1\n")
        refused(earlier, FACTS + link + "role origin record_ref graphite link 1\n")
        refused(earlier, FACTS + link + "role origin record_ref graphite class-origin\n")
        refused(earlier, FACTS + link + "role origin record_ref graphite class-origin one\n")
        # `analysis-scope` has no key role: nothing can be referred to by a key it does not have.
        refused(earlier, FACTS + link + "role scope record_ref graphite analysis-scope 1\n")
        refused("a record reference is not a key", FACTS + link + "role origin record_ref graphite class-origin 1 required key\n")
        refused("not a line of a fact definition", FACTS + link + "role origin record_ref graphite class-origin 1 sometimes\n")


if __name__ == "__main__":
    unittest.main()
