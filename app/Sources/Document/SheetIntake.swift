// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

struct TableOptions: Codable, Sendable {
    let worksheet, range: String?
    let headerRow: UInt32?
    let encoding, delimiter: String?
}

struct TablePreview: Decodable {
    struct Column: Decodable {
        let name, inferred: String
        let empty, cachedFormulas, uncachedFormulas, dates, errors: Int
        let samples: [String]
    }
    let options: TableOptions
    let worksheets: [String]
    let columns: [Column]
    let firstRow, lastRow: Int
    let dateSystem: String?
}

struct IntakeSelection: Encodable {
    let refresh: KMLTarget?
    let version: Int
    let digest: String
    let layers: [LocalSelectionDraft.Choice]
}

struct TableReaderForm: Equatable, Sendable {
    var worksheet = ""
    var range = ""
    var header = ""
    var encoding = "utf8"
    var delimiter = ""

    struct InvalidHeader: LocalizedError {
        var errorDescription: String? { "Enter a positive row number or leave Header empty." }
    }

    func options(workbook: Bool) throws -> TableOptions {
        let row = UInt32(header)
        if !header.isEmpty && (row ?? 0) < 1 { throw InvalidHeader() }
        return TableOptions(worksheet: workbook && !worksheet.isEmpty ? worksheet : nil,
                            range: range.isEmpty ? nil : range, headerRow: row,
                            encoding: workbook ? nil : encoding,
                            delimiter: workbook || delimiter.isEmpty ? nil : delimiter)
    }
}

struct TableReadControls: View {
    @Bindable var model: LocalIntakeModel

    var body: some View {
        HStack {
            if model.isWorkbook {
                TextField("Sheet", text: $model.table.worksheet, prompt: Text("First"))
                    .accessibilityLabel("Worksheet")
                if !model.worksheets.isEmpty {
                    Menu("Sheets") {
                        ForEach(model.worksheets, id: \.self) { name in
                            Button(name) {
                                guard model.table.worksheet != name || model.report == nil ||
                                    model.table != model.inspectedForm else { return }
                                model.table.worksheet = name
                                model.inspect()
                            }
                        }
                    }.fixedSize()
                }
            } else {
                Picker("Encoding", selection: $model.table.encoding) {
                    Text("UTF-8").tag("utf8")
                    Text("Latin-1").tag("latin1")
                    Text("UTF-16 LE").tag("utf16_le")
                    Text("UTF-16 BE").tag("utf16_be")
                }
                Picker("Delimiter", selection: $model.table.delimiter) {
                    Text("Default").tag("")
                    Text("Comma").tag(",")
                    Text("Tab").tag("\t")
                    Text("Pipe").tag("|")
                    Text("Semicolon").tag(";")
                }
            }
            Text("Range").foregroundStyle(.secondary)
            TextField("Range", text: $model.table.range, prompt: Text("A1:F50"))
                .labelsHidden().frame(width: 92).accessibilityLabel("Cell range")
            Text("Header").foregroundStyle(.secondary)
            TextField("Header", text: $model.table.header, prompt: Text("First"))
                .labelsHidden().frame(width: 54).accessibilityLabel("Header row")
        }
        if model.table != model.inspectedForm {
            Text("Choose Inspect Again to review these settings.").foregroundStyle(.secondary)
        }
    }
}

struct TableSamples: View {
    let preview: TablePreview
    var body: some View {
        Text("Header at row \(preview.firstRow) · through row \(preview.lastRow) · no rows discarded")
        if let epoch = preview.dateSystem {
            Text("Workbook date system \(epoch). Serial days stay as text. No time zone conversion.")
        }
        ForEach(preview.columns, id: \.name) { item in
            VStack(alignment: .leading, spacing: 3) {
                Text("\(item.name) · inferred \(item.inferred) · \(item.empty) empty · \(item.dates) dates")
                if item.cachedFormulas + item.uncachedFormulas + item.errors > 0 {
                    Text("\(item.cachedFormulas) cached results · \(item.uncachedFormulas) missing results · \(item.errors) errors")
                }
                Text(verbatim: item.samples.joined(separator: "  ·  ")).foregroundStyle(.secondary)
            }.font(.caption).textSelection(.enabled)
        }
    }
}

struct JoinDraft {
    var key = ""
    var otherKey = ""
    var prefix = "sheet_"
}

struct SheetJoinReview: Decodable {
    struct Diagnostics: Decodable {
        let matched, unmatchedLayer, unmatchedSheet, nullLayer, nullSheet: Int
        let duplicateLayer, duplicateSheet, unconvertible: Int
        let addedKeys, removedKeys, editedRows: Int
        var allowed: Bool { duplicateSheet == 0 && unconvertible == 0 && editedRows == 0 }
    }
    struct Mapping: Decodable {
        struct Selection: Decodable {
            struct Choice: Decodable {
                let sheet: TableOptions?
            }
            let layers: [Choice]
            let digest: String
        }
        let key, otherKey, prefix: String
        let selection: Selection
    }
    let mapping: Mapping
    let diagnostics: Diagnostics
    let targets, changedTypes, warnings: [String]
    let refresh: Bool
}

struct SheetJoinResult {
    let text: String
    let review: SheetJoinReview
}

