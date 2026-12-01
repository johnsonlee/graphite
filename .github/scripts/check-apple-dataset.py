"""Verify the supplementary compiler observations in the saved AcmeShop graph."""

import argparse
import base64
import copy
import json
import subprocess
import tempfile
from pathlib import Path


def check(cli, graph):
    def facts(*args):
        output = subprocess.check_output([cli, "facts", *args, graph], text=True)
        return [json.loads(line) for line in output.splitlines()]

    inventory = facts("inventory")[0]["inventory"]
    base = inventory["base_binding"]
    counts = {
        family["definition"]["id"]["name"]: family["count"]
        for family in inventory["families"]
        if family["definition"]["id"]["namespace"] == "graphite.apple.index"
    }
    qualified = "qualification" in inventory
    syntax_families = {"CoverageDomain", "ParsedCallSyntax", "PositionMatchedArguments", "MatchCallPosition",
                       "CompilerRecord", "CompilerUnitRecord", "CompilerRecordOccurrence"} if qualified else set()
    assert set(counts) == syntax_families | {"InputSource", "TypeDeclaration", "MemberDeclaration", "DeclarationOccurrence", "BaseRelationOccurrence", "CallOccurrence"}, counts
    rows = {}
    compiler_records = set()
    for family, count in counts.items():
        *records, summary = facts("select", "--namespace", "graphite.apple.index", "--name", family, "--version", "1")
        assert summary["execution_complete"] and summary["records_emitted"] == count == len(records)
        assert all(item["record"]["reference"]["scope"] == inventory["scope"] for item in records)
        if family == "CompilerRecord":
            compiler_records = {item["record"]["reference"]["id"] for item in records}
        rows[family] = [item["record"]["roles"] for item in records]

    sources = {row["file"]["value"] for row in rows["InputSource"] if row["selected"]["value"]}
    assert any(path.endswith("/CommandLineTool/Tool.swift") for path in sources)
    types = {(row["module"]["value"], row["name"]["value"]) for row in rows["TypeDeclaration"]}
    assert {("AcmeShop", "CartService"), ("AcmeShop", "PaymentMethod"), ("AcmeShop", "Auditable")} <= types
    enum_usr = next(row["usr"]["value"] for row in rows["TypeDeclaration"] if row["name"]["value"] == "PaymentMethod")
    cases = {row["name"]["value"] for row in rows["MemberDeclaration"]
             if row.get("container_usr", {}).get("value") == enum_usr and row["declaration_kind"]["value"] == "enumCase"}
    assert cases == {"card", "applePay"}, cases
    index_cases = {row["name"]["value"] for row in rows["DeclarationOccurrence"]
                   if row.get("container_usr", {}).get("value") == enum_usr and row["declaration_kind"]["value"] == "enumConstant"}
    assert index_cases == cases
    assert any(row["declaration_kind"]["value"] == "staticProperty" for row in rows["DeclarationOccurrence"])
    type_usrs = {row["usr"]["value"]: row["name"]["value"] for row in rows["TypeDeclaration"]}
    base_relations = {(type_usrs.get(row["derived_usr"]["value"]), type_usrs.get(row["base_usr"]["value"]), row["base_kind"]["value"])
                      for row in rows["BaseRelationOccurrence"]}
    assert {("CartService", "Auditable", "protocol"), ("PaymentClient", "BaseClient", "class")} <= base_relations, base_relations
    assert any(row["usr"]["value"].startswith("s:") for row in rows["MemberDeclaration"])
    calls = rows["CallOccurrence"]
    assert any(row["module"]["value"] == "AcmeShopTool" for row in calls)
    assert all(row["file"]["value"] in sources and row["line"]["value"] > 0 and row["utf8_column"]["value"] > 0 for row in calls)
    assert all(row["site"]["value"]["scope"] == base and row["site"]["value"]["id"] > 0 for row in calls)
    if qualified:
        assert all("explicit_arguments" not in row for row in calls)
        syntax = rows["ParsedCallSyntax"]
        assert any(row["arguments"]["value"] for row in syntax)
        assert all(len(row["source_sha256"]["value"]) == 64 for row in syntax)
        def record(row):
            ref = row["record"]["value"]
            assert ref["scope"] == inventory["scope"] and ref["definition"] == {
                "namespace": "graphite.apple.index", "name": "CompilerRecord", "version": "1"}
            return ref["id"]

        units = rows["CompilerUnitRecord"]
        observed = rows["CompilerRecordOccurrence"]
        assert compiler_records == {record(unit) for unit in units}
        assert observed and {record(row) for row in observed} <= compiler_records
        assert {row["module"]["value"] for row in units} >= {"AcmeShop", "AcmeShopTool"}
        assert all(unit["unit"]["value"] and unit["target"]["value"] for unit in units)
        assert all("source_sha256" not in unit for unit in units)
        claims = [c for c in inventory["coverage"] if c["definition"]["name"] == "CallOccurrence" and
                  c["conditions"].get("aspect") == "explicit-arguments"]
        assert len(claims) == 1 and claims[0]["coverage"]["kind"] == "partial", claims
        with tempfile.TemporaryDirectory() as tmp:
            output = Path(tmp) / "facts"
            subprocess.run([cli, "facts", "export", graph, "-o", str(output)], check=True)
            items = [json.loads(line) for line in (output / "qualification.ndjson").read_text().splitlines()]
        assignments = [i for i in items if i["kind"] == "assignment"]
        assert all(i["target"]["kind"] == "family" for i in assignments), assignments
        [assignment] = [i for i in assignments if i["target"]["definition"]["name"] == "PositionMatchedArguments"]
        [basis] = assignment["bases"]
        assert assignment["mode"] == "replace" and basis["scope"] == inventory["scope"]
        [rule] = [i["source"] for i in items if i["kind"] == "basis" and i["id"] == basis["id"]]
        assert rule["kind"] == "derived" and rule["rule"] == {
            "namespace": "graphite.apple.index", "name": "MatchCallPosition", "version": "1"}
        premise_ids = {p["reference"]["id"] for p in rule["premises"] if p["kind"] == "coverage" and
                       p["reference"]["scope"] == inventory["scope"]}
        premise_claims = [i for i in items if i["kind"] == "claim" and i["id"] in premise_ids]
        assert len(rule["premises"]) == len(premise_claims) == 2
        assert {c["definition"]["name"] for c in premise_claims} == {"CallOccurrence", "ParsedCallSyntax"}
        assert all(c["conditions"]["aspect"] == "observations" for c in premise_claims)
        candidates = rows["PositionMatchedArguments"]
        assert all(row["source_alignment"]["value"] == "unverified" for row in candidates)
        arguments = [row["legacy_argument_nodes"]["value"] for row in candidates]
    else:
        arguments = [row["explicit_arguments"]["value"] for row in calls if "explicit_arguments" in row]
    assert any(arguments) and all(arg["value"]["scope"] == base and arg["value"]["id"] > 0 for args in arguments for arg in args)
    print(f"Verified {counts} in {graph}")


