import Foundation
import GraphiteIR

/// Supplementary compiler observations. The IR reader binds these local scopes to the saved snapshot.
final class AppleDataset {
    private var syntaxOrdinals: [SourcePosition: Int] = [:]
    typealias Object = [String: Any]
    private let writer: IRWriter
    private static let records = "producer:apple:index"
    private static let nodes = "producer:apple:ir-nodes"
    private static let string = ["kind": "string"], number = ["kind": "u32"], bool = ["kind": "bool"]
    private static let node = ["kind": "node_ref"]

    init(_ writer: IRWriter) { self.writer = writer }

    private static func id(_ name: String) -> Object {
        ["namespace": "graphite.apple.index", "name": name, "version": "1"]
    }

    private static func role(_ type: Object, required: Bool = true) -> Object {
        ["value_type": type, "required": required]
    }

    private static func definition(_ name: String, _ meaning: String, _ roles: Object) -> Object {
        ["id": id(name), "meaning": meaning, "roles": roles, "identity": [], "dependencies": []]
    }

    private static func value(_ kind: String, _ v: Any) -> Object { ["kind": kind, "value": v] }
    private static func text(_ s: String) -> Object { value("string", s) }
    private static func nodeRef(_ id: UInt32) -> Object { value("node_ref", ["scope": nodes, "id": id] as Object) }
    private static func data(_ obj: Object) throws -> Data { try JSONSerialization.data(withJSONObject: obj, options: [.sortedKeys]) }

    private static func reference(_ family: String, _ ordinal: Int) -> Object {
        ["scope": records, "definition": id(family), "id": String(ordinal)]
    }

    private func row(_ family: String, _ ordinal: Int, _ roles: Object) throws {
        let ref = Self.reference(family, ordinal)
        try writer.addFact(Self.data(["reference": ref, "roles": roles]))
    }

