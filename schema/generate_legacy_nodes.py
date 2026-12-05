"""Generate Rust and Kotlin bindings for the legacy node and edge catalogues."""

import argparse
import json
from pathlib import Path
import re
import sys

sys.dont_write_bytecode = True
from legacy_json_bindings import json_node_source
from legacy_spill_bindings import spill_codec
from legacy_edge_bindings import edge_outputs
from legacy_projection_capabilities import legacy_projection_capabilities
from legacy_public_bindings import public_outputs
from legacy_value_bindings import value_outputs, kotlin_query_value_validator
from legacy_ir_bindings import ir_outputs
from legacy_sidecar_bindings import sidecar_outputs
from legacy_metadata_bindings import metadata_outputs
from legacy_record_codecs import WIRES, rust_bounded_codec, kotlin_codec, kotlin_frame_validator, kotlin_query_frame_validator, rust_codec, rust_frame_validator, rust_method_frame_extent
from legacy_semantic_projections import definitions, rust_projection, rust_method_string_visitor
from legacy_string_projections import call_site_columns, kotlin_projections, projection_positions, rust_projections

ROOT = Path(__file__).resolve().parent.parent
CATALOGUE = ROOT / "schema/legacy-nodes.json"
KOTLIN = ROOT / "frontend/jvm/core/src/main/kotlin/io/johnsonlee/graphite/core/LegacyNodeTags.kt"
RUST = ROOT / "backend/storage/src/node/legacy_tags.rs"
HEADER = "// Generated from schema/legacy-nodes.json by schema/generate_legacy_nodes.py."


def identifier(value, pattern):
    return isinstance(value, str) and re.fullmatch(pattern, value) is not None


def validate_layout(node):
    name = node["name"]
    fields = node["fields"]
    if not isinstance(fields, list):
        raise ValueError(f"{name}: fields must be an ordered list")
    for field in fields:
        if not isinstance(field, dict) or set(field) not in ({"name", "wire", "role"}, {"name", "wire", "role", "rustName"}):
            raise ValueError(f"{name}: invalid field definition {field!r}")
        if not identifier(field["name"], r"[a-z][a-zA-Z0-9]*") or field["wire"] not in WIRES:
            raise ValueError(f"{name}: invalid field {field!r}")
        role = field["role"]
        if not isinstance(role, dict) or role.keys() != {"name", "as"} or not identifier(role["name"], r"[a-z][a-z0-9_]*"):
            raise ValueError(f"{name}: invalid role {role!r}")
        if "rustName" in field and not identifier(field["rustName"], r"[a-z][a-z0-9_]*"):
            raise ValueError(f"{name}: invalid Rust field name")
    field_names = [field["name"] for field in fields]
    string_order = node.get("stringOrder", field_names)
    if len(set(field_names)) != len(field_names) or sorted(string_order) != sorted(field_names):
        raise ValueError(f"{name}: duplicate fields or invalid string collection order")
    if "rustTuple" in node and (node["rustTuple"] is not True or len(fields) != 1):
        raise ValueError(f"{name}: tuple variant must have exactly one field")
    indexed = node.get("indexedStrings", [])
    if not isinstance(indexed, list):
        raise ValueError(f"{name}: indexedStrings must be an ordered list")
    for projection in indexed:
        if not isinstance(projection, dict) or not {"property", "field"} <= projection.keys() <= {"property", "field", "jvm", "rustSlot"}:
            raise ValueError(f"{name}: invalid indexed string projection {projection!r}")
        if "jvm" in projection and projection["jvm"] is not False:
            raise ValueError(f"{name}: jvm override must explicitly disable the index")
        if not identifier(projection["property"], r"[a-z][a-z0-9_]*"):
            raise ValueError(f"{name}: invalid indexed string property name")
    if len({p["property"] for p in indexed}) != len(indexed):
        raise ValueError(f"{name}: duplicate indexed string property")
    projection_positions(node)  # Verify every path resolves to an addressable string-table ID.


def catalogue():
    nodes = json.loads(CATALOGUE.read_text(encoding="utf-8"))
    names = set()
    # The legacy JVM builder reads the tag as a signed byte; both indexes use dense tags.
    if not isinstance(nodes, list) or not 1 <= len(nodes) <= 128:
        raise ValueError("expected 1 to 128 node kinds")
    required = {"tag", "name", "meaning", "constant", "fields"}
    allowed = required | {"jsonV1", "stringOrder", "rustTuple", "indexedStrings", "additionalRoles"}
    for index, node in enumerate(nodes):
        if not isinstance(node, dict) or not required <= node.keys() <= allowed:
            raise ValueError(f"invalid fields for node at index {index}")
        if type(node["tag"]) is not int or node["tag"] != index:
            raise ValueError(f"expected dense, ordered tag {index}")
        name = node["name"]
        if not identifier(name, r"[A-Z][a-zA-Z0-9]*") or name in names:
            raise ValueError(f"invalid or duplicate node name: {name!r}")
        if type(node["constant"]) is not bool:
            raise ValueError(f"{name}: constant must be true or false")
        validate_layout(node)
        names.add(name)
    return nodes