def check_producer_inventory(cli, graph, producer_ir, jvm_jar):
    # Read the actual pre-import bytes with generated Protobuf messages, not the
    # importer/sink being tested. The Java source runs against the existing jar.
    extractor = Path(__file__).with_name("ReadProducerFacts.java")
    raw = subprocess.check_output([
        "java", "-Xmx256m", "-cp", str(jvm_jar), str(extractor), str(producer_ir)
    ], text=True)
    records = []
    spec = None
    for line in raw.splitlines():
        fields = line.split("\t")
        if fields[0] == "D":
            assert spec is None
            spec = json.loads(base64.b64decode(fields[1]))
            record_scope, node_scope = (base64.b64decode(value).decode("utf8") for value in fields[2:])
            assert spec["scope"] == record_scope and spec["base_binding"] == node_scope
        else:
            assert fields[0] == "R"
            records.append(json.loads(base64.b64decode(fields[1])))
    assert spec is not None
    with tempfile.TemporaryDirectory() as tmp:
        output = Path(tmp) / "export"
        subprocess.run([cli, "facts", "export", graph, "-o", str(output)], check=True)
        saved = json.loads((output / "spec.json").read_text())
        actual = [json.loads(line) for line in (output / "records.ndjson").read_text().splitlines()]

    def family_key(identity):
        return (identity["namespace"], identity["name"], identity["version"])

    def inventory(families):
        result = {}
        for family in families:
            value = copy.deepcopy(family)
            definition = value["definition"]
            key = family_key(definition["id"])
            assert key not in result
            # Dependency identities form a set. Role arrays and records do not.
            definition["dependencies"].sort(key=family_key)
            result[key] = value
        return result

    expected_families = inventory(spec["families"])
    assert inventory(saved["families"]) == expected_families
    assert saved["qualification"] == spec["qualification"]
    # The v3 importer appends its envelope run; original runs stay in order.
    def run(value):
        return {key: value.get(key) for key in ("run_id", "producer", "version", "inputs", "options")}
    assert len(saved["runs"]) == len(spec["runs"]) + 1
    assert [run(value) for value in saved["runs"][:-1]] == [run(value) for value in spec["runs"]]
    assert saved["runs"][-1]["options"]["header.schema_version"] == "3"

    def record_reference(reference):
        assert reference["scope"] == record_scope
        reference["scope"] = saved["scope"]

    def typed(value):
        kind = value["kind"]
        if kind == "node_ref":
            assert value["value"]["scope"] == node_scope
            value["value"]["scope"] = saved["base_binding"]
            value["value"]["id"] += 1  # Documented IR dense zero-based -> saved one-based IDs.
        elif kind == "record_ref":
            record_reference(value["value"])
        elif kind == "list":
            for child in value["value"]:
                typed(child)
        elif kind == "record":
            for child in value["value"].values():
                typed(child)
        elif kind == "list_tree":
            for token in value["value"]:
                if token["kind"] == "leaf":
                    typed(token["value"])
        # Scalar strings/opaque representations are never scope-rewritten.

    expected = copy.deepcopy(records)
    for row in expected:
        record_reference(row["reference"])
        for value in row["roles"].values():
            typed(value)
    assert len(actual) == len(expected) == sum(f["count"] for f in spec["families"])
    assert all(family_key(row["reference"]["definition"]) in expected_families for row in actual + expected)
    for key, family in expected_families.items():
        before = [row for row in expected if family_key(row["reference"]["definition"]) == key]
        after = [row for row in actual if family_key(row["reference"]["definition"]) == key]
        assert len(before) == family["count"], key
        assert after == before, key  # Includes IDs, ordered roles and repeated references.
    print(f"Verified producer IR -> first import: {len(expected_families)} families, {len(expected)} records")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cli")
    parser.add_argument("graph")
    parser.add_argument("--producer-ir")
    parser.add_argument("--jvm-jar")
    args = parser.parse_args()
    if bool(args.producer_ir) != bool(args.jvm_jar):
        parser.error("--producer-ir and --jvm-jar must be supplied together")
    check(args.cli, args.graph)
    if args.producer_ir:
        check_producer_inventory(args.cli, args.graph, args.producer_ir, args.jvm_jar)
