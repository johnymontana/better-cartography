// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

/// The Source section of the layer inspector (#57, CAT-06; board 06
/// `design/native-v0.2/boards/06-imported-layers.jpg`, `--demo imported`):
/// the read-only record of where a catalog layer's data came from, as
/// `Engine.layerSource(layerId:)` reports it. The engine composes every
/// value, the attribution included; this view only lays it out. Nothing is
/// shown for an unrelated layer. Tile sources show their local availability,
/// and a record this build cannot read is shown as an error.
struct LayerSourceSection: View {
    let document: MapDocument
    var selectedLayerID: String?

    @State private var loaded: Loaded?
    @State private var copied = false
    /// The source record the refresh sheet (#360) is open for.
    @State private var refreshing: CatalogLayerSourceReport?

    /// What was read for one layer at one refresh generation.
    private struct Loaded: Equatable {
        var key: String
        var report: CatalogLayerSourceReport?
        var tile: CatalogLayerOfflineReadiness?
        var error: String?
    }

    private var key: String? {
        guard let id = selectedLayerID ?? document.state.selectedLayerID,
              document.state.layers.contains(where: { $0.id == id }) else { return nil }
        return "\(id)#\(document.state.refreshGeneration)"
    }

    var body: some View {
        Group {
            if let loaded, loaded.key == key {
                if let report = loaded.report {
                    section(report)
                } else if let tile = loaded.tile, let source = tile.tileSource {
                    VStack(alignment: .leading, spacing: 6) {
                        Divider()
                        Text("\(source) · Display tiles").font(.headline)
                        LabeledContent("Offline", value: LayerOfflineText.offline(tile))
                            .font(.callout).textSelection(.enabled)
                        if !tile.linkedFiles.isEmpty {
                            Text("Keep the linked archive available. Its bounds may include gaps.")
                                .font(.caption).foregroundStyle(.secondary)
                        }
                    }
                    .padding(12)
                } else if let error = loaded.error {
                    VStack(alignment: .leading, spacing: 6) {
                        Divider()
                        Text("Source").font(.headline)
                        Label(error, systemImage: "exclamationmark.triangle")
                            .font(.callout).foregroundStyle(.secondary).textSelection(.enabled)
                    }
                    .padding(12)
                }
            }
        }
        .task(id: key) { await load() }
    }

    private func load() async {
        copied = false
        guard let key, let id = key.split(separator: "#").first.map(String.init) else {
            loaded = nil
            return
        }
        do {
            let report = try document.engine.layerSource(layerId: id)
                .map { try CatalogJSON.decode(CatalogLayerSourceReport.self, from: $0) }
            var tile: CatalogLayerOfflineReadiness?
            if report == nil, let layer = document.state.layers.first(where: { $0.id == id }),
               layer.kind == "vector" || layer.kind == "raster" {
                // A local PMTiles subset has no catalog receipt. Keep its
                // bounded header and index reads off the main actor.
                let engine = document.engine
                let json = try await Task.detached(priority: .utility) {
                    try engine.catalogOfflineReadiness(layerId: id)
                }.value
                tile = try CatalogJSON.decode(CatalogOfflineReport.self, from: json).layers.first
            }
            guard !Task.isCancelled, self.key == key else { return }
            loaded = Loaded(key: key, report: report, tile: tile)
        } catch {
            guard !Task.isCancelled, self.key == key else { return }
            loaded = Loaded(key: key, error: CatalogText.message(error))
        }
    }

    private func section(_ report: CatalogLayerSourceReport) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Divider()
            Text("Source").font(.headline)
                .accessibilityAddTraits(.isHeader)
            if report.snapshot.providerId == CatalogFirmsReport.provider {
                CatalogFirmsSection(engine: document.engine, dataset: report.snapshot.datasetId, layer: report.layerId)
                    .id(report.snapshot.planId)
            }
            if report.snapshot.datasetId == CatalogSeamlessTile.dataset {
                CatalogFootprintInspector(assets: report.snapshot.resolvedAssets)
                    .id(report.snapshot.planId)
            }
            ForEach(Array(LayerSourceText.rows(report).enumerated()), id: \.offset) { _, row in
                LabeledContent(row.0) {
                    Text(row.1).multilineTextAlignment(.trailing).textSelection(.enabled)
                }
                .font(.callout)
            }
            HStack {
                Spacer()
                // #360, board 16: preview a refresh of this snapshot.
                if report.snapshot.providerId != CatalogFirmsReport.provider {
                    Button("Preview Refresh…") { refreshing = report }
                        .controlSize(.small)
                        .disabled(document.isLocked)
                        .help("Inspect saved versions and review what Compare Versions will send")
                }
                let text = LayerSourceText.copyText(report)
                Button(copied ? "Copied" : "Copy Attribution") {
                    guard let text else { return }
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(text, forType: .string)
                    copied = true
                }
                .controlSize(.small)
                .disabled(text == nil)
                .help(text == nil ? "No attribution given by the descriptor" : "Copy “\(text ?? "")”")
            }
            if report.snapshot.providerId == "gebco" {
                GebcoSourceSection(engine: document.engine, layerID: report.layerId,
                                   redistribution: report.rights?.redistribution).id(key)
            }
            LayerOfflineSection(document: document, layerID: report.layerId, hasSubset: report.snapshot.overture != nil)
        }
        .padding(12)
        .sheet(item: $refreshing) { report in
            LayerRefreshSheet(document: document, report: report)
        }
    }
}

