"""Shared allocation ledger for native fields and the optional field directory."""
import collections
import hashlib
import re

FAMILIES = {"node": 1, "edge": 2, "metadata": 3, "type": 4, "index": 5}
WIRES = {"sparse_i32": 1, "opaque": 2}
FIRST_EXTENSION = 65536
MAX_ID = 2**31 - 1

# A snapshot of the first allocations, independent of generated files. Extend
# the protected prefix when publishing additions. Regeneration must never
# rewrite a snapshot or change a previously readable graph's interpretation.
LOCKED_LINES = 76
LOCKED_SHA256 = "1f0b4f83167742759665f982ee5b3afb57d20421101f6486faf590a082346345"


def symbol(name):
    return re.sub(r"(?<=[a-z0-9])(?=[A-Z])", "_", name).upper()


class Registry:
    def __init__(self, text):
        self.owners = {}
        self.native = {}
        self.columns = {}
        self.retired = set()
        self.constants = {}
        self.allocations = []
        for name, number in {**FAMILIES, **WIRES}.items():
            self.constants[name.upper()] = ("u8", number)
        self.constants["FIRST_EXTENSION"] = ("u32", FIRST_EXTENSION)
        for number, raw in enumerate(text.splitlines(), 1):
            words = raw.split("#", 1)[0].split()
            if not words:
                continue
            try:
                self.allocate(words)
            except ValueError as error:
                raise ValueError(f"field-ids.txt:{number}: {error}") from error
            self.allocations.append(" ".join(words))
        if {scope for scope, _ in self.owners} != FAMILIES.keys():
            raise ValueError("field-ids.txt requires records for all five families")

    @staticmethod
    def number(word, lower=0, upper=MAX_ID):
        if not re.fullmatch(r"0|[1-9][0-9]*", word) or not lower <= int(word) <= upper:
            raise ValueError(f"expected a canonical ID in {lower}..{upper}, got {word}")
        return int(word)

    def constant(self, name, number):
        if name in self.constants:
            raise ValueError(f"duplicate name {name}")
        self.constants[name] = ("u32", number)

    def allocate(self, words):
        if words[0] in ("column", "retire"):
            if len(words) != (6 if words[0] == "column" else 4):
                raise ValueError("invalid column or retirement")
            owner = (words[1], self.number(words[2]))
            key = (*owner, self.number(words[3], FIRST_EXTENSION))
            if words[0] == "retire":
                if key not in self.columns or key in self.retired:
                    raise ValueError(f"cannot retire unallocated or retired column {key}")
                self.retired.add(key)
                return
            if owner not in self.owners or key in self.columns:
                raise ValueError(f"unknown owner or duplicate allocation {key}")
            name, wire = words[4:]
            if not re.fullmatch(r"[a-z][a-z0-9_]*", name) or wire not in WIRES:
                raise ValueError(f"invalid column name or wire {name} {wire}")
            constant = self.prefix(owner) + "_" + name.upper()
            self.constant(constant, key[2])
            self.columns[key] = (constant, wire)
            return
        if len(words) < 4 or words[0] not in FAMILIES or not re.fullmatch(r"[A-Z][A-Za-z0-9]*", words[2]):
            raise ValueError("expected a native record with a family, kind, name and fields")
        family, kind, name, *fields = words
        owner = (family, self.number(kind))
        if owner in self.owners:
            raise ValueError(f"duplicate owner {owner}")
        self.owners[owner] = name
        self.constant(self.prefix(owner), owner[1])
        self.native[owner] = []
        previous = 0
        for item in fields:
            match = re.fullmatch(r"([0-9]+):([a-z][a-z0-9_]*):([a-z][a-z0-9_.]*[?]?[a-z]*)", item)
            if not match:
                raise ValueError(f"invalid field {item}")
            ident, field, encoding = match.groups()
            previous = self.number(ident, previous + 1, FIRST_EXTENSION - 1)
            self.constant(self.prefix(owner) + "_" + field.upper(), previous)
            self.native[owner].append((field, encoding))

    def prefix(self, owner):
        return owner[0].upper() + "_" + symbol(self.owners[owner])

    def check_history(self):
        prefix = "\n".join(self.allocations[:LOCKED_LINES]) + "\n"
        if hashlib.sha256(prefix.encode("utf-8")).hexdigest() != LOCKED_SHA256:
            raise ValueError("field-ids.txt changed an existing allocation. Append a new field or retire an old column.")

    def check_layout(self, kinds, layouts, families, schema):
        """Bind allocations to the native codecs, including carried fields."""
        # Nested values occur in both node records and graph.metadata.
        tags = ("Int i32", "Long i64", "String sid", "Float f32", "Double f64", "Boolean bool",
                "Null", "EnumRef sid sid", "List values")
        values = [line.split("#", 1)[0].split() for line in schema.splitlines()]
        values = [words[1:] for words in values if words[:1] == ["value"]]
        if values[:len(tags)] != [[str(i), *tag.split()] for i, tag in enumerate(tags)] or any(
                len(words) < 2 or words[0] != str(i) for i, words in enumerate(values)):
            raise ValueError("node-records.txt changed a value tag or payload")
        if [kind.format for kind in kinds[:17]] != [3] * 16 + [4]:
            raise ValueError("node-records.txt changed the format of an existing kind")
        # Family/variant numbers and bit positions are persisted. A new
        # variant can only follow those a previous writer already used.
        for version, bits in ((2, (2, 2, 4, 6, 7)), (3, (3, 3, 4, 3, 4))):
            if tuple(layouts[version].values()) != bits:
                raise ValueError(f"edge-labels.txt changed the layout of format {version}")
        variants = {
            "DataFlow": "ASSIGN PARAMETER_PASS RETURN_VALUE FIELD_STORE FIELD_LOAD ARRAY_STORE ARRAY_LOAD CAST PHI",
            "Type": "EXTENDS IMPLEMENTS",
            "ControlFlow": "SEQUENTIAL BRANCH_TRUE BRANCH_FALSE SWITCH_CASE SWITCH_DEFAULT EXCEPTION RETURN",
            "Resource": "OPENS LOADS BUNDLE_CANDIDATE LOOKUP ENUMERATES",
        }
        expected = {}
        for kind in kinds:
            fields = [("id", "i32"), ("tag", "u8")]
            fields.extend((f.name, ("carried." if f.carried else "") + f.encoding) for f in kind.fields)
            expected["node", kind.tag] = (kind.name, fields)
        for family in families:
            prior = variants.get(family.name, "").split()
            if family.kinds[:len(prior)] != prior or len(set(family.kinds)) != len(family.kinds):
                raise ValueError(f"edge-labels.txt changed a {family.name} kind number")
            fields = [("source", "node"), ("target", "node"), ("family", "bits")]
            fields.extend([("kind", "bits")] if family.kinds else [("virtual", "bit"), ("dynamic", "bit")])
            if family.name == "ControlFlow":
                fields.append(("comparison", "comparison?"))
            expected["edge", family.number] = (family.name, fields)
        for owner in expected.keys() | self.owners.keys():
            if owner[0] in ("node", "edge") and expected.get(owner) != (self.owners.get(owner), self.native.get(owner)):
                raise ValueError(f"field-ids.txt disagrees with the native layout for {owner}")

    def render(self):
        notice = "// Generated by backend/storage/schema/generate.py from field-ids.txt. Edit the registry and regenerate."
        rust = [notice, ""]
        kotlin = [notice, "package io.johnsonlee.graphite.webgraph", "", "object GraphFieldIds {"]
        hidden = {self.columns[key][0] for key in self.retired}
        for name, (ty, value) in self.constants.items():
            visibility = "" if name in hidden else "pub "
            rust.append(f"{visibility}const {name}: {ty} = {value};")
            visibility = "private " if name in hidden else ""
            kotlin.append(f"    {visibility}const val {name} = {value}")
        rust += ["", "/// The wire previously allocated for a column, including retired IDs.",
                 "pub fn registered_wire(family: u8, kind: u32, field: u32) -> Option<u8> {",
                 "    match (family, kind, field) {"]
        kotlin += ["", "    /** The wire previously allocated for a column, including retired IDs. */",
                   "    fun registeredWire(family: Int, kind: Int, field: Int): Int? = when {"]
        groups = collections.defaultdict(list)
        for (family, kind, _), (constant, wire) in self.columns.items():
            groups[family.upper(), self.prefix((family, kind))].append((constant, wire.upper()))
        for (family, owner), columns in groups.items():
            kotlin.append(f"        family == {family} && kind == {owner} -> when (field) {{")
            for field, wire in columns:
                arm = f"        ({family}, {owner}, {field}) =>"
                value = f"Some({wire})"
                rust.append(f"{arm} {value}," if len(arm + value) <= 98 else f"{arm} {{\n            {value}\n        }}")
                kotlin.append(f"            {field} -> {wire}")
            kotlin += ["            else -> null", "        }"]
        rust += ["        _ => None,", "    }", "}", ""]
        kotlin += ["        else -> null", "    }", "}", ""]
        return "\n".join(rust), "\n".join(kotlin)
