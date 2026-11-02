// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

struct IntakeSourceReport: Decodable {
    struct Member: Decodable { let path, sha256: String; let bytes: UInt64 }
    struct Dataset: Decodable { let member, driver, format: String; let diagnostics: [String]; let tables: [Table]; let raster: Raster? }
    struct Table: Decodable { let name: String; let featureCount: UInt64?; let fields: [Field]; let geometries: [Geometry]; let encoding: String?; let warnings: [String] }
    struct Field: Decodable { let name, dataType: String; let nullable, primaryIdentifier: Bool; let declaredWidth, declaredPrecision: Int }
    struct Geometry: Decodable { let name, family: String; let hasZ, hasM: Bool; let crs: CRS? }
    struct CRS: Decodable { let authority: String?; let wkt: String; let horizontalUnit: String?; var label: String { authority ?? wkt } }
    struct Raster: Decodable { let size: [UInt64]; let bands: [Band]; let transform: [Double]?; let crs: CRS?; let layout: String? }
    struct Band: Decodable { let number: Int; let dataType, unit, colorInterpretation: String; let noData: String?; let scale, offset: Double? }
    let container: Member
    let members: [Member]
    let datasets: [Dataset]
    let snapshotSha256: String
}

struct TableRangeDraft: Equatable {
    var worksheet = false
    var customDelimited = false
    var range = ""
    var header = "1"
    var delimiter = "comma"
    var encoding = "utf8"
    var isExplicit: Bool { worksheet || customDelimited }

    func policy() throws -> [String: Any] {
        let text = header.trimmingCharacters(in: .whitespacesAndNewlines)
        var value: [String: Any] = [:]
        if !text.isEmpty {
            guard let number = UInt32(text), number > 0 else { throw IntakeUIError("Enter a positive header row or leave the field blank for generated column names.") }
            value["header_row"] = number
        }
        if worksheet {
            value["kind"] = "worksheet"
            let rectangle = range.trimmingCharacters(in: .whitespacesAndNewlines)
            if !rectangle.isEmpty { value["range"] = rectangle }
        } else {
            value["kind"] = "delimited"; value["delimiter"] = delimiter; value["encoding"] = encoding
        }
        return value
    }
}

struct TableRangePreview: Decodable {
    struct Row: Decodable { let sourceRow: UInt32; let values: [String?] }
    struct Column: Decodable { let empty, cachedFormulas, missingFormulaValues, errors, dates: UInt32; let firstUnsavedRow: UInt32? }
    let table: IntakeSourceReport.Table
    let sample: [Row]
    let columns: [Column]
    let skippedEmptyRows: UInt32
}

