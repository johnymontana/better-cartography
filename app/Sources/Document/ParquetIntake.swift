// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

struct ParquetDraft: Equatable {
    struct Read: Encodable {
        let stableKey: String
        let filterField, filterEquals: String?
    }
    var key = ""
    var field = ""
    var value = ""
    var read: Read? {
        if key.isEmpty && field.isEmpty { return nil }
        return Read(stableKey: key, filterField: field.isEmpty ? nil : field,
                    filterEquals: field.isEmpty ? nil : value)
    }
}

struct ParquetControls: View {
    let layer: LocalInspection.Layer
    @Binding var draft: ParquetDraft
    var body: some View {
        Picker("Stable key for refresh", selection: $draft.key) {
            Text("No refresh").tag("")
            ForEach(layer.fields.indices, id: \.self) { i in
                let field = layer.fields[i]
                if field.suggested == "text" || field.suggested == "integer" {
                    Text(verbatim: field.name).tag(field.name)
                }
            }
        }
        .onChange(of: draft.key) { _, key in
            if key.isEmpty { draft.field = "" }
        }
        HStack {
            Picker("Filter", selection: $draft.field) {
                Text("All rows").tag("")
                ForEach(layer.fields.indices, id: \.self) { i in
                    if layer.fields[i].suggested != nil {
                        Text(verbatim: layer.fields[i].name).tag(layer.fields[i].name)
                    }
                }
            }
            TextField("Equals", text: $draft.value).disabled(draft.field.isEmpty)
        }.disabled(draft.key.isEmpty)
        Text("Keep the key column as text or integer. Filters compare exact text. Review the full file size above.")
            .font(.caption).foregroundStyle(.secondary)
    }
}

struct ParquetReview {
    struct Counts: Decodable {
        let rows, retained, added, removed: Int
        let column: String?
        let key: String
        let warnings: [String]
    }
    let counts: Counts
    let selection: String
    let fields: [String]
    let filter: String?

    init(_ text: String) throws {
        counts = try CatalogJSON.decode(Counts.self, from: text)
        guard let result = try JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any],
              let selection = result["selection"] as? [String: Any],
              let layers = selection["layers"] as? [[String: Any]], layers.count == 1,
              let columns = layers[0]["fields"] as? [[String: String]] else {
            throw CocoaError(.fileReadCorruptFile)
        }
        fields = columns.compactMap { $0["name"] }
        if let read = layers[0]["parquet"] as? [String: Any],
           let field = read["filter_field"] as? String,
           let value = read["filter_equals"] as? String {
            filter = "\(field) = \(value)"
        } else {
            filter = nil
        }
        self.selection = String(decoding: try JSONSerialization.data(withJSONObject: selection), as: UTF8.self)
    }
}

extension LocalIntakeModel {
    @discardableResult
    func reviewParquet() -> Task<Void, Never>? {
        guard let destination, !request.isLoading else { return nil }
        let engine = document.engine
        let job = engine.localInspector(path: path.path)
        message = nil
        revisionPreview = nil
        return request.start(cancelPreparation: { job.cancel() }, prepare: { [access] in
            defer { withExtendedLifetime(access) {} }
            return try engine.parquetRevision(layerId: destination, job: job)
        }, apply: { [self] text in
            revisionPreview = try ParquetReview(text)
        }, failure: { [self] error in message = tableErrorMessage(error) })
    }
}

struct ParquetSummary: View {
    let review: ParquetReview
    var body: some View {
        let result = review.counts
        VStack(alignment: .leading, spacing: 7) {
            Text("Review Parquet Revision").font(.headline)
            Text("Geometry · \(result.column ?? "Attribute table")")
            Text("Fields · \(review.fields.joined(separator: ", "))")
            Text("Filter · \(review.filter ?? "All rows")")
            Text("\(result.rows) rows · key \(result.key)")
            Text("\(result.retained) retained · \(result.added) added · \(result.removed) removed")
            ForEach(result.warnings.indices, id: \.self) { index in
                Text(verbatim: result.warnings[index])
            }
        }.textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
    }
}