def symbol(node):
    return "TAG_" + re.sub(r"(?<!^)(?=[A-Z])", "_", node["name"]).upper()


def rust_source(nodes):
    constants = [symbol(node) for node in nodes if node["constant"]]
    bindings = "\n".join(f'pub const {symbol(n)}: u8 = {n["tag"]};' for n in nodes)
    constant_items = "\n".join(f"    {name}," for name in constants)
    names = "\n".join(f'        "{n["name"]}",' for n in nodes)
    pattern = "\n            | ".join(constants)
    columns = call_site_columns(nodes)
    quoted = ", ".join(json.dumps(column) for column in columns)
    return f"""{HEADER}

/// Indexed call-site string properties in the persisted index column order.
pub const CALL_SITE_PROPERTY_NAMES: [&str; {len(columns)}] =
    [{quoted}];

{bindings}
pub const TAG_COUNT: usize = {len(nodes)};

/// Legacy literal constants, in tag order. ResourceValueNode is a separate projection.
pub const CONSTANT_TAGS: [u8; {len(constants)}] = [
{constant_items}
];

pub fn is_constant_tag(tag: u8) -> bool {{
    matches!(
        tag,
        {pattern}
    )
}}

pub fn tag_type_name(tag: u8) -> &'static str {{
    const NAMES: [&str; TAG_COUNT] = [
{names}
    ];
    NAMES.get(usize::from(tag)).copied().unwrap_or("Node")
}}
"""


def kotlin_source(nodes):
    bindings = "\n".join(f'    const val {symbol(n)} = {n["tag"]}' for n in nodes)
    classes = ",\n".join(f'        {n["name"]}::class.java' for n in nodes)
    pattern = ",\n".join(f"        {symbol(n)}" for n in nodes if n["constant"])
    return f"""{HEADER}
package io.johnsonlee.graphite.core

/** Numeric tags shared by the legacy mmap builder, persisted records and type indexes. */
object LegacyNodeTags {{
{bindings}
    const val COUNT = {len(nodes)}

    private val classes: Array<Class<out Node>> = arrayOf(
{classes}
    )

    fun classForTag(tag: Int): Class<out Node>? = classes.getOrNull(tag)

    /** The legacy literal-constant group, independent of Kotlin's ConstantNode interface. */
    fun isConstant(tag: Int): Boolean = when (tag) {{
{pattern} -> true
        else -> false
    }}
}}
"""