    func declarations(_ model: IndexModel, selected: [String], syntax: [String: SyntaxFacts]) throws {
        let selected = Set(selected.map(SourcePosition.canonical))
        let sources = selected.union(syntax.keys).union(model.filesWithOccurrences).sorted()
        let position = ["module": Self.role(Self.string), "file": Self.role(Self.string),
                        "line": Self.role(Self.number), "utf8_column": Self.role(Self.number)]
        let symbol = position.merging(["usr": Self.role(Self.string), "name": Self.role(Self.string),
            "declaration_kind": Self.role(Self.string), "container_usr": Self.role(Self.string, required: false)]) { _, new in new }
        let observed = symbol.merging([
            "is_definition": Self.role(Self.bool), "is_declaration": Self.role(Self.bool),
            "override_usrs": Self.role(["kind": "list", "ordered": false, "allow_duplicates": true, "element": Self.string] as Object)
        ]) { _, new in new }
        let relation = position.merging(Dictionary(uniqueKeysWithValues:
            ["base_usr", "base_kind", "derived_usr", "derived_kind"].map { ($0, Self.role(Self.string)) })) { _, new in new }
        let args: Object = ["kind": "list", "ordered": true, "allow_duplicates": true, "element": Self.node]
        let calls = position.merging(["callee_usr": Self.role(Self.string), "caller_usr": Self.role(Self.string, required: false),
            "site": Self.role(Self.node), "dynamic": Self.role(Self.bool), "explicit_arguments": Self.role(args, required: false)]) { _, new in new }
        var families: [(String, String, Object, Int)] = [
            ("InputSource", "Selected source or supplemental syntax file and the observations available for that path.",
             ["file": Self.role(Self.string), "selected": Self.role(Self.bool), "index_occurrences": Self.role(Self.bool),
              "syntax": Self.role(Self.bool)], sources.count),
            ("TypeDeclaration", "A type declaration observed by the index adapter, carrying the compiler USR and compilation module.", symbol, model.types.count),
            ("MemberDeclaration", "A member declaration observed by the index adapter, including declarations with no references.", symbol, model.members.count),
            ("DeclarationOccurrence", "Distinct explicit type or member index observations before canonical graph declarations are coalesced. The declaration kind is the native index symbol kind.", observed, model.declarationOccurrences.count),
            ("BaseRelationOccurrence", "Compiler index baseOf relation at a source position. Both endpoint kinds and USRs are native index observations.",
             relation, model.baseRelations.count),
            ("CallOccurrence", "An indexed call occurrence. Explicit arguments exist only when source syntax matched its position.",
             calls, model.calls.count),
        ]
        let compiler = writer.carriesQualifications ? model.compilerIndex : nil
        if let compiler { families += Self.compilerFamilies(compiler) }
        var inventory: [Object] = families.map { name, meaning, roles, count in
            var definition = Self.definition(name, meaning, roles)
            if name == "CompilerUnitRecord" || name == "CompilerRecordOccurrence" {
                definition["dependencies"] = [Self.id("CompilerRecord")]
            }
            return ["definition": definition, "count": count]
        }
        func claim(_ family: String, domain: String, aspect: String = "observations", gap: String? = nil) -> Object {
            let coverage: Object = gap.map { ["kind": "partial", "gaps": [$0]] } ?? ["kind": "complete"]
            return ["scope": Self.records, "definition": Self.id(family), "domain": domain,
                    "conditions": ["positions": "one-based line and UTF-8 column", "aspect": aspect], "coverage": coverage]
        }
        let claims = families.map { family in
            let domain: String
            switch family.0 {
            case "CompilerRecord":
                domain = "distinct named records referenced by the enumerated units for the selected Swift files"
            case "CompilerUnitRecord":
                domain = "native record dependencies of enumerated units for the selected Swift files"
            case "CompilerRecordOccurrence":
                domain = "explicit declarations, definitions and calls, and occurrences bearing baseOf, in the selected Swift records"
            default:
                domain = "enumerated \(family.0) inventory of this index adapter run"
            }
            return claim(family.0, domain: domain)
        }
        let missingSyntax = model.calls.contains { syntax[$0.position.path]?.calls[$0.position] == nil }
        let separatesSourceSyntax = writer.carriesQualifications
        let gap = separatesSourceSyntax && !model.calls.isEmpty ? "The compiler index does not attest the parsed source bytes."
            : (missingSyntax ? "Some indexed calls had no matching source syntax." : nil)
        var coverage = claims + [claim("CallOccurrence", domain: "explicit arguments at indexed call positions",
            aspect: "explicit-arguments", gap: gap)]
        if let compiler {
            let ownedFiles = Set(compiler.memberships.map(\.file))
            let missing = !selected.intersection(model.filesWithOccurrences).isSubset(of: ownedFiles)
            coverage += [claim("CompilerUnitRecord", domain: "selected source paths with indexed occurrences",
                               aspect: "source-path-membership",
                               gap: missing ? "Some indexed paths have no observed Swift compiler unit-record dependency." : nil)]
        }
        var parsed: [(SyntaxCall, String)] = []
        if separatesSourceSyntax {
            for path in syntax.keys.sorted() {
                guard let facts = syntax[path], let digest = facts.sourceSHA256 else { continue }
                for call in facts.calls.values.sorted(by: { $0.position < $1.position }) {
                    syntaxOrdinals[call.position] = parsed.count
                    parsed.append((call, digest))
                }
            }
            inventory += Self.syntaxInventory(parsed: parsed.count, matches: model.calls.filter { syntaxOrdinals[$0.position] != nil }.count)
            coverage += [
                claim("ParsedCallSyntax", domain: "call positions returned by the selected source syntax parsers"),
                claim("PositionMatchedArguments", domain: "equal positions among the recorded syntax and indexed call inventories",
                      aspect: "position-candidates")
            ]
        }
        var spec: Object = ["scope": Self.records, "base_binding": Self.nodes, "families": inventory,
                            "runs": [], "coverage": coverage]
        var qualification: [Object] = []
        if writer.carriesQualifications {
            inventory.append(["definition": Self.definition("CoverageDomain",
                "Exact index adapter enumeration domain label; unequal labels do not imply disjointness.",
                ["label": Self.role(Self.string)]), "count": 0])
            spec["families"] = inventory
            spec["runs"] = [["producer": frontendName, "version": frontendVersion,
                "inputs": sources, "options": ["scope": "enumerated index observations and matched syntax"]] as Object]
            let basis: Object = ["scope": Self.records, "id": "extraction"]
            qualification = [
                ["kind": "run", "id": "extract", "source": ["kind": "legacy_index", "index": 0]],
                ["kind": "basis", "id": "extraction", "source": ["kind": "direct",
                    "run": ["scope": Self.records, "id": "extract"], "locator": NSNull()]],
                ["kind": "domain", "id": "snapshot", "key": ["kind": "scope"], "parent": NSNull(), "split": NSNull()],
            ]
            let observations = families.map { $0.0 } + ["ParsedCallSyntax"]
            qualification += observations.map { name in
                ["kind": "assignment", "target": ["kind": "family", "definition": Self.id(name)] as Object,
                 "mode": "append", "bases": [basis]]
            }
            let candidates: Object = ["scope": Self.records, "id": "position-match"]
            let premises: [Object] = ["CallOccurrence", "ParsedCallSyntax"].map { family in
                let index = coverage.firstIndex { ($0["definition"] as? Object)?["name"] as? String == family }!
                return ["kind": "coverage", "reference": ["scope": Self.records, "id": "claim-\(index)"]]
            }
            qualification += [
                ["kind": "basis", "id": "position-match", "source": ["kind": "derived",
                    "rule": Self.id("MatchCallPosition"), "run": ["scope": Self.records, "id": "extract"], "premises": premises,
                    "context": ["definition": Self.id("MatchCallPosition"), "roles": [:] as Object] as Object] as Object],
                ["kind": "assignment", "target": ["kind": "family", "definition": Self.id("PositionMatchedArguments")] as Object,
                 "mode": "replace", "bases": [candidates]]
            ]
            for (index, claim) in coverage.enumerated() {
                let domain = "domain-\(index)"
                qualification.append(["kind": "domain", "id": domain, "parent": "snapshot", "split": NSNull(),
                    "key": ["kind": "named", "key": ["definition": Self.id("CoverageDomain"),
                        "roles": ["label": Self.text(claim["domain"] as! String)]]]])
                qualification.append(["kind": "claim", "id": "claim-\(index)", "definition": claim["definition"]!,
                    "domain": domain, "conditions": claim["conditions"]!, "coverage": claim["coverage"]!,
                    "bases": [basis], "legacy_index": index, "legacy_domain": claim["domain"]!])
            }
            spec["qualification"] = ["version": 1, "counts": ["runs": 1, "bases": 2, "batches": 0,
                "batch_members": 0, "assignments": observations.count + 1, "domains": coverage.count + 1, "claims": coverage.count]]
        }
        try writer.declareDataset(recordScope: Self.records, nodeScope: Self.nodes, spec: Self.data(spec))
        for item in qualification { try writer.addQualification(Self.data(item)) }
        if let compiler { try writeCompilerRecords(compiler) }
        for (i, entry) in parsed.enumerated() {
            let (call, digest) = entry
            try row("ParsedCallSyntax", i, ["file": Self.text(call.position.path), "source_sha256": Self.text(digest),
                "line": Self.value("u32", call.position.line), "utf8_column": Self.value("u32", call.position.column),
                "arguments": Self.value("list", call.arguments.map(Self.text))])
        }
        for (i, file) in sources.enumerated() {
            try row("InputSource", i, ["file": Self.text(file), "selected": Self.value("bool", selected.contains(file)),
                "index_occurrences": Self.value("bool", model.filesWithOccurrences.contains(file)), "syntax": Self.value("bool", syntax[file] != nil)])
        }
        for (i, base) in model.baseRelations.enumerated() {
            var roles = self.position(base.module, base.position)
            roles["base_usr"] = Self.text(base.base.usr)
            roles["derived_usr"] = Self.text(base.derived.usr)
            roles["base_kind"] = Self.text(String(describing: base.base.kind))
            roles["derived_kind"] = Self.text(String(describing: base.derived.kind))
            try row("BaseRelationOccurrence", i, roles)
        }
        for (i, decl) in model.declarationOccurrences.enumerated() {
            var roles = self.position(decl.module, decl.position)
            roles["usr"] = Self.text(decl.symbol.usr)
            roles["name"] = Self.text(decl.symbol.name)
            roles["declaration_kind"] = Self.text(String(describing: decl.symbol.kind))
            roles["is_definition"] = Self.value("bool", decl.definition)
            roles["is_declaration"] = Self.value("bool", decl.declaration)
            roles["override_usrs"] = Self.value("list", decl.overrides.map(Self.text))
            if let container = decl.container { roles["container_usr"] = Self.text(container) }
            try row("DeclarationOccurrence", i, roles)
        }
        for (i, decl) in model.types.enumerated() {
            try declaration("TypeDeclaration", i, decl.module, decl.position, decl.symbol, decl.kind.rawValue, decl.container)
        }
        for (i, decl) in model.members.enumerated() {
            try declaration("MemberDeclaration", i, decl.module, decl.position, decl.symbol, decl.kind.rawValue, decl.container)
        }
    }

