// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

struct CatalogFirmsReport: Decodable, Sendable {
    static let day = "firms.viirs-noaa20-1d"
    static let threeDays = "firms.viirs-noaa20-3d"
    let datasetId: String
    let days: Int
    let checkedAt: Int64
    let freshness: String
    let observationStart: Int64?
    let observationEnd: Int64?
    let retrievedAt: Int64?
    let expiresAt: Int64?
    let count: Int?
    let warning: String
    let request: String
    let citation: String

    static func date(_ timestamp: Int64) -> String {
        Date(timeIntervalSince1970: Double(timestamp)).ISO8601Format()
    }

    static func read(_ engine: Engine, dataset: String, layer: String?) throws -> Self {
        try CatalogJSON.decode(Self.self, from: engine.catalogFirms(datasetId: dataset, layerId: layer))
    }

    var status: String {
        switch freshness {
        case "expired": "Stale snapshot · review a new Add before export"
        case "fresh": "Within the retrieval window"
        case "not_retrieved": "No observations retrieved"
        default: "Check the computer clock before export"
        }
    }
}

/// Both choices are distinct dataset IDs, so changing the window produces
/// a different reviewed plan. The inspector rechecks only the stored receipt.
struct CatalogFirmsSection: View {
    let engine: Engine
    let dataset: String
    var layer: String?
    var select: ((String) -> Void)?
    @State private var report: CatalogFirmsReport?
    @State private var failure: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Label("FIRMS thermal points", systemImage: "flame")
                .font(.headline).accessibilityAddTraits(.isHeader)
            if let select {
                Picker("Time window", selection: Binding(get: { dataset }, set: select)) {
                    Text("Today (UTC)").tag(CatalogFirmsReport.day)
                    Text("3 days (UTC)").tag(CatalogFirmsReport.threeDays)
                }.pickerStyle(.segmented)
                Text("Choose a rectangle up to 2° by 2°. Add sends its bounds and MAP_KEY in the protected HTTPS path. No background refresh.")
            }
            if let report {
                Text(report.warning).fontWeight(.semibold)
                Text(report.status).foregroundStyle(report.freshness == "expired" ? Color.red : Color.primary)
                if let first = report.observationStart, let last = report.observationEnd,
                   let received = report.retrievedAt, let expires = report.expiresAt {
                    LabeledContent("First observed", value: CatalogFirmsReport.date(first))
                    LabeledContent("Last observed", value: CatalogFirmsReport.date(last))
                    LabeledContent("Retrieved", value: CatalogFirmsReport.date(received))
                    LabeledContent("Expires", value: CatalogFirmsReport.date(expires))
                    Text(report.citation).textSelection(.enabled)
                }
                Text(report.request).foregroundStyle(.secondary)
            }
            if let failure { Text(failure).foregroundStyle(.red) }
        }
        .font(.callout)
        .fixedSize(horizontal: false, vertical: true)
        .task(id: [dataset, layer ?? ""]) {
            report = nil
            failure = nil
            // Re-read the engine at the cutoff, including after sleep. No
            // provider call, polling loop or duplicate client freshness rule.
            do {
                let first = try CatalogFirmsReport.read(engine, dataset: dataset, layer: layer)
                report = first
                guard first.freshness == "fresh", let end = first.expiresAt else { return }
                try await Task.sleep(for: .seconds(max(0, Double(end) - Date.now.timeIntervalSince1970)))
                try Task.checkCancellation()
                report = try CatalogFirmsReport.read(engine, dataset: dataset, layer: layer)
            } catch is CancellationError {
                return
            } catch {
                failure = CatalogText.message(error)
            }
        }
    }
}
