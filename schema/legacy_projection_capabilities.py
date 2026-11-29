"""Publish the actual historical node projections and their dedicated evaluation interfaces."""
import json


def legacy_projection_capabilities(root, nodes):
    catalog = json.loads((root / "schema/legacy-public-nodes.json").read_text())
    by_name = {binding["node"]: binding for binding in catalog["nodes"]}
    caps = []
    for key, interface in (("bindings", "cypher"), ("exploreBindings", "explore.detail")):
        for engine in (("jvm", "rust") if key == "bindings" else ("jvm", "native")):
            profile = catalog[key][engine]
            vocabulary = {}
            sources = []
            for node in nodes:
                name = node["name"]
                binding = by_name[name]
                sources.append({"namespace":"graphite.legacy.node","name":name,"version":"1"})
                vocabulary[name] = (binding["explore"] if key == "exploreBindings" else
                                    {k:v for k,v in binding.items() if k not in ("node","explore")})
            identity = {"namespace":profile["namespace"],"name":profile["name"],"revision":profile["version"]}
            semantics = {k:v for k,v in profile.items() if k not in ("namespace","name","version")}
            contract = {"semantics":semantics, "nodes":vocabulary}
            if key == "bindings":
                contract["common"] = catalog["common"]
            else:
                contract["edges"] = catalog[key]["edges"]
                edge_catalog = json.loads((root / "schema/legacy-edges.json").read_text())
                sources.extend({"namespace":"graphite.legacy.edge","name":edge["edgeClass"],"version":"1"}
                               for edge in edge_catalog["families"])
            caps.append({"id":identity, "interface":interface, "engine":"native" if engine=="rust" else engine,
                         "operation":{"namespace":profile["namespace"], "name":interface, "version":profile["version"]},
                         "sources":sources, "contract":contract})
    return {root / "backend/schema/src/projection/legacy_capabilities.json": json.dumps(caps,indent=2)+"\n"}
