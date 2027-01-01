// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import SwiftUI

struct CatalogTerrainPreferences: Equatable, Sendable {
    var limitMiB = 32
    var zoom: UInt8?
    var bareEarth = false
    var requireKnownDatum = false
}

/// The revision invalidates a pending read. It is local to the view and the
/// engine returns its own authoritative revision in the comparison.
struct CatalogTerrainRequest: Encodable, Equatable, Sendable {
    var area: CatalogAreaKind
    var maxDownloadBytes: UInt64
    var zoom: UInt8?
    var bareEarth: Bool
    var requireKnownDatum: Bool
    var revision: UInt64
    private enum CodingKeys: String, CodingKey {
        case area, maxDownloadBytes, zoom, bareEarth, requireKnownDatum
    }

    init(area: CatalogAreaKind, preferences: CatalogTerrainPreferences, revision: UInt64) {
        self.area = area
        maxDownloadBytes = UInt64(clamping: preferences.limitMiB) * 1_048_576
        zoom = preferences.zoom
        bareEarth = preferences.bareEarth
        requireKnownDatum = preferences.requireKnownDatum
        self.revision = revision
    }

    func compare(using engine: Engine) throws -> CatalogTerrainOptions {
        let json = try engine.catalogTerrainOptions(requestJson: CatalogJSON.encodeText(self))
        return try CatalogJSON.decode(CatalogTerrainOptions.self, from: json)
    }
}

struct CatalogTerrainOptions: Decodable, Sendable {
    struct Choice: Decodable, Sendable {
        let datasetId: String
        let title: String
        let surface: String
        let verticalReference: String
        let spacing: String
        let zoom: UInt8?
        let tiles: UInt64
        let missingCells: UInt64
        let downloadBytes: CatalogEstimate
        let eligible: Bool
        let reasons: [String]
    }

    let frozenAtRevision: UInt64
    let maxDownloadBytes: UInt64
    let parts: [CatalogGeographicBounds]
    let choices: [Choice]
    let recommendedDatasetId: String?
    let notice: String

    static func includes(_ id: String) -> Bool {
        ["copernicus.glo-30", "copernicus.glo-90", "aws.terrain-tiles"].contains(id)
    }
}

@MainActor
struct CatalogTerrainReview: View {
    @Bindable var model: CatalogSearchModel
    @State private var comparison: CatalogTerrainOptions?
    @State private var loadedRequest: CatalogTerrainRequest?
    @State private var error: String?

    var body: some View {
        let request = model.terrainRequest
        GroupBox {
            VStack(alignment: .leading, spacing: 10) {
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 18) { controls }
                    VStack(alignment: .leading) { controls }
                }
                Toggle("Bare earth only", isOn: $model.terrainPreferences.bareEarth)
                Toggle("Require a known vertical reference", isOn: $model.terrainPreferences.requireKnownDatum)
                if let crossing = model.terrainCrossing {
                    Button("Review both sides of 180°") { model.chooseArea(crossing) }
                }
                if loadedRequest == request, let comparison {
                    ForEach(comparison.choices, id: \.datasetId) { choice in
                        Divider()
                        row(choice, options: comparison, request: request)
                    }
                    Text(comparison.notice).font(.caption).foregroundStyle(.secondary)
                    if let selected = model.terrainChoice, model.plan?.transfer?.maxDownloadBytes != nil {
                        Label("Reviewing \(selected.title) · \(model.terrainPreferences.limitMiB) MiB limit",
                              systemImage: "checkmark.circle")
                            .font(.callout.weight(.medium))
                    }
                } else if loadedRequest == request, let error {
                    Label(error, systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
                } else {
                    ProgressView("Checking local coverage…").controlSize(.small)
                }
            }
            .controlSize(.small)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(6)
        } label: { Label("Compare Elevation", systemImage: "mountain.2") }
        .task(id: request) {
            let engine = model.document.engine
            do {
                let result = try await Task.detached { try request.compare(using: engine) }.value
                guard !Task.isCancelled, request == model.terrainRequest else { return }
                comparison = result
                error = nil
            } catch {
                guard !Task.isCancelled, request == model.terrainRequest else { return }
                comparison = nil
                self.error = CatalogText.message(error)
            }
            loadedRequest = request
        }
    }

    @ViewBuilder private var controls: some View {
        Picker("Limit per Add", selection: $model.terrainPreferences.limitMiB) {
            ForEach([1, 4, 8, 16, 32, 64, 128, 256], id: \.self) { mib in
                Text("\(mib) MiB").tag(mib)
            }
        }.fixedSize()
        Picker("Terrarium zoom", selection: $model.terrainPreferences.zoom) {
            Text("Auto").tag(UInt8?.none)
            ForEach(0..<16, id: \.self) { zoom in Text("z\(zoom)").tag(Optional(UInt8(zoom))) }
        }.fixedSize()
    }

    @ViewBuilder private func row(_ choice: CatalogTerrainOptions.Choice, options: CatalogTerrainOptions,
                                  request: CatalogTerrainRequest) -> some View {
        let surface = choice.surface == "dsm" ? "Surface including trees and buildings" : "Mixed sources"
        let zoom = choice.zoom.map { " · z\($0)" } ?? ""
        VStack(alignment: .leading, spacing: 4) {
            Text(choice.title + zoom).font(.headline)
            Text("\(surface) · \(choice.verticalReference)").foregroundStyle(.secondary)
            Text(choice.spacing)
            HStack {
                let estimate = choice.downloadBytes.value.map { "≈ " + CatalogText.bytes($0) } ?? "Unknown size"
                Text("\(CatalogText.count(choice.tiles)) tiles · \(estimate)")
                    .help(choice.downloadBytes.reason ?? "Estimated download")
                Spacer()
                if choice.eligible {
                    ForEach(options.parts.indices, id: \.self) { part in
                        let label = options.parts.count == 1 ? "Review" : (part == 0 ? "To 180°" : "From −180°")
                        Button(label) {
                            model.reviewTerrain(options, request: request, datasetId: choice.datasetId, part: part)
                        }
                        .accessibilityLabel("Review \(choice.title) · \(label)")
                    }
                }
            }
            ForEach(choice.reasons, id: \.self) { reason in
                Label(reason, systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
            }
        }
        .font(.callout)
    }
}