struct IntakeOutputDraft: Identifiable {
    enum FieldPolicy: String, CaseIterable { case preserve = "Preserve", text = "Convert to text", omit = "Omit" }
    enum Mapping: String, CaseIterable { case declared = "Source geometry", xy = "X and Y columns", attributes = "Attribute table" }
    let id = UUID()
    let member, driver: String
    var name: String
    var selected = false
    var table: IntakeSourceReport.Table?
    let originalTable: IntakeSourceReport.Table?
    let isDelimited: Bool
    var rangeSettings = TableRangeDraft()
    var reviewedSettings: TableRangeDraft?
    var rangePreview: TableRangePreview?
    let raster: IntakeSourceReport.Raster?
    var mapping: Mapping = .declared
    var assignedCRS = ""
    var x = "", y = ""
    var fields: [FieldPolicy]
    var bandList: String
    var numericBands = false
    var needsCRS: Bool {
        if let raster { return raster.crs == nil }
        return mapping == .xy || (mapping == .declared && table?.geometries.contains { $0.crs == nil } == true)
    }
    init(dataset: IntakeSourceReport.Dataset, table: IntakeSourceReport.Table?) {
        member = dataset.member
        driver = dataset.driver
        self.table = table
        originalTable = table
        isDelimited = dataset.format == "csv" || dataset.format == "tsv"
        rangeSettings.worksheet = dataset.format == "xlsx"
        rangeSettings.customDelimited = isDelimited && table?.fields.isEmpty == true
        rangeSettings.delimiter = dataset.format == "tsv" ? "tab" : "comma"
        raster = table == nil ? dataset.raster : nil
        name = table?.name ?? URL(fileURLWithPath: dataset.member).deletingPathExtension().lastPathComponent
        fields = (table?.fields ?? []).map { _ in .preserve }
        bandList = dataset.raster?.bands.map { String($0.number) }.joined(separator: ", ") ?? ""
    }
    mutating func display(_ value: IntakeSourceReport.Table?) {
        let policies = Dictionary(uniqueKeysWithValues: zip(table?.fields.map(\.name) ?? [], fields).map { ($0.0, $0.1) })
        table = value
        fields = value?.fields.map { policies[$0.name] ?? .preserve } ?? []
    }
    mutating func resetRange() {
        rangePreview = nil; reviewedSettings = nil; display(originalTable)
    }
    func parameters() throws -> [String: Any] {
        var options: [String: Any] = ["member": member]
        if needsCRS {
            guard !assignedCRS.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { throw IntakeUIError("Choose a source CRS for \(name).") }
            options["missing_crs"] = assignedCRS
        }
        if let table {
            if rangeSettings.isExplicit {
                guard reviewedSettings == rangeSettings else { throw IntakeUIError("Preview the selected range and reading options for \(name) before preparing it.") }
                options["read_policy"] = try rangeSettings.policy()
            }
            options["layer"] = table.name
            options["fields"] = zip(table.fields, fields).compactMap { field, policy -> [String: String]? in
                guard policy != .omit else { return nil }
                return ["name": field.name, "policy": policy == .text ? "text" : "preserve"]
            }
            switch mapping {
            case .attributes: options["geometry"] = ["type": "attribute_table"]
            case .declared: options["geometry"] = ["type": "declared"]
            case .xy: options["geometry"] = ["type": "xy", "x": x, "y": y]
            }
            return ["kind": "table", "name": name, "selection": options]
        }
        let bands = try bandList.split(separator: ",", omittingEmptySubsequences: false).map {
            guard let n = Int($0.trimmingCharacters(in: .whitespacesAndNewlines)) else { throw IntakeUIError("Enter whole source band numbers separated by commas.") }
            return n
        }
        options["bands"] = bands
        options["display"] = numericBands ? "numeric_bands" : "preserve"
        return ["kind": "raster", "name": name, "selection": options]
    }
}

struct IntakeUIError: LocalizedError {
    let errorDescription: String?
    init(_ text: String) { errorDescription = text }
}

@MainActor @Observable
final class LocalIntakeModel {
    let document: MapDocument
    let owner: DocumentLifecycleControl
    let revision: UInt64
    @ObservationIgnored weak var host: NSViewController?
    var input: URL?
    var scratch: URL?
    var name = ""
    var report: IntakeSourceReport?
    var drafts: [IntakeOutputDraft] = []
    var status = "Choose a local source to inspect its layers and bands."
    var reviewText: [String] = []
    var availableFormats: [String] = []
    var records: [String] = []
    var matrixVersion = ""
    var working = false
    var canApply: Bool { prepared != nil && !working }
    private var epoch = UUID()
    private var digest: String?
    private var jobID: String?
    private var control: TerrainOperationControl?
    private var inspected: InspectedLocalData?
    private var prepared: PreparedLocalData?

