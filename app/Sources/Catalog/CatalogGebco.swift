// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI
import UniformTypeIdentifiers

/// The reviewed edition has two independent decisions. Each combination
/// selects a real catalog descriptor, never a change to an existing plan.
struct CatalogGebco: Equatable, Sendable {
    var subIce: Bool
    var includeTypes: Bool

    init?(id: String) {
        switch id {
        case "gebco.2026-surface", "gebco.2026-surface-tid": subIce = false
        case "gebco.2026-sub-ice", "gebco.2026-sub-ice-tid": subIce = true
        default: return nil
        }
        includeTypes = id.hasSuffix("-tid")
    }

    var id: String {
        "gebco.2026-" + (subIce ? "sub-ice" : "surface") + (includeTypes ? "-tid" : "")
    }

    static let solent = CatalogAreaKind.typedBounds(
        bounds: CatalogGeographicBounds(west: -1.8, south: 50.7, east: -1.2, north: 50.73333333333333))
}

extension CatalogAcquisitionPlan {
    // In the reviewed GEBCO edition, only the bundled window has zero
    // requests and zero download bytes. An unknown estimate never qualifies.
    var usesBundledSolent: Bool {
        providerId == "gebco" && release.id == "GEBCO_2026" && CatalogGebco(id: datasetId) != nil
            && !destination.canRevealArea && estimates.requests.value == 0 && estimates.downloadBytes.value == 0
    }
}

@MainActor
struct CatalogGebcoOptions: View {
    let model: CatalogSearchModel
    let choice: CatalogGebco
    let descriptor: CatalogDatasetDescriptor

    private func selection(_ key: WritableKeyPath<CatalogGebco, Bool>) -> Binding<Bool> {
        Binding(get: { choice[keyPath: key] }, set: { value in
            var next = choice
            next[keyPath: key] = value
            model.select(next.id)
        })
    }

    var body: some View {
        GroupBox {
            VStack(alignment: .leading, spacing: 8) {
                Picker("Edition", selection: selection(\.subIce)) {
                    Text("2026 · Ice surface").tag(false)
                    Text("2026 · Sub-ice").tag(true)
                }
                .pickerStyle(.segmented)
                Text(choice.subIce ? "Bed elevations beneath the Greenland and Antarctic ice sheets."
                                  : "Land and ocean elevations including ice surfaces.")
                    .font(.callout).foregroundStyle(.secondary)
                Toggle("Include source types", isOn: selection(\.includeTypes))
                Text("Keep whole 15 arc-second cells. Source types stay aligned in band 2. Elevation sign does not identify water.")
                    .font(.caption).fixedSize(horizontal: false, vertical: true)
                Button("Use Solent coast · Offline sample") {
                    model.clip = true
                    model.chooseArea(CatalogGebco.solent)
                }
                .controlSize(.small)
                if let plan = model.plan {
                    Text(plan.destination.sends).font(.callout)
                    if let grid = plan.estimates.features.reason {
                        Text(grid).font(.caption.monospacedDigit())
                    }
                }
                Text(descriptor.estimateBasis).font(.caption).foregroundStyle(.secondary)
                Label("Never use for navigation or safety at sea.", systemImage: "exclamationmark.triangle")
                    .font(.callout.weight(.medium))
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .fixedSize(horizontal: false, vertical: true)
            .padding(4)
        } label: { Label("GEBCO · Coastal terrain", systemImage: "water.waves") }
    }
}

struct GebcoEvidence: Decodable, Equatable, Sendable {
    struct SourceType: Decodable, Equatable, Sendable {
        let code: Int?
        let label, category: String
        let cells: UInt64
    }

    let matched: Bool
    let edition, variant: String?
    let cells, missingElevations: UInt64
    let sourceTypes: [SourceType]
    let interpretation, warning: String

    static func read(_ engine: Engine, layer: String) throws -> Self {
        try CatalogJSON.decode(Self.self, from: engine.catalogGebcoEvidence(layerId: layer))
    }

    // The engine rechecks the installed terms and embedded credit on export.
    // An elevation-only window can have a verified edition without a TID match.
    func canExportNumericGrid(redistribution: CatalogUseDecision?) -> Bool {
        edition != nil && (redistribution == .allowed || redistribution == .conditional)
    }
}

@MainActor
struct GebcoSourceSection: View {
    let engine: Engine
    let layerID: String
    let redistribution: CatalogUseDecision?
    @State private var evidence: GebcoEvidence?
    @State private var message: String?
    @State private var exporting = false

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if let evidence {
                if evidence.matched {
                    Text("Source types · \(CatalogText.count(evidence.cells)) cells").font(.subheadline.bold())
                    ForEach(Array(evidence.sourceTypes.enumerated()), id: \.offset) { _, row in
                        let code = row.code.map { "\($0) · " } ?? ""
                        LabeledContent("\(code)\(row.label) (\(row.category))", value: CatalogText.count(row.cells))
                            .font(.callout).monospacedDigit()
                    }
                }
                Text(evidence.interpretation).font(.caption)
                Text(evidence.warning).font(.caption.weight(.medium))
                Button("Export Numeric GeoTIFF…") { exportGrid() }
                    .controlSize(.small)
                    .disabled(exporting || !evidence.canExportNumericGrid(redistribution: redistribution))
            } else if message == nil {
                ProgressView().controlSize(.small)
            }
            if let message { Text(message).font(.caption).textSelection(.enabled) }
        }
        .task(id: layerID) {
            do {
                let result = try await Task.detached(priority: .utility) { [engine, layerID] in
                    try GebcoEvidence.read(engine, layer: layerID)
                }.value
                if !Task.isCancelled { evidence = result }
            } catch {
                if !Task.isCancelled { message = CatalogText.message(error) }
            }
        }
    }

    private func exportGrid() {
        let panel = NSSavePanel()
        panel.allowedContentTypes = [.tiff]
        panel.nameFieldStringValue = "GEBCO_2026.tif"
        panel.message = "Choose a new file for the original numeric cells and any included source types."
        guard panel.runModal() == .OK, let url = panel.url else { return }
        exporting = true
        message = nil
        Task {
            defer { exporting = false }
            do {
                try await Task.detached(priority: .userInitiated) { [engine, layerID] in
                    try engine.catalogExportGebco(layerId: layerID, path: url.path)
                }.value
                message = "Saved \(url.lastPathComponent)"
            } catch { message = CatalogText.message(error) }
        }
    }
}
