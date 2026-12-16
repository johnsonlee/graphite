import Foundation
import GraphiteIR

/// What the compiler's index says of each call the graph holds, kept beside the graph.
///
/// The index identifies a call by its module, the USRs of the calling and the called symbol,
/// and a file, line and UTF-8 column (`IndexReader.read`). The graph's `CallSite` node is the
/// existing projection of it: the two symbols as descriptors, and the line. That projection
/// is unchanged. The USRs and the column were read and then dropped; they are recorded here
/// as one fact family, `apple:call-occurrence@1` (`ir/graphite_facts.proto`), one record per
/// call site, referring to the node by its id. When the call is matched to source syntax, the
/// fact carries the explicit arguments in order. An unmatched call leaves that role absent.
///
/// A location is recorded only where it is portable: the file's path relative to the project
/// the build was given. A file outside the project, or a build without a project root (an
/// index store read with explicit source paths), has no such spelling, and its record has no
/// `file` rather than a path of the machine the frontend ran on. Line and column are the
/// index's own numbers, 1-based, the column counted in UTF-8 bytes, recorded as 64-bit integers
/// so that no coordinate the index holds is narrowed; the `CallSite` node's own `line` is the
/// legacy field and stays as it was. Without a `file` the two numbers are raw index coordinates
/// and no more: they say where in some file the index saw the call, not which file, and are
/// not a portable location.
struct CallOccurrenceFacts {
    static let namespace = "apple"
    static let name = "call-occurrence"
    static let version: UInt32 = 1

    /// The roles, in the order a record lists its fields.
    private enum Role: UInt32, CaseIterable {
        case callSite, module, calleeUSR, callerUSR, file, line, utf8Column, explicitArguments
    }

    /// The project root every `file` is relative to, in the spelling `SourcePosition.canonical`
    /// gives a path, or nil when the build has none.
    private let projectRoot: String?
    private var records: [GraphiteIRFactRecord] = []

    init(projectRoot: String?) {
        self.projectRoot = projectRoot.map(SourcePosition.canonical)
    }

    /// Records the call the node `callSite` was emitted for.
    mutating func record(callSite: UInt32, call: CallOccurrence, explicitArguments: [UInt32]?) {
        var fields: [GraphiteIRFactField] = []
        func add(_ role: Role, _ value: GraphiteIRFactValue.OneOf_Value) {
            var field = GraphiteIRFactField()
            field.role = role.rawValue
            field.value.value = value
            fields.append(field)
        }
        add(.callSite, .nodeValue(callSite))
        // Clang indexes C and Objective-C without a module: nothing was recorded, so nothing is.
        if !call.module.isEmpty { add(.module, .stringValue(call.module)) }
        add(.calleeUSR, .stringValue(call.callee.usr))
        // A call at top level has no calling symbol.
        if let caller = call.caller { add(.callerUSR, .stringValue(caller.usr)) }
        if let file = CallOccurrenceFacts.relative(call.position.path, to: projectRoot) {
            add(.file, .stringValue(file))
        }
        // The index's own numbers, as wide as it holds them: nothing is narrowed or clamped.
        add(.line, .int64Value(Int64(call.position.line)))
        add(.utf8Column, .int64Value(Int64(call.position.column)))
        if let explicitArguments {
            var arguments = GraphiteIRFactList()
            arguments.values = explicitArguments.map { id in
                var value = GraphiteIRFactValue()
                value.value = .nodeValue(id)
                return value
            }
            add(.explicitArguments, .listValue(arguments))
        }
        var record = GraphiteIRFactRecord()
        record.fields = fields
        records.append(record)
    }

    /// The inventory to hand the writer, or nil when no call was recorded: a stream without
    /// records carries no inventory and stays a version-1 stream.
    func inventory() -> GraphiteIRFactInventory? {
        guard !records.isEmpty else { return nil }
        var family = GraphiteIRFactFamily()
        family.identity.namespace = CallOccurrenceFacts.namespace
        family.identity.name = CallOccurrenceFacts.name
        family.identity.version = CallOccurrenceFacts.version
        family.roles = Role.allCases.map(CallOccurrenceFacts.definition)
        // No claim: the index lists the calls it resolved, not every call the sources make.
        family.coverage = .unknown
        family.records = records
        var inventory = GraphiteIRFactInventory()
        inventory.contractVersion = 1
        inventory.families = [family]
        return inventory
    }

    private static func definition(of role: Role) -> GraphiteIRFactRole {
        var definition = GraphiteIRFactRole()
        switch role {
        case .callSite:
            definition.name = "call_site"
            definition.type = .node
            definition.isRequired = true
            definition.isKey = true
        case .module:
            definition.name = "module"
            definition.type = .string
        case .calleeUSR:
            definition.name = "callee_usr"
            definition.type = .string
            definition.isRequired = true
        case .callerUSR:
            definition.name = "caller_usr"
            definition.type = .string
        case .file:
            definition.name = "file"
            definition.type = .string
        case .line:
            definition.name = "line"
            definition.type = .int64
            definition.isRequired = true
        case .utf8Column:
            definition.name = "utf8_column"
            definition.type = .int64
            definition.isRequired = true
        case .explicitArguments:
            definition.name = "explicit_arguments"
            definition.type = .node
            definition.isRepeated = true
            definition.isOrdered = true
        }
        return definition
    }

    /// `path` relative to `root`, with `/` separators, or nil when `root` is nil or `path` is
    /// not inside it. Both are canonical spellings, so a plain prefix decides.
    static func relative(_ path: String, to root: String?) -> String? {
        guard let root, !root.isEmpty else { return nil }
        let prefix = root.hasSuffix("/") ? root : root + "/"
        guard path.hasPrefix(prefix), path.count > prefix.count else { return nil }
        return String(path.dropFirst(prefix.count))
    }
}