extension LocalIntakeModel {
    @discardableResult
    func reviewJoin(refresh: Bool) -> Task<Void, Never>? {
        guard let destination, !request.isLoading else { return nil }
        struct Mapping: Encodable {
            let key, otherKey, prefix: String
            let selection: IntakeSelection
        }
        do {
            joinResult = nil
            message = nil
            let mapping: String?
            if refresh {
                mapping = nil
            } else {
                guard let report, table == inspectedForm else { return nil }
                mapping = try CatalogJSON.encodeText(Mapping(key: join.key, otherKey: join.otherKey,
                    prefix: join.prefix, selection: choices(report)))
            }
            let engine = document.engine
            let job = engine.localInspector(path: path.path)
            return request.start(cancelPreparation: { job.cancel() }, prepare: { [access] in
                defer { withExtendedLifetime(access) {} }
                return try engine.reviewSheetJoin(layerId: destination, job: job, mappingJson: mapping)
            }, apply: { [self] text in
                joinResult = SheetJoinResult(text: text, review: try CatalogJSON.decode(SheetJoinReview.self, from: text))
            }, failure: { [self] error in message = tableErrorMessage(error) })
        } catch {
            message = tableErrorMessage(error)
            return nil
        }
    }

    @discardableResult
    func applyJoin() -> Task<Void, Never>? {
        guard canPublish, let destination, let result = joinResult, result.review.diagnostics.allowed,
              !request.isLoading else { return nil }
        message = nil
        let engine = document.engine
        let job = engine.localInspector(path: path.path)
        let report = result.text
        return request.start(cancelPreparation: { job.cancel() }, prepare: { [access] in
            defer { withExtendedLifetime(access) {} }
            return try engine.prepareSheetJoin(layerId: destination, job: job, reportJson: report)
        }, apply: { [self] prepared in
            guard canPublish else { return }
            let ok = document.performScopedEngineEdit("Join Spreadsheet", changesSchema: true,
                expectedHistory: owner, onError: { [self] in message = tableErrorMessage($0) }) { engine, admission in
                    try engine.applySheetJoinNative(admission: admission, job: prepared)
                    return true
                }
            if ok { joined = true; host?.dismiss(nil) }
        }, failure: { [self] error in message = tableErrorMessage(error) })
    }
}

struct JoinControls: View {
    @Bindable var model: LocalIntakeModel

    var body: some View {
        Divider()
        if let review = model.joinResult?.review {
            ScrollView {
                JoinDiagnostics(review: review)
                    .font(.callout).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
            }.frame(height: 148)
            Button("Back to Fields") { model.joinResult = nil }
        } else {
            HStack {
                Text("Join to selected layer").font(.headline)
                Spacer()
                Button("Refresh Saved Join…") { model.reviewJoin(refresh: true) }
            }
            HStack {
                TextField("Layer key", text: $model.join.key)
                Picker("File key", selection: $model.join.otherKey) {
                    Text("Choose…").tag("")
                    ForEach(model.report?.sheet?.columns.map(\.name) ?? [], id: \.self) { name in
                        Text(verbatim: name).tag(name)
                    }
                }
                TextField("Prefix", text: $model.join.prefix)
                Button("Review Join…") { model.reviewJoin(refresh: false) }
                    .disabled(!model.canImport ||
                              model.join.key.isEmpty || model.join.otherKey.isEmpty)
            }
        }
    }
}

struct JoinDiagnostics: View {
    let review: SheetJoinReview

    var body: some View {
        let d = review.diagnostics
        let selection = review.mapping.selection
        let sheet = selection.layers.first?.sheet
        VStack(alignment: .leading, spacing: 4) {
            Text("\(sheet?.worksheet ?? "Table") · \(sheet?.range ?? "whole range") · \(review.mapping.key) = \(review.mapping.otherKey)")
            Text("Source · \(selection.digest.prefix(12)) · \(sheet?.encoding ?? "workbook") · header \(sheet?.headerRow ?? 1)")
                .foregroundStyle(.secondary).help(selection.digest)
            let cardinality = d.duplicateSheet > 0 ? "ambiguous file keys" : d.duplicateLayer > 0 ? "many to one" : "one to one"
            Text("\(review.refresh ? "Replace" : "Add") \(review.targets.joined(separator: ", ")) · \(cardinality)")
            GroupBox {
                VStack(alignment: .leading, spacing: 6) {
                    HStack {
                        Text("\(d.matched) matched").fontWeight(.semibold)
                        Spacer()
                        Text("\(d.unconvertible) key conversion failures")
                    }
                    Divider()
                    Grid(alignment: .trailing, horizontalSpacing: 18, verticalSpacing: 4) {
                        GridRow {
                            Color.clear.frame(width: 1, height: 1)
                            Text("Unmatched")
                            Text("NULL keys")
                            Text("Duplicate groups")
                        }.foregroundStyle(.secondary)
                        GridRow {
                            Text("Layer").gridColumnAlignment(.leading)
                            Text("\(d.unmatchedLayer)")
                            Text("\(d.nullLayer)")
                            Text("\(d.duplicateLayer)")
                        }
                        GridRow {
                            Text("File")
                            Text("\(d.unmatchedSheet)")
                            Text("\(d.nullSheet)")
                            Text("\(d.duplicateSheet)").fontWeight(d.duplicateSheet > 0 ? .bold : .regular)
                        }
                    }.frame(maxWidth: .infinity, alignment: .leading)
                }.font(.callout).monospacedDigit().padding(3)
            }
            if review.refresh {
                Text("File keys · \(d.addedKeys) added, \(d.removedKeys) removed. Changed types · \(review.changedTypes.joined(separator: ", "))")
            }
            if !d.allowed {
                if d.duplicateSheet > 0 { Label("Resolve duplicate keys in the file, then inspect it again.", systemImage: "exclamationmark.triangle") }
                if d.unconvertible > 0 { Label("Choose compatible key types or correct the source values.", systemImage: "exclamationmark.triangle") }
                if d.editedRows > 0 { Label("Review \(d.editedRows) manually changed rows before refreshing.", systemImage: "exclamationmark.triangle") }
            }
            ForEach(review.warnings.indices, id: \.self) { i in Text(verbatim: review.warnings[i]) }
        }
    }
}
