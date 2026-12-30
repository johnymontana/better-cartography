// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

struct CatalogFirmsReport: Decodable, Sendable {
    static let provider = "firms"
    static let host = "firms.modaps.eosdis.nasa.gov"
    static let keyHint = "Remove the private URL. Find FIRMS in Catalog and enter the MAP_KEY only in Connections."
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

    static func validKey(_ text: String) -> Bool {
        text.utf8.count == 32 && text.wholeMatch(of: #/[a-z0-9]{32}/#) != nil
    }

    /// A FIRMS Area or Country URL can carry a MAP_KEY in the path.
    /// Reject it before a source draft or local query interpreter sees it.
    static func containsKeyPath(_ draft: String) -> Bool {
        guard draft.contains(where: { "/%:=".contains($0) }) else { return false }
        var text = draft
        for _ in 0..<2 where text.contains("%") {
            guard let decoded = text.removingPercentEncoding else { break }
            text = decoded
        }
        let lower = text.lowercased()
        return lower.range(of: #"\bmap[_-]key\s*[:=]|api/(area|country)/(csv|json|geojson|kml|shp)/[^/\s]"#,
                           options: .regularExpression) != nil
    }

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

    /// A device may reopen a snapshot with its clock set before retrieval.
    /// Ask the engine again at each remaining boundary, even in that case.
    var nextCheck: Int64? {
        if let retrievedAt, checkedAt < retrievedAt { return retrievedAt }
        if let expiresAt, checkedAt < expiresAt { return expiresAt }
        return nil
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
    @State private var clockRevision = 0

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
            if let report, report.datasetId == dataset {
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
        .onReceive(NotificationCenter.default.publisher(for: .NSSystemClockDidChange)) { _ in
            clockRevision &+= 1
        }
        .task(id: [dataset, layer ?? "", String(clockRevision)]) {
            report = nil
            failure = nil
            // Re-read the engine at the cutoff, including after sleep. No
            // provider call, polling loop or duplicate client freshness rule.
            do {
                while !Task.isCancelled {
                    let current = try CatalogFirmsReport.read(engine, dataset: dataset, layer: layer)
                    report = current
                    guard let end = current.nextCheck else { return }
                    try await Task.sleep(for: .seconds(max(0, Double(end) - Date.now.timeIntervalSince1970)))
                }
            } catch is CancellationError {
                return
            } catch {
                report = nil
                failure = CatalogText.message(error)
            }
        }
    }
}