    init(document: MapDocument, input: URL? = nil) {
        self.document = document
        self.input = input
        owner = document.engine.documentLifecycleControl()
        revision = document.engine.revision()
        name = input?.deletingPathExtension().lastPathComponent ?? ""
        do {
            let source = try document.engine.localIntakeMatrix()
            let matrix = try JSONDecoder().decode(IntakeCapabilities.self, from: Data(source.utf8))
            matrixVersion = "Local intake v\(matrix.version) · GDAL \(matrix.gdal_version)"
            availableFormats = ["Up to \(matrix.limits.members) source members, \(matrix.limits.member_bytes) bytes per member and \(matrix.limits.total_bytes) bytes expanded per collection."]
            availableFormats += matrix.adapters.map { "\($0.driver) · \($0.format) · \($0.available ? "installed" : "unavailable in this build")" }
            availableFormats += matrix.specialized.map { "\($0.format) · \($0.driver) \($0.driver_installed ? "installed" : "unavailable") · specialized intake \($0.qualified ? "qualified" : "unqualified") (\($0.requirement))" }
            let saved = try document.engine.localIntakeRecords()
            records = try JSONDecoder().decode([IntakeReview.Declaration].self, from: Data(saved.utf8)).map {
                "\($0.name) · \($0.container.path) · SHA-256 \($0.container.sha256) · " + $0.outputs.map(\.name).joined(separator: ", ")
            }
        } catch { status = tableErrorMessage(error) }
    }

