import Foundation
import IndexStoreDB

/// A position in a source file, as both the index store and SwiftSyntax report it:
/// 1-based line, 1-based UTF-8 column.
public struct SourcePosition: Hashable, Comparable {
    public var path: String
    public var line: Int
    public var column: Int

    public init(path: String, line: Int, column: Int) {
        self.path = path
        self.line = line
        self.column = column
    }

    /// One spelling for a path, so the files walked from the source roots and the paths
    /// the index store recorded meet on the same key: symlinks resolved, `.` and `..`
    /// removed. The compiler records the real path, so a package built from `/tmp/…`
    /// on macOS is indexed under `/private/tmp/…`, and a symlinked checkout differs the
    /// same way; joined verbatim, its literals, attributes and declared signatures would
    /// silently go missing.
    public static func canonical(_ path: String) -> String {
        URL(fileURLWithPath: path).resolvingSymlinksInPath().standardizedFileURL.path
    }

    public static func < (a: SourcePosition, b: SourcePosition) -> Bool {
        (a.path, a.line, a.column) < (b.path, b.line, b.column)
    }
}

public enum TypeKind: String, Sendable {
    case `class`, `struct`, `enum`, `protocol`, `extension`
}

public enum MemberKind: String, Sendable {
    case method, initializer, deinitializer, function, property, enumCase
}

/// A named symbol as the index store describes it.
public struct SymbolInfo: Hashable, Sendable {
    public var usr: String
    public var name: String
    public var kind: IndexSymbolKind

    public init(usr: String, name: String, kind: IndexSymbolKind) {
        self.usr = usr
        self.name = name
        self.kind = kind
    }
}

public struct TypeDecl: Equatable {
    public var symbol: SymbolInfo
    public var kind: TypeKind
    public var module: String
    public var position: SourcePosition
    public var container: String?
}

public struct MemberDecl: Equatable {
    public var symbol: SymbolInfo
    public var kind: MemberKind
    public var isStatic: Bool
    public var module: String
    public var position: SourcePosition
    /// USR of the enclosing type or extension; nil for a free function or global variable.
    public var container: String?
    /// USR of the protocol requirement or superclass member this one implements or overrides.
    public var overrides: [String]
    /// Where an Objective-C member defined in an `@implementation` is declared (its
    /// `@interface` or `@protocol`), the declaration Clang takes the types from.
    public var declaration: SourcePosition? = nil
    /// False for a member the index only declares: an Objective-C method or C function of a
    /// header with no definition in the indexed sources. A Swift protocol requirement is a
    /// definition to the index and has no body either; its container says so.
    public var hasBody: Bool = true
}

public struct SupertypeRelation: Equatable {
    public var subtype: String
    public var supertype: SymbolInfo
}

public struct CallOccurrence: Equatable {
    public var callee: SymbolInfo
    /// The enclosing function, initializer or property initializer; nil at top level.
    public var caller: SymbolInfo?
    public var module: String
    public var position: SourcePosition
    public var isDynamic: Bool
}

/// Native `baseOf` relation with its endpoints and its compiler location.
struct IndexedBaseRelation: Hashable {
    let base: SymbolInfo
    let derived: SymbolInfo
    let module: String
    let position: SourcePosition

    fileprivate var sortKey: [String] {
        [module, base.usr, derived.usr, base.name, derived.name, String(describing: base.kind), String(describing: derived.kind)]
    }
}

/// One explicit index observation before the legacy graph coalesces declarations by USR.
struct IndexedDeclaration: Hashable {
    let symbol: SymbolInfo
    let module: String
    let position: SourcePosition
    let definition: Bool
    let declaration: Bool
    let container: String?
    let overrides: [String]

    fileprivate var sortKey: [String] {
        [module, symbol.usr, symbol.name, String(describing: symbol.kind), container ?? "", definition ? "1" : "0", declaration ? "1" : "0"]
    }
}