extension CatalogLayerSourceReport: Identifiable {
    var id: String { layerId }
}

/// The Source section's text, from the engine's report: pure, so tests
/// check it without a view.
enum LayerSourceText {
    /// The labelled rows, in board 06's order.
    static func rows(_ report: CatalogLayerSourceReport) -> [(String, String)] {
        let s = report.snapshot
        var rows: [(String, String)] = [
            ("Provider", report.providerName ?? s.providerId),
            ("Dataset", s.datasetId),
            ("Release", CatalogText.release(s.release)),
            // #778: what was asked for (Map extent, Route corridor · 500 m …).
            ("Requested", LayerSourceText.requested(s.requestedArea)),
            ("Requested area", CatalogText.area(s.requestedArea)),
            ("Delivered", delivered(s)),
        ]
        if (s.providerId == "osm" || s.providerId == "osm-local"), let detail = s.deliveredDetail {
            rows.append(("Before area filtering", detail))
        }
        for tile in s.resolvedAssets.compactMap({ $0.item?.survey }) {
            let footprint = tile.footprint
            rows.append(("Survey", "\(footprint.projectId) · UTM \(footprint.utmZone)N · x\(footprint.x)y\(footprint.y)"))
            rows.append(("Reported period", "\(tile.acquiredFrom) – \(tile.acquiredThrough). \(tile.timeBasis)"))
        }
        if let review = report.releaseReview {
            rows.append(("Edition review", review.message))
            rows.append(("Checked", CatalogText.date(review.checkedOn)))
        }
        if let delivery = s.ogcImagery {
            let plan = delivery.plan
            rows.append(("Display", "\(plan.kind.uppercased()) \(plan.version) · \(plan.layer)"))
            rows.append(("Style", plan.style.isEmpty ? "Service default" : plan.style))
            if let time = plan.time { rows.append(("Time", time)) }
            if let elevation = plan.elevation { rows.append(("Elevation", elevation)) }
            rows += CatalogImageryText.lines(plan)
            if !delivery.missingTiles.isEmpty {
                rows.append(("Missing", "\(delivery.missingTiles.count) tiles or chunks"))
            }
        }
        if let subset = s.overture {
            rows.append(("Fields", subset.options.fields.joined(separator: ", ")))
            rows.append(("Local SHA-256", subset.localSha256))
            rows.append(("Publisher digest", "Unavailable for the selected ranges"))
        }
        if let bounds = s.deliveredArea, s.ogcImagery?.plan.storage.mode != "live" {
            let partial = s.ogcImagery?.missingTiles.isEmpty == false
            rows.append((partial ? "Partial extent" : "Delivered area", CatalogText.bounds(bounds)))
        }
        rows += [
            ("Licence", CatalogText.licence(s.licence)),
            ("Attribution", report.attributionText ?? "None given"),
            ("Retrieved", CatalogText.date(s.retrievedOn)),
        ]
        if let rights = report.rights {
            rows += rights.rows
            if let notice = rights.notice { rows.append(("Usage", notice)) }
        }
        if let terms = s.licence.url { rows.append(("Terms", terms)) }
        if let date = s.licence.checkedOn { rows.append(("Reviewed", CatalogText.date(date))) }
        return rows
    }

    /// The requested area's kind and detail: `Route corridor · 500 m ·
    /// Buffer of … · ≈ 2.45 km²`.
    static func requested(_ area: CatalogArea) -> String {
        var parts = [area.kind.title]
        if let detail = CatalogAreaChoices.detail(area.kind, layerName: { _ in nil }) { parts.append(detail) }
        if let footprint = area.footprint {
            parts.append(CatalogAreaChoices.area(CatalogAreaEstimate(value: footprint.areaKm2, reason: nil)))
        }
        return parts.joined(separator: " · ")
    }

    /// Exactly the engine's `attribution_text`; `nil` when none is given.
    static func copyText(_ report: CatalogLayerSourceReport) -> String? {
        report.attributionText
    }

    /// `7 features · complete`, `… · partial: <missing>`, `… · unknown: <reason>`.
    /// A raster has no feature count: its delivered detail stands instead.
    static func delivered(_ s: CatalogSourceSnapshot) -> String {
        let count = s.deliveredCount.map {
            "\(CatalogText.count($0)) \($0 == 1 ? "feature" : "features")"
        } ?? s.deliveredDetail ?? "Uncounted features"
        let completeness = switch s.completeness {
        case .complete where s.providerId == "osm" || s.providerId == "osm-local": "file verified"
        case .complete: "complete"
        case .partial(let missing): "partial: \(missing)"
        case .unknown(let reason): "unknown: \(reason)"
        case .other(let word): word
        }
        if s.providerId == "arcgis", s.deliveredCount != nil, let detail = s.deliveredDetail {
            return "\(count) · \(completeness) · \(detail)"
        }
        return "\(count) · \(completeness)"
    }
}
