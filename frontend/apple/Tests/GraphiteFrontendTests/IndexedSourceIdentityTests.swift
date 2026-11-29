import Foundation
import XCTest
@testable import GraphiteFrontend
@testable import GraphiteIR

final class IndexedSourceIdentityTests: XCTestCase {
    typealias Object = [String: Any]

    func testEditedSourceAtTheSameIndexedPositionHasIndependentArgumentEvidence() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: root) }
        let file = root.appendingPathComponent("Probe.swift")
        let store = root.appendingPathComponent("index")
        let original = "func sink(_ x: Int = 1) {}\nfunc probe() { sink(7) }\n"
        try original.write(to: file, atomically: true, encoding: .utf8)
        let compile = Process()
        compile.executableURL = URL(fileURLWithPath: "/usr/bin/env")
        compile.arguments = ["swiftc", "-typecheck", "-module-name", "Probe", "-index-store-path", store.path, file.path]
        try compile.run()
        compile.waitUntilExit()
        XCTAssertEqual(compile.terminationStatus, 0)
        var options = BuildOptions()
        options.sources = [file.path]
        options.indexStore = store.path
        var digests: [String] = []
        var indexUSRs: [String] = []
        for (label, arguments) in [("original", ["7"]), ("edited", [])] {
            if label == "edited" {
                try original.replacingOccurrences(of: "sink(7)", with: "sink()").write(to: file, atomically: true, encoding: .utf8)
            }
            let output = root.appendingPathComponent(label + ".ir")
            _ = try Frontend(options: options).build(to: output)
            let chunks = try IRStream.chunks(of: Data(contentsOf: output))
            var roles = [String: Object]()
            for chunk in chunks {
                guard case .factRecord(let bytes) = chunk.chunk else { continue }
                let row = try XCTUnwrap(JSONSerialization.jsonObject(with: bytes) as? Object)
                let reference = try XCTUnwrap(row["reference"] as? Object)
                let def = try XCTUnwrap(reference["definition"] as? Object)
                roles[try XCTUnwrap(def["name"] as? String)] = row["roles"] as? Object
            }
            let indexed = try XCTUnwrap(roles["CallOccurrence"])
            XCTAssertNil(indexed["explicit_arguments"])
            indexUSRs.append(try XCTUnwrap((indexed["callee_usr"] as? Object)?["value"] as? String))
            let syntax = try XCTUnwrap(roles["ParsedCallSyntax"])
            digests.append(try XCTUnwrap((syntax["source_sha256"] as? Object)?["value"] as? String))
            let values = try XCTUnwrap((syntax["arguments"] as? Object)?["value"] as? [Object])
            XCTAssertEqual(values.compactMap { $0["value"] as? String }, arguments)
            let pair = try XCTUnwrap(roles["PositionMatchedArguments"])
            XCTAssertEqual((pair["source_alignment"] as? Object)?["value"] as? String, "unverified")
            let claim = try XCTUnwrap(try chunks.compactMap { chunk -> Object? in
                guard case .qualificationItem(let bytes) = chunk.chunk else { return nil }
                let item = try XCTUnwrap(JSONSerialization.jsonObject(with: bytes) as? Object)
                return (item["conditions"] as? [String: String])?["aspect"] == "explicit-arguments" ? item : nil
            }.first)
            XCTAssertEqual((claim["coverage"] as? Object)?["kind"] as? String, "partial")
        }
        XCTAssertEqual(indexUSRs[0], indexUSRs[1])
        XCTAssertEqual(digests, ["e67e0f01c89a4968d5ad9f2e9ff31ec8e2b2180782a81a0b79c96a9b4dbb3509", "eb317d0d0e3cee3ace8f0b30c2b3fe30698319afb5c144cee88c1d27c87b268f"])
    }

    func testV2KeepsPositionalArgumentProjection() throws {
        let file = "/probe/Stable.swift"
        let syntax = SyntaxFacts.parse(source: "probe()", path: file)
        let at = SourcePosition(path: file, line: 1, column: 1)
        var model = IndexModel()
        model.calls = [CallOccurrence(callee: SymbolInfo(usr: "s:probe", name: "probe()", kind: .function),
                                      caller: nil, module: "Probe", position: at, isDynamic: false)]
        var header = GraphiteIRHeader()
        header.schemaVersion = 2
        header.requiredCapabilities = ["graphite.dataset/1"]
        let output = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: output) }
        let writer = try IRWriter(url: output, header: header)
        _ = try Emitter(writer: writer, model: model, facts: [file: syntax], demangled: [:], selectedFiles: [file]).emit()
        try writer.finish()
        let bytes = try Data(contentsOf: output)
        let chunks = try IRStream.chunks(of: bytes)
        XCTAssertEqual(chunks.last?.trailer.factCount, 2)
        let args = try XCTUnwrap(try chunks.compactMap { chunk -> Object? in
            guard case .factRecord(let bytes) = chunk.chunk else { return nil }
            let row = try XCTUnwrap(JSONSerialization.jsonObject(with: bytes) as? Object)
            return (row["roles"] as? Object)?["explicit_arguments"] as? Object
        }.first)
        XCTAssertEqual((args["value"] as? [Object])?.count, 0)
        if let path = ProcessInfo.processInfo.environment["GRAPHITE_APPLE_V2_FIXTURE"] {
            try bytes.write(to: URL(fileURLWithPath: path))
        }
    }
}