/// What the frontend takes from the index store for one build.
public struct IndexModel {
    /// Requested source files for which the compiler index returned at least one
    /// occurrence, even if none of those occurrences become IR nodes.
    public fileprivate(set) var filesWithOccurrences = Set<String>()
    public var types: [TypeDecl] = []
    public var members: [MemberDecl] = []
    var compilerIndex: CompilerIndexEvidence?
    var baseRelations: [IndexedBaseRelation] = []
    var declarationOccurrences: [IndexedDeclaration] = []
    public var supertypes: [SupertypeRelation] = []
    public var calls: [CallOccurrence] = []
    /// Objective-C instance variables `@synthesize` created, by USR, to the USR of the
    /// property each one backs (the index's `accessorOf` relation at the `@synthesize`
    /// token); the property may belong to a protocol the class adopts or to a superclass.
    public var synthesized: [String: String] = [:]
    /// Every symbol seen, for name lookups by USR.
    public var symbols: [String: SymbolInfo] = [:]

    public init() {}
}

public enum IndexError: Error, CustomStringConvertible {
    case noStore(String)
    case noLibrary(String)
    case open(String)

    public var description: String {
        switch self {
        case .noStore(let path): return "no index store at \(path); build the package first"
        case .noLibrary(let path): return "no libIndexStore at \(path)"
        case .open(let reason): return "cannot open the index store: \(reason)"
        }
    }
}

/// Reads declarations, type relations and calls for a set of source files out of an
/// index store written by the Swift compiler (`-index-store-path`, which SwiftPM and
/// Xcode enable by default).
public final class IndexReader {
    private let storePath: String
    private let libraryPath: String
    private let db: IndexStoreDB
    private let databasePath: String

    public init(storePath: String, libraryPath: String) throws {
        self.storePath = storePath
        self.libraryPath = libraryPath
        guard FileManager.default.fileExists(atPath: storePath) else { throw IndexError.noStore(storePath) }
        guard FileManager.default.fileExists(atPath: libraryPath) else { throw IndexError.noLibrary(libraryPath) }
        let library: IndexStoreLibrary
        do {
            library = try IndexStoreLibrary(dylibPath: libraryPath)
        } catch {
            throw IndexError.open("\(error)")
        }
        databasePath = NSTemporaryDirectory() + "/graphite-index-\(ProcessInfo.processInfo.processIdentifier)-\(UInt32.random(in: 0...UInt32.max))"
        do {
            db = try IndexStoreDB(
                storePath: storePath,
                databasePath: databasePath,
                library: library,
                waitUntilDoneInitializing: true,
                readonly: false,
                listenToUnitEvents: false
            )
        } catch {
            throw IndexError.open("\(error)")
        }
        db.pollForUnitChangesAndWait(isInitialScan: true)
    }

    deinit {
        try? FileManager.default.removeItem(atPath: databasePath)
    }

    /// Locates `libIndexStore` in the toolchain: `GRAPHITE_INDEXSTORE_LIBRARY`, the
    /// toolchain of `GRAPHITE_SWIFT_TOOLCHAIN` or of the `swift` on `PATH`, `xcrun`.
    public static func locateLibrary(environment: [String: String] = ProcessInfo.processInfo.environment) -> String? {
        if let explicit = environment["GRAPHITE_INDEXSTORE_LIBRARY"], FileManager.default.fileExists(atPath: explicit) {
            return explicit
        }
        #if os(macOS)
        let name = "libIndexStore.dylib"
        #else
        let name = "libIndexStore.so"
        #endif
        var roots: [String] = []
        if let toolchain = environment["GRAPHITE_SWIFT_TOOLCHAIN"] { roots.append(toolchain) }
        for dir in (environment["PATH"] ?? "").split(separator: ":") where FileManager.default.isExecutableFile(atPath: "\(dir)/swift") {
            var url = URL(fileURLWithPath: String(dir)).resolvingSymlinksInPath()
            if url.lastPathComponent == "bin" { url.deleteLastPathComponent() }
            if url.lastPathComponent == "usr" { url.deleteLastPathComponent() }
            roots.append(url.path)
        }
        #if os(macOS)
        if let found = try? Demangler.run(URL(fileURLWithPath: "/usr/bin/xcrun"), arguments: ["--find", "swift"], input: "") {
            var url = URL(fileURLWithPath: found.trimmingCharacters(in: .whitespacesAndNewlines)).resolvingSymlinksInPath()
            url.deleteLastPathComponent()  // bin
            url.deleteLastPathComponent()  // usr
            roots.insert(url.path, at: 0)
        }
        #endif
        for root in roots {
            for candidate in ["\(root)/usr/lib/\(name)", "\(root)/lib/\(name)"]
            where FileManager.default.fileExists(atPath: candidate) {
                return candidate
            }
        }
        return nil
    }