    private static func syntaxInventory(parsed: Int, matches: Int) -> [Object] {
        func list(_ element: Object) -> Object { ["kind": "list", "element": element, "ordered": true, "allow_duplicates": true] }
        func ref(_ family: String) -> Object { role(["kind": "record_ref", "definition": id(family)]) }
        let syntax = definition("ParsedCallSyntax", "A call observed by the current source parser, with ordered argument text. " +
            "SHA-256 covers UTF-8 parser input bytes and locations are one-based lines and UTF-8 columns.",
            ["file": role(string), "source_sha256": role(string), "line": role(number), "utf8_column": role(number),
             "arguments": role(list(string))])
        var match = definition("PositionMatchedArguments", "A candidate match by canonical path, line and UTF-8 column. " +
            "Argument nodes retain the legacy graph interpretation. Compiled source identity is unverified.",
            ["indexed_call": ref("CallOccurrence"), "syntax": ref("ParsedCallSyntax"),
             "legacy_argument_nodes": role(list(node)), "source_alignment": role(string)])
        match["dependencies"] = [id("CallOccurrence"), id("ParsedCallSyntax")]
        let rule = definition("MatchCallPosition", "Pair the two recorded inventories by canonical path, one-based line and UTF-8 column. " +
            "Each result references its two inputs. Equal position alone supplies no compiler source content identity.", [:])
        return [["definition": syntax, "count": parsed], ["definition": match, "count": matches], ["definition": rule, "count": 0]]
    }