    func choose(scratchDirectory: Bool) {
        let panel = NSOpenPanel()
        panel.title = scratchDirectory ? "Choose Working Folder" : "Choose Local Dataset"
        panel.canChooseFiles = !scratchDirectory
        panel.canChooseDirectories = scratchDirectory
        guard panel.runModal() == .OK, let url = panel.url else { return }
        stop()
        if scratchDirectory { scratch = url } else { input = url; name = url.deletingPathExtension().lastPathComponent }
        status = "Ready to inspect."
    }
    func stop() {
        epoch = UUID()
        if let jobID { _ = try? document.engine.cancelJob(jobId: jobID) }
        control?.cancel()
        try? inspected?.discard()
        try? prepared?.discard()
        jobID = nil; control = nil; inspected = nil; prepared = nil; digest = nil
        working = false; report = nil; drafts.removeAll(); reviewText.removeAll()
        status = "Stopped. Nothing was added to the document."
    }
    @discardableResult func inspect() -> Task<Void, Never>? {
        guard let input, !working else { return nil }
        stop()
        let current = epoch
        do {
            let control = try TerrainOperationControl()
            self.control = control
            let operation = try document.engine.beginLocalIntake(path: input.path, scratchDirectory: scratch?.path,
                operationId: UUID().uuidString, expectedRevision: revision, control: control)
            working = true; status = "Freezing source and sidecars…"; jobID = operation.jobId()
            observeProgress(current)
            return Task {
                do {
                    let result = try await Task.detached(priority: .utility) { try operation.inspect() }.value
                    guard epoch == current else { try? result.discard(); return }
                    let decoder = JSONDecoder(); decoder.keyDecodingStrategy = .convertFromSnakeCase
                    let source = try decoder.decode(IntakeSourceReport.self, from: Data(result.reportJson().utf8))
                    report = source; inspected = result
                    drafts = source.datasets.flatMap { dataset in
                        dataset.tables.map { IntakeOutputDraft(dataset: dataset, table: $0) } +
                            (dataset.raster == nil ? [] : [IntakeOutputDraft(dataset: dataset, table: nil)])
                    }
                    if drafts.count == 1 { drafts[0].selected = true }
                    working = false; status = "Source inspection complete. Choose the outputs to prepare."
                } catch { failed(error, current) }
            }
        } catch { failed(error, current); return nil }
    }
    @discardableResult func previewRange(_ id: UUID) -> Task<Void, Never>? {
        guard let inspected, let report, !working, let draft = drafts.first(where: { $0.id == id }), let table = draft.table else { return nil }
        let current = epoch
        do {
            let request: [String: Any] = ["member": draft.member, "layer": table.name, "expected_snapshot_sha256": report.snapshotSha256, "policy": try draft.rangeSettings.policy()]
            let json = String(decoding: try JSONSerialization.data(withJSONObject: request), as: UTF8.self)
            working = true; status = "Reading stored values…"
            return Task {
                do {
                    let response = try await Task.detached(priority: .utility) { try inspected.previewRange(requestJson: json) }.value
                    guard current == epoch, let i = drafts.firstIndex(where: { $0.id == id }) else { return }
                    guard drafts[i].rangeSettings == draft.rangeSettings else {
                        working = false
                        status = "Reading options changed. Preview the current selection."
                        return
                    }
                    let decoder = JSONDecoder(); decoder.keyDecodingStrategy = .convertFromSnakeCase
                    let preview = try decoder.decode(TableRangePreview.self, from: Data(response.utf8))
                    drafts[i].display(preview.table)
                    drafts[i].rangePreview = preview
                    drafts[i].reviewedSettings = draft.rangeSettings
                    working = false; status = "Preview ready. Review the sample and choose fields to import."
                } catch {
                    guard current == epoch else { return }
                    working = false; status = tableErrorMessage(error)
                }
            }
        } catch { status = tableErrorMessage(error); return nil }
    }
    @discardableResult func prepare() -> Task<Void, Never>? {
        guard let inspected, let report, !working else { return nil }
        let current = epoch
        do {
            let choices: [String: Any] = ["name": name, "expected_snapshot_sha256": report.snapshotSha256,
                                            "outputs": try drafts.filter(\.selected).map { try $0.parameters() }]
            let json = String(decoding: try JSONSerialization.data(withJSONObject: choices), as: UTF8.self)
            self.inspected = nil; working = true; status = "Preparing selected outputs…"; observeProgress(current)
            return Task {
                do {
                    let result = try await Task.detached(priority: .utility) { try inspected.prepare(selectionJson: json) }.value
                    guard epoch == current else { try? result.discard(); return }
                    let review = try JSONDecoder().decode(IntakeReview.self, from: Data(result.reviewJson().utf8))
                    prepared = result; digest = review.digest
                    reviewText = review.declaration.outputs.map { output in
                        if let rows = output.storage.rows { return "\(output.name) · \(rows) records · \(output.storage.spatial == nil ? "attribute table" : "map layer")" }
                        return "\(output.name) · raster bands \(output.storage.source_bands?.map(String.init).joined(separator: ", ") ?? "")"
                    }
                    working = false; status = "Prepared privately. Review the outputs before adding them."
                } catch { failed(error, current) }
            }
        } catch { status = tableErrorMessage(error); return nil }
    }
    func add() {
        guard let prepared, let digest, !working else { return }
        do {
            guard !document.isLocked else { throw IntakeUIError("Unlock this document before adding local data.") }
            let admission = try document.beginNativeEngineEdit(in: owner)
            defer { admission.finish() }
            try document.engine.setTerrainWritable(writable: !document.isLocked)
            _ = try document.engine.commitLocalIntakeNative(admission: admission, prepared: prepared, digest: digest)
            self.prepared = nil; control = nil; jobID = nil
            document.registerEngineUndo(actionName: "Import \(name)"); document.changed()
            host?.dismiss(nil)
        } catch { failed(error, epoch) }
    }
    private func failed(_ error: Error, _ attempted: UUID) {
        guard epoch == attempted else { return }
        stop(); status = tableErrorMessage(error)
    }
    private func observeProgress(_ current: UUID) {
        guard let jobID else { return }
        Task {
            while current == epoch && working {
                if let p = document.engine.jobRecord(jobId: jobID)?.progress {
                    status = p.total.map { "\(p.stage) · \(p.done) of \($0)" } ?? p.stage
                }
                try? await Task.sleep(for: .milliseconds(250))
            }
        }
    }
}

private struct IntakeReview: Decodable {
    struct Declaration: Decodable { let name: String; let container: IntakeSourceReport.Member; let outputs: [Output] }
    struct Output: Decodable { let name: String; let storage: Storage }
    struct Storage: Decodable { let rows: UInt64?; let spatial: Spatial?; let source_bands: [Int]? }
    struct Spatial: Decodable { let column: String }
    let digest: String
    let declaration: Declaration
}

private struct IntakeCapabilities: Decodable {
    struct Adapter: Decodable { let driver, format: String; let available: Bool }
    struct Specialized: Decodable { let driver, format, requirement: String; let driver_installed, qualified: Bool }
    let version: Int
    let gdal_version: String
    struct Limits: Decodable { let members, member_bytes, total_bytes: UInt64 }
    let limits: Limits
    let adapters: [Adapter]
    let specialized: [Specialized]
}
