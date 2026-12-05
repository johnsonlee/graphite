import Foundation
import IndexStoreDB
import XCTest
@testable import GraphiteFrontend
@testable import GraphiteIR

final class CompilerRecordTests: XCTestCase {
    typealias Object = [String: Any]
    typealias Roles = [String: Object]

    func testSameSourceAndModuleRetainsSharedAndDistinctCompilerRecords() throws {
        let fm = FileManager.default
        let root = fm.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try fm.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? fm.removeItem(at: root) }
        let file = root.appendingPathComponent("Shared.swift")
        let store = root.appendingPathComponent("index")
        try """
            public protocol P {}
            public struct T: P {}
            public func sink() {}
            public func shared() { sink() }
            #if EXTRA
            public func extra() { sink() }
            #endif
            """.write(to: file, atomically: true, encoding: .utf8)
        for name in ["A", "B", "C"] {
            let dir = root.appendingPathComponent(name)
            try fm.createDirectory(at: dir, withIntermediateDirectories: false)
            let process = Process()
            process.executableURL = URL(fileURLWithPath: "/usr/bin/env")
            process.arguments = ["swiftc", "-module-name", "Shared", "-index-store-path", store.path,
                "-c", file.path, "-o", dir.appendingPathComponent("Shared.o").path] + (name == "C" ? ["-D", "EXTRA"] : [])
            try process.run()
            process.waitUntilExit()
            XCTAssertEqual(process.terminationStatus, 0)
        }
        var options = BuildOptions()
        options.sources = [file.path]
        options.indexStore = store.path
        let ir = root.appendingPathComponent("graph.ir")
        _ = try Frontend(options: options).build(to: ir)
        let chunks = try IRStream.chunks(of: Data(contentsOf: ir))
        var rows: [String: [Roles]] = [:]
        for chunk in chunks {
            guard case .factRecord(let bytes) = chunk.chunk else { continue }
            let row = try XCTUnwrap(JSONSerialization.jsonObject(with: bytes) as? Object)
            let ref = try XCTUnwrap(row["reference"] as? Object)
            let name = try XCTUnwrap((ref["definition"] as? Object)?["name"] as? String)
            rows[name, default: []].append(try XCTUnwrap(row["roles"] as? Roles))
        }
        func owner(_ row: Roles) throws -> String {
            let reference = try XCTUnwrap(row["record"]?["value"] as? Object)
            XCTAssertEqual((reference["definition"] as? Object)?["name"] as? String, "CompilerRecord")
            return try XCTUnwrap(reference["id"] as? String)
        }
        let members = try XCTUnwrap(rows["CompilerUnitRecord"])
        XCTAssertEqual(members.count, 3)
        XCTAssertEqual(Set(members.compactMap { $0["unit"]?["value"] as? String }).count, 3)
        XCTAssertEqual(Set(members.compactMap { $0["module"]?["value"] as? String }), ["Shared"])
        XCTAssertTrue(members.allSatisfy { !(($0["target"]?["value"] as? String) ?? "").isEmpty })
        let owners = try Dictionary(uniqueKeysWithValues: members.map { row in
            let output = try XCTUnwrap(row["output"]?["value"] as? String)
            return (URL(fileURLWithPath: output).deletingLastPathComponent().lastPathComponent, try owner(row))
        })
        XCTAssertEqual(Set(owners.keys), ["A", "B", "C"])
        XCTAssertEqual(owners["A"], owners["B"])
        XCTAssertNotEqual(owners["A"], owners["C"])
        XCTAssertEqual(rows["CompilerRecord"]?.count, 2)
        let observed = try XCTUnwrap(rows["CompilerRecordOccurrence"])
        func ownersOf(_ name: String, _ line: Int, _ role: SymbolRole) throws -> [String] {
            try observed.filter { row in
                guard let bits = (row["roles"]?["value"] as? String).flatMap(UInt64.init) else { return false }
                return row["name"]?["value"] as? String == name && row["line"]?["value"] as? Int == line &&
                    SymbolRole(rawValue: bits).contains(role)
            }.map(owner)
        }
        let records = Set(owners.values)
        XCTAssertEqual(Set(try ownersOf("shared()", 4, .definition)), records)
        XCTAssertEqual(Set(try ownersOf("sink()", 4, .call)), records)
        XCTAssertEqual(try ownersOf("sink()", 6, .call), [try XCTUnwrap(owners["C"])])
        let bases = observed.filter { row in
            let relations = row["relations"]?["value"] as? [Object] ?? []
            return relations.contains { item in
                let roles = (item["value"] as? Roles)?["roles"]?["value"] as? String
                return roles.flatMap(UInt64.init).map { SymbolRole(rawValue: $0).contains(.baseOf) } ?? false
            }
        }
        XCTAssertEqual(Set(try bases.map(owner)), records)
        // Existing call sites keep one shared call and one conditionally compiled call.
        XCTAssertEqual(rows["CallOccurrence"]?.count, 2)
    }
}