    private func position(_ module: String, _ location: SourcePosition) -> Object {
        ["module": Self.text(module), "file": Self.text(location.path), "line": Self.value("u32", location.line),
         "utf8_column": Self.value("u32", location.column)]
    }

    private func declaration(_ family: String, _ i: Int, _ module: String, _ at: SourcePosition,
                             _ symbol: SymbolInfo, _ kind: String, _ container: String?) throws {
        var roles = position(module, at)
        roles["usr"] = Self.text(symbol.usr)
        roles["name"] = Self.text(symbol.name)
        roles["declaration_kind"] = Self.text(kind)
        if let container { roles["container_usr"] = Self.text(container) }
        try row(family, i, roles)
    }

    func call(_ occurrence: CallOccurrence, _ index: Int, site: UInt32, explicitArguments: [UInt32]?) throws {
        var roles = position(occurrence.module, occurrence.position)
        roles["callee_usr"] = Self.text(occurrence.callee.usr)
        if let caller = occurrence.caller { roles["caller_usr"] = Self.text(caller.usr) }
        roles["site"] = Self.nodeRef(site)
        roles["dynamic"] = Self.value("bool", occurrence.isDynamic)
        if !writer.carriesQualifications, let arguments = explicitArguments { roles["explicit_arguments"] = Self.value("list", arguments.map(Self.nodeRef)) }
        try row("CallOccurrence", index, roles)
        if writer.carriesQualifications, let syntax = syntaxOrdinals[occurrence.position], let arguments = explicitArguments {
            try row("PositionMatchedArguments", index, ["indexed_call": Self.value("record_ref", Self.reference("CallOccurrence", index)),
                "syntax": Self.value("record_ref", Self.reference("ParsedCallSyntax", syntax)), "source_alignment": Self.text("unverified"),
                "legacy_argument_nodes": Self.value("list", arguments.map(Self.nodeRef))])
        }
    }
}

