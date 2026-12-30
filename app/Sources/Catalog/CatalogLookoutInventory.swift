// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// The same pinned candidate rows and parser receipt used when this catalog
/// dataset is acquired. The descriptor also exposes its source and licence.
struct CatalogLookoutInventory: Decodable, Sendable {
    static let datasetID = "gnis.montana-lookout-sites"

    struct Record: Decodable, Identifiable, Sendable {
        let siteId, sourceKey, name, county, featureClass: String
        let latitude, longitude: Double
        let sourceRow: Int
        let recordUrl: String
        let historicalName: Bool
        let structureStatus, operationalStatus: String?
        let observerHeightM: Double?
        let raw: [String: String]
        var id: String { siteId }
    }

    struct Diagnostic: Decodable, Sendable {
        let code, message: String
        let sourceRows: [Int]
        let sourceKeys: [String]
    }

    let release, sourceSha256, extractSha256, selection, crs: String
    let retrievedAtUtc: String?
    let acquiredAtUnixS: Double?
    let parserVersion: Int
    let sourceRows, selectedRows, acceptedRows, rejectedRows: Int
    let records: [Record]
    let diagnostics: [Diagnostic]
    let limitations: [String]

    static func read(_ engine: Engine, layerID: String? = nil) throws -> Self {
        let json = try layerID.map { try engine.catalogLayerLookoutInventory(layerId: $0) } ?? engine.catalogLookoutInventory()
        let data = Data(json.utf8)
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try decoder.decode(Self.self, from: data)
    }
}

@MainActor
struct CatalogLookoutInventorySection: View {
    let engine: Engine
    var layerID: String? = nil
    @State private var inventory: CatalogLookoutInventory?
    @State private var failure: String?
    var onEdit: () -> Void = {}
    @FocusState private var editing: Bool
    @State private var filter = ""

    var body: some View {
        GroupBox("Lookout site candidates") {
            VStack(alignment: .leading, spacing: 8) {
                if let report = inventory {
                    Text("\(report.acceptedRows) accepted · \(report.rejectedRows) rejected")
                        .font(.headline)
                    Text("\(report.selectedRows) selected from \(report.sourceRows) records in GNIS release \(report.release).")
                    if layerID != nil { Text("The source receipt includes all statewide candidates, including those outside an acquisition clip.").font(.callout) }
                    LabeledContent("Inventory release", value: report.release)
                    LabeledContent("Reader", value: report.parserVersion.formatted())
                    Text(report.selection)
                    ForEach(report.limitations, id: \.self) { Text($0).foregroundStyle(.secondary) }
                    DisclosureGroup("Inspect source records (\(report.records.count))") {
                        TextField("Filter by site, county, or source key", text: $filter)
                            .focused($editing)
                            .onChange(of: editing) { if editing { onEdit() } }
                        let rows = report.records.filter { row in
                            filter.isEmpty || [row.name, row.county, row.sourceKey].contains { $0.localizedCaseInsensitiveContains(filter) }
                        }
                        if rows.isEmpty { Text("No matching site candidates.") }
                        ForEach(rows) { record in
                            DisclosureGroup("\(record.name) · \(record.county) · \(record.sourceKey)") {
                                VStack(alignment: .leading, spacing: 4) {
                                    Text("\(record.latitude.formatted(.number.precision(.fractionLength(6)))), \(record.longitude.formatted(.number.precision(.fractionLength(6)))) (\(report.crs))")
                                    Text("Source class \(record.featureClass) · Row \(record.sourceRow) · Candidate \(record.siteId)")
                                    if record.historicalName { Text("GNIS marks the name as historical. Operating dates were not supplied.") }
                                    Text("Structure status · " + (record.structureStatus ?? "Unknown"))
                                    Text("Operational status · " + (record.operationalStatus ?? "Unknown"))
                                    Text("Observer height · " + (record.observerHeightM.map { "\($0.formatted()) m" } ?? "Unknown"))
                                    if let url = URL(string: record.recordUrl), url.scheme == "https" {
                                        Link("Open source record", destination: url)
                                    }
                                    DisclosureGroup("Original fields") {
                                        ForEach(record.raw.keys.sorted(), id: \.self) { key in
                                            let rawValue = record.raw[key] ?? ""
                                            Text("\(key) · \(rawValue.isEmpty ? "—" : rawValue)")
                                        }
                                    }
                                }.frame(maxWidth: .infinity, alignment: .leading)
                            }
                        }
                    }
                    DisclosureGroup("Diagnostics (\(report.diagnostics.count))") {
                        if report.diagnostics.isEmpty { Text("No parser diagnostics.") }
                        ForEach(Array(report.diagnostics.enumerated()), id: \.offset) { _, diagnostic in
                            Text("\(diagnostic.code) · \(diagnostic.message)")
                            if !diagnostic.sourceRows.isEmpty {
                                Text("Source rows " + diagnostic.sourceRows.map(String.init).joined(separator: ", "))
                                    .font(.caption)
                            }
                        }
                    }
                    DisclosureGroup("Parser and source fingerprints") {
                        if let pinned = report.retrievedAtUtc { LabeledContent("Pinned source retrieved (UTC)", value: pinned) }
                        if let acquired = report.acquiredAtUnixS {
                            LabeledContent("Layer acquired", value: Date(timeIntervalSince1970: acquired).formatted(date: .abbreviated, time: .standard))
                        }
                        LabeledContent("Parser", value: String(report.parserVersion))
                        LabeledContent("Source SHA-256", value: report.sourceSha256)
                        LabeledContent("Selected rows SHA-256", value: report.extractSha256)
                    }
                } else if let failure {
                    Text("The pinned inventory could not be inspected. \(failure)").foregroundStyle(.red)
                } else {
                    ProgressView("Reading pinned inventory…").controlSize(.small)
                }
            }.frame(maxWidth: .infinity, alignment: .leading)
        }
        .task(id: layerID) {
            inventory = nil
            failure = nil
            filter = ""
            do {
                let engine = engine, source = layerID
                let report = try await Task.detached { try CatalogLookoutInventory.read(engine, layerID: source) }.value
                try Task.checkCancellation()
                inventory = report
            } catch is CancellationError {
                return
            } catch {
                if !Task.isCancelled { failure = error.localizedDescription }
            }
        }
    }
}
