"""Exact reviewed Rust-only OpenAPI additions for the legacy parity check.

This registry applies only to schema documents. It never filters query responses.
Every descriptor must match before any addition is removed; the caller still compares
all remaining schema content with the legacy document.
"""
import copy
import json
from pathlib import Path

FACTS_PATH = "/api/facts"

DIALECT_PATHS = (
    "/api/graphs/{graphId}/cypher",
    "/api/cypher/graphs",
    "/api/cypher",
)
DIALECT_SCHEMA = {
    "type": "string",
    "enum": ["graphite", "opencypher-m23"],
    "default": "graphite",
}
DIALECT_PARAMETER = {
    "name": "dialect",
    "in": "query",
    "description": (
        "Query compatibility mode. Graphite preserves established formatting and "
        "UNWIND rebinding extensions; opencypher-m23 selects M23 contracts. "
        "A JSON dialect field takes precedence."
    ),
    "schema": DIALECT_SCHEMA,
}


def load_schema(raw):
    """Duplicate JSON keys are invalid evidence, including duplicate properties."""
    def unique_object(pairs):
        result = {}
        for key, value in pairs:
            if key in result:
                raise ValueError(f"duplicate OpenAPI key: {key}")
            result[key] = value
        return result

    document = json.loads(raw, object_pairs_hook=unique_object)
    if not isinstance(document, dict):
        raise ValueError("OpenAPI document must be an object")
    return document


def _dialect_locations(value, path=()):
    locations = set()
    if isinstance(value, dict):
        if value.get("name") == "dialect":
            locations.add(("parameter", path))
        for key, child in value.items():
            if key == "dialect":
                locations.add(("property", path + (key,)))
            locations.update(_dialect_locations(child, path + (key,)))
    elif isinstance(value, list):
        for index, child in enumerate(value):
            locations.update(_dialect_locations(child, path + (index,)))
    return locations


def without_reviewed_dialect(document):
    """Verify all six parameters and three body fields, then remove only those nine."""
    normalized = copy.deepcopy(document)
    reviewed = set()
    parameters_to_remove = []
    properties_to_remove = []
    try:
        for path in DIALECT_PATHS:
            for method in ("get", "post"):
                operation = normalized["paths"][path][method]
                parameters = operation["parameters"]
                if not isinstance(parameters, list):
                    raise ValueError(f"{method} {path}: parameters must be an array")
                dialects = [
                    (index, parameter)
                    for index, parameter in enumerate(parameters)
                    if isinstance(parameter, dict) and parameter.get("name") == "dialect"
                ]
                if len(dialects) != 1 or not same_schema(dialects[0][1], DIALECT_PARAMETER):
                    raise ValueError(f"{method} {path}: reviewed dialect parameter differs")
                index, _ = dialects[0]
                reviewed.add(("parameter", ("paths", path, method, "parameters", index)))
                parameters_to_remove.append((parameters, index))
                if method == "post":
                    schema_path = ("paths", path, method, "requestBody", "content", "application/json", "schema")
                    schema = operation["requestBody"]["content"]["application/json"]["schema"]
                    properties = schema["properties"]
                    if not same_schema(properties.get("dialect"), DIALECT_SCHEMA):
                        raise ValueError(f"{method} {path}: reviewed dialect body property differs")
                    if "dialect" in schema.get("required", []):
                        raise ValueError(f"{method} {path}: dialect must remain optional")
                    reviewed.add(("property", schema_path + ("properties", "dialect")))
                    properties_to_remove.append(properties)
    except (KeyError, TypeError, AttributeError) as error:
        raise ValueError(f"reviewed dialect schema is missing or malformed: {error}") from error
    if len(reviewed) != 9 or _dialect_locations(normalized) != reviewed:
        raise ValueError("OpenAPI dialect additions differ from the exact six parameters and three body properties")
    for parameters, index in parameters_to_remove:
        del parameters[index]
    for properties in properties_to_remove:
        del properties["dialect"]
    return normalized


def same_schema(left, right):
    # JSON booleans and numbers are distinct even though Python considers True == 1.
    return json.dumps(left, sort_keys=True) == json.dumps(right, sort_keys=True)


def declared_operations(paths):
    verbs = {"get", "put", "post", "delete", "options", "head", "patch", "trace"}
    return {(method.upper(), path) for path, item in paths.items() for method in item if method in verbs}


def facts_path_item():
    """The full reviewed path item shipped with the native server."""
    return load_schema((Path(__file__).resolve().parents[1] / "explore/src/facts-openapi.json").read_text())


# The paging parameter the Rust Cypher routes add (reviewed, checked by parity.py's
# check_service): removed only where it matches this definition exactly.
OFFSET_PATHS = ("/api/cypher", "/api/graphs/{graphId}/cypher", "/api/cypher/graphs")
OFFSET_PARAMETER = {
    "in": "query",
    "name": "offset",
    "required": False,
    "description": "Rows to skip before the page; a truncated response's nextOffset names the next page (not in fanout mode)",
    "schema": {"type": "integer", "minimum": 0},
}


def without_reviewed_offset(document):
    """Remove the reviewed offset parameter from each Cypher operation, and nothing else."""
    for path in OFFSET_PATHS:
        for method, operation in document.get("paths", {}).get(path, {}).items():
            parameters = operation.get("parameters", [])
            offsets = [p for p in parameters if isinstance(p, dict) and p.get("name") == "offset"]
            if not same_schema(offsets, [OFFSET_PARAMETER]):
                raise ValueError(f"{method} {path}: reviewed offset parameter differs")
            parameters.remove(OFFSET_PARAMETER)
    return document


def legacy_schema_pair(legacy_raw, rust_raw, rust_only_paths):
    """Only build version and separately checked Rust-only routes precede exact diff."""
    legacy = load_schema(legacy_raw)
    rust = without_reviewed_offset(without_reviewed_dialect(load_schema(rust_raw)))
    for document in (legacy, rust):
        if isinstance(document.get("info"), dict) and "version" in document["info"]:
            if not isinstance(document["info"]["version"], str):
                raise ValueError("OpenAPI build version must remain a string")
            document["info"]["version"] = "<volatile>"
    if FACTS_PATH in legacy.get("paths", {}):
        raise ValueError("JVM OpenAPI advertises unsupported POST /api/facts")
    if not same_schema(rust.get("paths", {}).get(FACTS_PATH), facts_path_item()):
        raise ValueError("native /api/facts path item differs from the reviewed contract")
    del rust["paths"][FACTS_PATH]
    for path in rust_only_paths:
        rust.get("paths", {}).pop(path, None)
    return legacy, rust
