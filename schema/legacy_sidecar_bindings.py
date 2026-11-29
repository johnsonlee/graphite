"""Generate projected sidecar roles and versioned physical bindings from the legacy sidecar catalogue."""
import json
from legacy_sidecar_wire import wire_outputs, wire_constants

NS = "graphite.legacy.sidecar"
HEADER = "// Generated from schema/legacy-sidecars.json by schema/generate_legacy_nodes.py."


def definition_id(name):
    namespace, sep, local = name.rpartition("/")
    return {"namespace": namespace if sep else NS, "name": local, "version": "1"}


def role_type(spec, records, refs):
    if isinstance(spec, str):
        if spec in records:
            return {"kind": "record", "fields": roles(records[spec], records, refs)}
        if spec not in ("string", "u32", "u64", "i32", "bool", "node_ref"):
            raise ValueError(f"unknown sidecar field type {spec}")
        return {"kind": spec}
    [(kind, value)] = spec.items()
    if kind == "ref":
        refs.add(value)
        return {"kind": "record_ref", "definition": definition_id(value)}
    if kind == "opaque":
        return {"kind": kind, "grammar": value}
    if kind == "nullable":
        return {"kind": kind, "inner": role_type(value, records, refs)}
    if kind == "list":
        return {"kind": kind, "element": role_type(value, records, refs), "ordered": True, "allow_duplicates": True}
    raise ValueError(f"unknown sidecar shape {spec}")


def roles(fields, records, refs):
    return {k: {"value_type": role_type(v, records, refs), "required": True} for k, v in fields.items()}


def rust_struct(name, fields):
    keys = list(fields)
    members = "\n".join(f"    pub {f}: Value," for f in keys)
    entries = "\n".join(f'            ("{f}", self.{f}),' for f in keys)
    return f"""pub(super) struct {name} {{
{members}
}}
#[rustfmt::skip]
impl {name} {{
    pub fn fields(self) -> [(&'static str, Value); {len(keys)}] {{
        [
{entries}
        ]
    }}
}}
"""


def sidecar_outputs(root):
    spec = json.loads((root / "schema/legacy-sidecars.json").read_text())
    generated = [HEADER, "use super::Value;", ""]
    definitions = []
    structs = {}
    for family in spec["families"]:
        name = family["name"]
        fields = family["roles"]
        refs = set()
        definitions.append({"id": definition_id(name), "meaning": family["meaning"],
                            "roles": roles(fields, spec["records"], refs), "identity": [],
                            "dependencies": [definition_id(r) for r in sorted(refs)]})
        # The two sorts of branch writes share one packed physical triple. Its group
        # reference has the family-specific semantic target recorded above.
        shape = "BranchWrite" if name in ("BranchSideWrite", "LocalWrite") else name
        if shape in structs and set(structs[shape]) != set(fields):
            raise ValueError(f"shared {shape} must have the same role names")
        structs[shape] = fields
    for name, fields in structs.items():
        generated.append(rust_struct(name, fields))
    for name, fields in spec["records"].items():
        generated.append(rust_struct("".join(part.capitalize() for part in name.split("_")), fields))
    for component in spec["wire"]:
        names = [f['name'] for f in spec['families'] if f['component'] == component]
        generated.extend(["#[rustfmt::skip]", f"pub(super) fn is_{component}(name: &str) -> bool {{",
                          '    matches!(name, ' + ' | '.join(json.dumps(n) for n in names) + ')', '}', ''])
    directory = root / "backend/storage/src/facts/sidecars"
    return {**wire_outputs(root, spec["wire"]), **wire_constants(root,spec["wire"]), directory / "definitions.json": json.dumps(definitions, separators=(",", ":")) + "\n",
            directory / "generated.rs": "\n".join(generated)}
