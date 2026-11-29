"""Verify the supplementary compiler observations in the saved AcmeShop graph."""

import json
import subprocess
import sys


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
    assert set(counts) == {"InputSource", "TypeDeclaration", "MemberDeclaration", "DeclarationOccurrence", "BaseRelationOccurrence", "CallOccurrence"}, counts
    rows = {}
    for family, count in counts.items():
        *records, summary = facts("select", "--namespace", "graphite.apple.index", "--name", family, "--version", "1")
        assert summary["execution_complete"] and summary["records_emitted"] == count == len(records)
        assert all(item["record"]["reference"]["scope"] == inventory["scope"] for item in records)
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
    arguments = [row["explicit_arguments"]["value"] for row in calls if "explicit_arguments" in row]
    assert any(arguments) and all(arg["value"]["scope"] == base and arg["value"]["id"] > 0 for args in arguments for arg in args)
    print(f"Verified {counts} in {graph}")


if __name__ == "__main__":
    check(*sys.argv[1:])