def graph_file_inventory(text):
    required = []
    binding = []
    seen = set()
    for line in text.splitlines():
        fields = line.split("#", 1)[0].split()
        if not fields:
            continue
        if len(fields) not in (2, 3) or fields[0] not in ("required", "optional"):
            raise ValueError(f"Invalid graph file declaration: {line}")
        kind, name = fields[:2]
        if not re.fullmatch(r"[a-z][a-z0-9.-]*", name) or name in seen:
            raise ValueError(f"Invalid or repeated graph file name: {name}")
        seen.add(name)
        if kind == "required":
            required.append(name)
        if len(fields) == 3:
            flag = fields[2]
            if flag not in ("binding-required", "binding-optional"):
                raise ValueError(f"Invalid fact-base binding flag: {flag}")
            binding.append((name, flag == "binding-required"))
    if not binding or binding != sorted(binding):
        raise ValueError("Fact-base binding components must appear in lexical digest order")
    return required, binding


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="report stale generated files without writing")
    args = parser.parse_args()
    nodes = catalogue()
    stale = []
    outputs = {
        RUST: rust_source(nodes),
        ROOT / "backend/storage/src/interchange/generated_nodes.rs": json_node_source(nodes, symbol, HEADER),
        ROOT / "backend/storage/src/columns/generated.rs": rust_projections(nodes, symbol, HEADER),
        RUST.with_name("legacy_definitions.json"): definitions(nodes),
        RUST.with_name("projection") / "generated.rs": rust_projection(nodes, HEADER),
        KOTLIN: kotlin_source(nodes),
        ROOT / "frontend/jvm/core/src/main/kotlin/io/johnsonlee/graphite/graph/SpillNodeCodec.kt": spill_codec(nodes, symbol, HEADER),
        RUST.with_name("legacy_record.rs"): rust_codec(nodes, symbol, HEADER) + rust_bounded_codec(nodes, symbol) + rust_frame_validator(nodes, symbol) + rust_method_frame_extent(nodes, symbol) + "\n" + rust_method_string_visitor(),
        ROOT / "frontend/jvm/webgraph/src/main/kotlin/io/johnsonlee/graphite/webgraph/LegacyNodeRecord.kt":
            kotlin_codec(nodes, symbol, HEADER),
        ROOT / "frontend/jvm/webgraph/src/main/kotlin/io/johnsonlee/graphite/webgraph/LegacyStringProjections.kt":
            kotlin_projections(nodes, HEADER),
    }
    outputs[ROOT / "frontend/jvm/webgraph/src/main/kotlin/io/johnsonlee/graphite/webgraph/LegacyFrameFields.kt"] = kotlin_frame_validator(nodes, symbol, HEADER)
    outputs[ROOT / "frontend/jvm/webgraph/src/main/kotlin/io/johnsonlee/graphite/webgraph/LegacyQueryFrameFields.kt"] = kotlin_query_frame_validator(nodes, symbol, HEADER) + "\n" + kotlin_query_value_validator()
    required, binding = graph_file_inventory(
        (ROOT / "backend/storage/schema/graph-files.txt").read_text()
    )
    files_header = "// Generated from backend/storage/schema/graph-files.txt by schema/generate_legacy_nodes.py."
    rust_required = "".join(f'    "{name}",\n' for name in required)
    rust_binding = "".join(f'    ("{name}", {str(mandatory).lower()}),\n' for name, mandatory in binding)
    outputs[ROOT / "backend/storage/src/required_files.rs"] = (
        files_header + f"\npub const REQUIRED_FILES: [&str; {len(required)}] = [\n{rust_required}];\n"
        + f"\npub(crate) const FACT_BASE_COMPONENTS: &[(&str, bool)] = &[\n{rust_binding}];\n"
    )
    kotlin_required = "".join(f'    "{name}",\n' for name in required)
    kotlin_binding = "".join(f'    "{name}" to {str(mandatory).lower()},\n' for name, mandatory in binding)
    outputs[ROOT / "frontend/jvm/webgraph/src/main/kotlin/io/johnsonlee/graphite/webgraph/RequiredGraphFiles.kt"] = (
        files_header + "\npackage io.johnsonlee.graphite.webgraph\n"
        + f"\ninternal val REQUIRED_GRAPH_FILES: List<String> = listOf(\n{kotlin_required})\n"
        + f"\ninternal val FACT_BASE_COMPONENTS: List<Pair<String, Boolean>> = listOf(\n{kotlin_binding})\n"
    )
    storage_format = json.loads((ROOT / "schema/legacy-storage-format.json").read_text())
    if set(storage_format) != {"currentVersion", "minReadableVersion"} or not all(
        type(value) is int for value in storage_format.values()
    ) or not 1 <= storage_format["minReadableVersion"] <= storage_format["currentVersion"] < 255:
        raise ValueError("invalid common saved-graph format version range")
    current, minimum = storage_format["currentVersion"], storage_format["minReadableVersion"]
    format_header = "// Generated from schema/legacy-storage-format.json by schema/generate_legacy_nodes.py.\n"
    outputs[ROOT / "backend/storage/src/io/storage_format.rs"] = (
        format_header + f"pub const CURRENT_FORMAT_VERSION: u8 = {current};\n"
        + f"pub const MIN_READABLE_VERSION: u8 = {minimum};\n"
    )
    outputs[ROOT / "frontend/jvm/core/src/main/kotlin/io/johnsonlee/graphite/core/LegacyStorageFormat.kt"] = (
        format_header + "package io.johnsonlee.graphite.core\n\n"
        + "/** Common saved-graph headers; independent sidecar and interchange versions are unchanged. */\n"
        + "object LegacyStorageFormat {\n"
        + f"    const val CURRENT_VERSION = {current}\n    const val MIN_READABLE_VERSION = {minimum}\n"
        + "}\n"
    )
    outputs.update(edge_outputs(ROOT))
    outputs.update(public_outputs(ROOT, nodes, symbol))
    outputs.update(legacy_projection_capabilities(ROOT, nodes))
    outputs.update(value_outputs(ROOT))
    outputs.update(metadata_outputs(ROOT))
    outputs.update(sidecar_outputs(ROOT))
    outputs.update(ir_outputs(ROOT, nodes))
    for target, content in outputs.items():
        if args.check:
            if not target.is_file() or target.read_bytes() != content.encode("utf-8"):
                stale.append(str(target.relative_to(ROOT)))
        else:
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(content.encode("utf-8"))
    if stale:
        sys.exit("Run python3 schema/generate_legacy_nodes.py to update: " + ", ".join(stale))


if __name__ == "__main__":
    main()
