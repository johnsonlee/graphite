import SwiftProtobuf

// Compatibility decoder for the original dataset trailer's field 4 VARINT. The
// canonical trailer now uses field 4 LENGTH_DELIMITED for completeness and field 6
// for the optional count. Let protobuf handle wire types and singular last-wins.
private struct LegacyTrailerCount: SwiftProtobuf.Message, SwiftProtobuf._MessageImplementationBase {
    static let protoMessageName = "graphite.ir.compat.LegacyTrailerCount"
    var count: UInt64?
    var unknownFields = SwiftProtobuf.UnknownStorage()

    init() {}

    mutating func decodeMessage<D: SwiftProtobuf.Decoder>(decoder: inout D) throws {
        while let field = try decoder.nextFieldNumber() {
            if field == 4 { try decoder.decodeSingularUInt64Field(value: &count) }
        }
    }

    func traverse<V: SwiftProtobuf.Visitor>(visitor: inout V) throws {
        if let count { try visitor.visitSingularUInt64Field(value: count, fieldNumber: 4) }
        try unknownFields.traverse(visitor: &visitor)
    }

    static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.count == rhs.count && lhs.unknownFields == rhs.unknownFields
    }
}

extension GraphiteIRTrailer {
    mutating func normalizeLegacyFactCount() throws {
        guard let legacy = try LegacyTrailerCount(serializedBytes: unknownFields.data).count else { return }
        guard !hasFactCount || factCount == legacy else { throw IRError.dataset("Conflicting IR trailer fact counts") }
        factCount = legacy
        // Preserve all unknown fields, including the original alias, for round trips.
    }
}