    public func read(files: [String], includeCompilerRecords: Bool = false) throws -> IndexModel {
        let paths = Set(files.map(SourcePosition.canonical))
        let swift = paths.filter { $0.hasSuffix(".swift") }
        let raw = try swift.isEmpty ? nil : RawIndexReader(store: storePath, library: libraryPath)
        let catalog = try raw?.records(files: swift) ?? [:]
        var model = IndexModel()
        if includeCompilerRecords { model.compilerIndex = CompilerIndexEvidence() }
        var observed = Set<IndexedDeclaration>()
        var bases = Set<IndexedBaseRelation>()
        var seen = Set<String>()
        var canonical: [String: String] = [:]
        // Objective-C members declared in a header (`@property`, a protocol's methods, a
        // method whose implementation is elsewhere) have declaration occurrences only;
        // they become members when no definition of the same USR turns up.
        // The same holds for an Objective-C type: `@protocol` and `@interface` are
        // declarations, only an `@implementation` is a definition (a forward `@class` or
        // `@protocol Name;` is a reference and never counts).
        var definedMembers = Set<String>()
        var declaredMembers: [String: (symbol: SymbolInfo, occurrence: SymbolOccurrence, position: SourcePosition)] = [:]
        var declaredTypes: [String: (symbol: SymbolInfo, occurrence: SymbolOccurrence, position: SourcePosition)] = [:]
        for file in paths.sorted() {
            let records = catalog[file]
            var occurrences: [SymbolOccurrence] = []
            if (records?.count ?? 0) <= 1 {
                occurrences = db.symbolOccurrences(inFilePath: file)
            }
            // IndexStoreDB returns [] for both an empty record and an unreadable
            // one. If a unit references it, distinguish those cases before saving.
            // Multiple records always need the complete compiler contexts.
            if let records, let raw, occurrences.isEmpty || includeCompilerRecords {
                let needsLegacy = occurrences.isEmpty
                let decoded = try raw.occurrences(file: file, records: records, legacy: needsLegacy, evidence: model.compilerIndex)
                if needsLegacy { occurrences = decoded }
            }
            guard !occurrences.isEmpty else { continue }
            model.filesWithOccurrences.insert(file)
            for occurrence in occurrences {
                let rawPath = occurrence.location.path
                let path = canonical[rawPath] ?? {
                    let spelling = SourcePosition.canonical(rawPath)
                    canonical[rawPath] = spelling
                    return spelling
                }()
                let symbol = SymbolInfo(usr: occurrence.symbol.usr, name: occurrence.symbol.name, kind: occurrence.symbol.kind)
                model.symbols[symbol.usr] = symbol
                for relation in occurrence.relations {
                    let related = SymbolInfo(usr: relation.symbol.usr, name: relation.symbol.name, kind: relation.symbol.kind)
                    model.symbols[related.usr] = related
                }
                let position = SourcePosition(path: path, line: occurrence.location.line, column: occurrence.location.utf8Column)
                let roles = occurrence.roles
                for link in occurrence.relations where link.roles.contains(.baseOf) {
                    let derived = SymbolInfo(usr: link.symbol.usr, name: link.symbol.name, kind: link.symbol.kind)
                    bases.insert(IndexedBaseRelation(base: symbol, derived: derived, module: occurrence.location.moduleName, position: position))
                }
                if IndexReader.isProperty(symbol.kind) {
                    for relation in occurrence.relations where relation.roles.contains(.accessorOf) && (relation.symbol.kind == .field || relation.symbol.kind == .variable) {
                        model.synthesized[relation.symbol.usr] = symbol.usr
                    }
                }
                let explicitDeclaration = !roles.contains(.implicit) && (roles.contains(.definition) || roles.contains(.declaration))
                    ? IndexReader.decodeDeclaration(symbol, occurrence: occurrence, position: position) : nil
                if explicitDeclaration != nil {
                    let observedDeclaration = IndexedDeclaration(
                        symbol: symbol, module: occurrence.location.moduleName, position: position,
                        definition: roles.contains(.definition), declaration: roles.contains(.declaration),
                        container: occurrence.relations.first { $0.roles.contains(.childOf) }?.symbol.usr,
                        overrides: occurrence.relations.filter { $0.roles.contains(.overrideOf) }.map(\.symbol.usr).sorted()
                    )
                    observed.insert(observedDeclaration)
                }
                if roles.contains(.definition) && !roles.contains(.implicit) {
                    let key = "def \(symbol.usr) \(position.path):\(position.line):\(position.column)"
                    guard seen.insert(key).inserted else { continue }
                    // An Objective-C class is defined twice, by its `@interface` in the header
                    // and its `@implementation`: one declaration in the graph.
                    if IndexReader.isTypeLike(symbol.kind), !seen.insert("type \(symbol.usr)").inserted { continue }
                    if !IndexReader.isTypeLike(symbol.kind) { definedMembers.insert(symbol.usr) }
                    IndexReader.recordDefinition(explicitDeclaration, into: &model)
                } else if roles.contains(.declaration) && !roles.contains(.implicit) && symbol.usr.hasPrefix("c:") {
                    if IndexReader.isTypeLike(symbol.kind) {
                        if declaredTypes[symbol.usr] == nil { declaredTypes[symbol.usr] = (symbol, occurrence, position) }
                    } else if declaredMembers[symbol.usr] == nil {
                        declaredMembers[symbol.usr] = (symbol, occurrence, position)
                    }
                } else if roles.contains(.baseOf) {
                    for relation in occurrence.relations where relation.roles.contains(.baseOf) {
                        let key = "base \(relation.symbol.usr) \(symbol.usr)"
                        guard seen.insert(key).inserted else { continue }
                        model.supertypes.append(SupertypeRelation(subtype: relation.symbol.usr, supertype: symbol))
                    }
                } else if roles.contains(.call) && !roles.contains(.implicit) {
                    let container = occurrence.relations.first { $0.roles.contains(.calledBy) }
                        ?? occurrence.relations.first { $0.roles.contains(.containedBy) }
                    let caller = container.map { SymbolInfo(usr: $0.symbol.usr, name: $0.symbol.name, kind: $0.symbol.kind) }
                    let key = "call \(occurrence.location.moduleName) \(caller?.usr ?? "") \(symbol.usr) \(position.path):\(position.line):\(position.column)"
                    guard seen.insert(key).inserted else { continue }
                    model.calls.append(CallOccurrence(
                        callee: symbol,
                        caller: caller,
                        module: occurrence.location.moduleName,
                        position: position,
                        isDynamic: roles.contains(.dynamic)
                    ))
                }
            }
        }
        for usr in declaredTypes.keys.sorted() where seen.insert("type \(usr)").inserted {
            let declared = declaredTypes[usr]!
            IndexReader.recordDefinition(IndexReader.decodeDeclaration(declared.symbol, occurrence: declared.occurrence, position: declared.position), into: &model)
        }
        for usr in declaredMembers.keys.sorted() where !definedMembers.contains(usr) {
            let declared = declaredMembers[usr]!
            IndexReader.recordDefinition(IndexReader.decodeDeclaration(declared.symbol, occurrence: declared.occurrence, position: declared.position, defined: false), into: &model)
        }
        for index in model.members.indices {
            guard let declared = declaredMembers[model.members[index].symbol.usr], declared.position != model.members[index].position else { continue }
            model.members[index].declaration = declared.position
        }
        model.baseRelations = bases.sorted {
            $0.position == $1.position ? $0.sortKey.lexicographicallyPrecedes($1.sortKey) : $0.position < $1.position
        }
        model.declarationOccurrences = observed.sorted {
            if $0.position != $1.position { return $0.position < $1.position }
            let a = $0.sortKey, b = $1.sortKey
            return a == b ? $0.overrides.lexicographicallyPrecedes($1.overrides) : a.lexicographicallyPrecedes(b)
        }
        model.types.sort { $0.position < $1.position }
        model.members.sort { $0.position < $1.position }
        model.calls.sort { $0.position < $1.position }
        return model
    }

