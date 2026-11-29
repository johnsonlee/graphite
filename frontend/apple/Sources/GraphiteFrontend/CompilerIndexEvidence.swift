import Foundation

/// Names here belong to the one index store that was actually read. A shared record
/// has one payload and any number of unit dependencies, even at an identical source path.
final class CompilerIndexEvidence {
    struct Relation {
        let usr: String
        let roles: UInt64
    }
    struct Observation {
        let usr: String
        let name: String
        let kind: UInt32
        let line: UInt32
        let column: UInt32
        let roles: UInt64
        let relations: [Relation]
    }
    struct Membership {
        let file: String
        let record: RawIndexReader.Record
        let unit: RawIndexReader.Unit
    }
    var records: [String: [Observation]] = [:]
    var memberships: [Membership] = []

    func addMemberships(file: String, record: RawIndexReader.Record, units: Set<RawIndexReader.Unit>) {
        let sorted = units.sorted {
            ($0.name, $0.target, $0.output, $0.system ? 1 : 0) < ($1.name, $1.target, $1.output, $1.system ? 1 : 0)
        }
        memberships += sorted.map { Membership(file: file, record: record, unit: $0) }
    }
}