private extension AppleDataset {
    static func compilerFamilies(_ compiler: CompilerIndexEvidence) -> [(String, String, Object, Int)] {
        let record = role(["kind": "record_ref", "definition": id("CompilerRecord")])
        let bits = ["kind": "u64"]
        let relation: Object = ["kind": "record", "fields": ["usr": role(string), "roles": role(bits)]]
        let relations: Object = ["kind": "list", "element": relation, "ordered": true, "allow_duplicates": true]
        return [
            ("CompilerRecord", "Named libIndexStore record referenced by a selected Swift file in this index store. " +
             "Its native name identifies an index record within this snapshot.", ["name": role(string)], compiler.records.count),
            ("CompilerUnitRecord", "A compiler unit's native dependency on a record for a selected Swift file. " +
             "Unit names, target triples and output spellings are compiler-reported within this store. " +
             "A dependency does not attest source bytes, compiler flags or an Xcode target name.",
             ["record": record, "unit": role(string), "module": role(string), "file": role(string),
              "target": role(string, required: false), "output": role(string, required: false), "system": role(bool)],
             compiler.memberships.count),
            ("CompilerRecordOccurrence", "Explicit declaration, definition or call, or an occurrence bearing a baseOf relation, " +
             "read from the named native record. Symbol kind and role bits use the libIndexStore C ABI. " +
             "Relations retain the record's order. The owning units are the units referencing this record.",
             ["record": record, "usr": role(string), "name": role(string), "symbol_kind": role(number), "roles": role(bits),
              "line": role(number), "utf8_column": role(number), "relations": role(relations)],
             compiler.records.values.reduce(0) { $0 + $1.count })
        ]
    }

    func writeCompilerRecords(_ compiler: CompilerIndexEvidence) throws {
        let names = compiler.records.keys.sorted()
        let ordinals = Dictionary(uniqueKeysWithValues: names.enumerated().map { ($1, $0) })
        func record(_ name: String) -> Object { Self.value("record_ref", Self.reference("CompilerRecord", ordinals[name]!)) }
        func bits(_ flags: UInt64) -> Object { Self.value("u64", String(flags)) }
        var occurrence = 0
        for (i, name) in names.enumerated() {
            try row("CompilerRecord", i, ["name": Self.text(name)])
            for obs in compiler.records[name]! {
                let links = obs.relations.map { Self.value("record", ["usr": Self.text($0.usr), "roles": bits($0.roles)]) }
                try row("CompilerRecordOccurrence", occurrence, ["record": record(name), "usr": Self.text(obs.usr),
                    "name": Self.text(obs.name), "symbol_kind": Self.value("u32", obs.kind), "roles": bits(obs.roles),
                    "line": Self.value("u32", obs.line), "utf8_column": Self.value("u32", obs.column),
                    "relations": Self.value("list", links)])
                occurrence += 1
            }
        }
        for (i, membership) in compiler.memberships.enumerated() {
            let unit = membership.unit
            var roles = ["record": record(membership.record.name), "module": Self.text(membership.record.module),
                         "file": Self.text(membership.file), "unit": Self.text(unit.name), "system": Self.value("bool", unit.system)]
            if !unit.target.isEmpty { roles["target"] = Self.text(unit.target) }
            if !unit.output.isEmpty { roles["output"] = Self.text(unit.output) }
            try row("CompilerUnitRecord", i, roles)
        }
    }
}
