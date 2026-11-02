// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation

struct SavedJoinTable: Identifiable {
    struct Record: Decodable {
        struct Output: Decodable {
            struct Storage: Decodable {
                struct Field: Decodable {
                    let name: String
                    let saved_type: String
                }
                struct Policy: Decodable { let kind: String }
                let read_policy: Policy?
                let kind: String
                let fields: [Field]?
            }
            let name: String
            let storage: Storage
        }
        let id: String
        let name: String
        let outputs: [Output]
    }

    let intakeID: String
    let output: Int
    let label: String
    let columns: [ColumnInfo]
    var id: String { "\(intakeID)/\(output)" }

    static func decode(_ json: String) throws -> [Self] {
        try JSONDecoder().decode([Record].self, from: Data(json.utf8)).flatMap { record in
            record.outputs.enumerated().compactMap { index, entry in
                guard entry.storage.kind == "table", let fields = entry.storage.fields else { return nil }
                return SavedJoinTable(intakeID: record.id, output: index, label: "\(record.name) · \(entry.name)",
                                      columns: fields.map { ColumnInfo(name: $0.name, dataType: $0.saved_type) })
            }
        }
    }
}

struct TableJoinReview: Decodable {
    struct Audit: Decodable {
        let matched_layer_rows: Int
        let unmatched_layer_rows: Int
        let unmatched_source_rows: Int
        let null_layer_keys: Int
        let null_source_keys: Int
        let unconvertible_source_keys: Int
        let duplicate_layer_keys: Int
        let duplicate_source_keys: Int
        let duplicate_source_examples: [String]
        let cardinality: String
    }
    let revision: UInt64
    let audit: Audit
    let columns: [[String]]
    let preview_digest: String
}
