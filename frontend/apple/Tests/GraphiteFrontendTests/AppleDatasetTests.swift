import Foundation
import XCTest
@testable import GraphiteFrontend
@testable import GraphiteIR

final class AppleDatasetTests: XCTestCase {
    func testMatchedEmptyArgumentsAndUnmatchedSyntaxRemainDistinct() throws {
        let file = "/probe/Test.swift"
        let first = SourcePosition(path: file, line: 1, column: 1)
        let second = SourcePosition(path: file, line: 2, column: 1)
        let callee = SymbolInfo(usr: "s:external", name: "probe()", kind: .function)
        var model = IndexModel()
        model.calls = [first, second].map {
            CallOccurrence(callee: callee, caller: nil, module: "Probe", position: $0, isDynamic: false)
        }
        var syntax = SyntaxFacts()
        syntax.calls[first] = SyntaxCall(position: first, arguments: [], literals: [])
        var header = GraphiteIRHeader()
        header.language = "swift"
        header.schemaVersion = irDatasetVersion
        header.requiredCapabilities = [irDatasetCapability]
        let output = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: output) }
        let writer = try IRWriter(url: output, header: header)
        _ = try Emitter(writer: writer, model: model, facts: [file: syntax], demangled: [:], selectedFiles: [file]).emit()
        try writer.finish()

        typealias Object = [String: Any]
        let chunks = try IRStream.chunks(of: try Data(contentsOf: output))
        let records: [Object] = try chunks.compactMap {
            guard case .factRecord(let data) = $0.chunk else { return nil }
            return try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? Object)
        }
        let roles = try records.compactMap { record -> Object? in
            let reference = try XCTUnwrap(record["reference"] as? Object)
            let family = try XCTUnwrap(reference["definition"] as? Object)
            guard family["name"] as? String == "CallOccurrence" else { return nil }
            return try XCTUnwrap(record["roles"] as? Object)
        }
        XCTAssertEqual(roles.count, 2)
        let explicit = try XCTUnwrap(roles[0]["explicit_arguments"] as? Object)
        XCTAssertEqual((explicit["value"] as? [Object])?.count, 0)
        XCTAssertNil(roles[1]["explicit_arguments"])
        XCTAssertNil(roles[0]["caller_usr"])
        let inventory = try XCTUnwrap(chunks.compactMap { chunk -> GraphiteIRDatasetSpec? in
            if case .dataset(let inventory) = chunk.chunk { return inventory }
            return nil
        }.first)
        let spec = try XCTUnwrap(JSONSerialization.jsonObject(with: inventory.specJson) as? Object)
        let families = try XCTUnwrap(spec["families"] as? [Object])
        let counts = Dictionary(uniqueKeysWithValues: try families.map { family in
            let definition = try XCTUnwrap(family["definition"] as? Object)
            let id = try XCTUnwrap(definition["id"] as? Object)
            return (try XCTUnwrap(id["name"] as? String), try XCTUnwrap(family["count"] as? Int))
        })
        XCTAssertEqual(counts, ["InputSource": 1, "TypeDeclaration": 0, "MemberDeclaration": 0, "CallOccurrence": 2, "DeclarationOccurrence": 0, "BaseRelationOccurrence": 0, "CoverageDomain": 0])
        XCTAssertEqual(chunks.last?.trailer.factCount, 3)
        let qualifiers: [Object] = try chunks.compactMap {
            guard case .qualificationItem(let data) = $0.chunk else { return nil }
            return try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? Object)
        }
        XCTAssertEqual(chunks.last?.trailer.qualificationCount, 18)
        XCTAssertEqual(qualifiers.count, 18)
        let claim = try XCTUnwrap(qualifiers.first { $0["id"] as? String == "claim-6" })
        XCTAssertEqual(claim["legacy_index"] as? Int, 6)
        XCTAssertEqual(claim["legacy_domain"] as? String, "explicit arguments at indexed call positions")
        let state = try XCTUnwrap(claim["coverage"] as? Object)
        XCTAssertEqual(state["kind"] as? String, "partial")
        XCTAssertEqual((claim["conditions"] as? [String: String])?["aspect"], "explicit-arguments")
        let observationClaim = try XCTUnwrap(qualifiers.first { $0["id"] as? String == "claim-5" })
        XCTAssertEqual((observationClaim["conditions"] as? [String: String])?["aspect"], "observations")
        XCTAssertEqual((observationClaim["coverage"] as? Object)?["kind"] as? String, "complete")
        let bases = try XCTUnwrap(claim["bases"] as? [Object])
        XCTAssertEqual(bases.first?["id"] as? String, "extraction")
        let run = try XCTUnwrap((spec["runs"] as? [Object])?.first)
        XCTAssertEqual(run["producer"] as? String, frontendName)
        XCTAssertEqual(run["inputs"] as? [String], [SourcePosition.canonical(file)])
        if let export = ProcessInfo.processInfo.environment["GRAPHITE_APPLE_IR_FIXTURE"] {
            try Data(contentsOf: output).write(to: URL(fileURLWithPath: export))
        }
    }
}