    private static func recordDefinition(_ declaration: Declaration?, into model: inout IndexModel) {
        switch declaration {
        case .type(let type): model.types.append(type)
        case .member(let member): model.members.append(member)
        case nil: break
        }
    }

    private enum Declaration {
        case type(TypeDecl)
        case member(MemberDecl)
    }

    private static func decodeDeclaration(_ symbol: SymbolInfo, occurrence: SymbolOccurrence, position: SourcePosition, defined: Bool = true) -> Declaration? {
        let container = occurrence.relations.first { $0.roles.contains(.childOf) }?.symbol
        let overrides = occurrence.relations.filter { $0.roles.contains(.overrideOf) }.map(\.symbol.usr)
        let module = occurrence.location.moduleName
        let typeKind: TypeKind?
        switch symbol.kind {
        case .class: typeKind = .class
        case .struct: typeKind = .struct
        case .enum: typeKind = .enum
        case .protocol: typeKind = .protocol
        case .extension: typeKind = .extension
        default: typeKind = nil
        }
        if let typeKind {
            return .type(TypeDecl(symbol: symbol, kind: typeKind, module: module, position: position, container: container?.usr))
        }
        // An explicit accessor (`var total: Double { ... }`) is a definition of its own;
        // the property it belongs to is the member the graph keeps.
        if let container, IndexReader.isProperty(container.kind), symbol.kind != .parameter { return nil }
        let memberKind: MemberKind
        var isStatic = false
        switch symbol.kind {
        case .instanceMethod: memberKind = .method
        case .classMethod, .staticMethod:
            memberKind = .method
            isStatic = true
        case .constructor: memberKind = .initializer
        case .destructor: memberKind = .deinitializer
        case .function:
            // Nested functions are locals of their enclosing function.
            guard container.map({ IndexReader.isTypeLike($0.kind) || $0.kind == .module }) ?? true else { return nil }
            memberKind = .function
            isStatic = true
        case .instanceProperty: memberKind = .property
        case .classProperty, .staticProperty:
            memberKind = .property
            isStatic = true
        case .variable, .field:
            // Locals live under a function: only globals (no container) and the instance
            // variables of an Objective-C class or the fields of a C struct are fields.
            if let container {
                guard IndexReader.isTypeLike(container.kind) else { return nil }
                memberKind = .property
            } else {
                memberKind = .property
                isStatic = true
            }
        case .enumConstant: memberKind = .enumCase
        default: return nil
        }
        return .member(MemberDecl(
            symbol: symbol,
            kind: memberKind,
            isStatic: isStatic,
            module: module,
            position: position,
            container: container?.usr,
            overrides: overrides,
            hasBody: defined
        ))
    }

    static func isProperty(_ kind: IndexSymbolKind) -> Bool {
        switch kind {
        case .instanceProperty, .classProperty, .staticProperty, .variable, .field: return true
        default: return false
        }
    }

    static func isTypeLike(_ kind: IndexSymbolKind) -> Bool {
        switch kind {
        case .class, .struct, .enum, .protocol, .extension: return true
        default: return false
        }
    }
}
