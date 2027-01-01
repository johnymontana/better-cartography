// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

/// The Source section of the layer inspector (#57, CAT-06; board 06
/// `design/native-v0.2/boards/06-imported-layers.jpg`, `--demo imported`):
/// the read-only record of where a catalog layer's data came from, as
/// `Engine.layerSource(layerId:)` reports it. The engine composes every
/// value, the attribution included. Layers without a receipt still show
/// local availability. An unreadable receipt is shown as an error.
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
        var error: String?
    }

    private var key: String? {
        guard let id = selectedLayerID ?? document.state.selectedLayerID,
              document.state.layers.contains(where: { $0.id == id }) else { return nil }
        return "\(id)#\(document.state.refreshGeneration)"
    }

    var body: some View {
        // An empty Group has no host to start the receipt lookup.
        VStack(alignment: .leading, spacing: 0) {
            if let loaded, loaded.key == key {
                if let report = loaded.report {
                    section(report)
                } else if loaded.error == nil, let id = selectedLayerID ?? document.state.selectedLayerID,
                          let layer = document.state.layers.first(where: { $0.id == id }),
                          layer.kind != "terrain", layer.kind != "group" {
                    LayerOfflineSection(document: document, layerID: id)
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
        guard let requested = key, let id = selectedLayerID ?? document.state.selectedLayerID else {
            loaded = nil
            return
        }
        let engine = document.engine
        let value = await Task.detached(priority: .userInitiated) {
            do {
                let report = try engine.layerSource(layerId: id)
                    .map { try CatalogJSON.decode(CatalogLayerSourceReport.self, from: $0) }
                return Loaded(key: requested, report: report)
            } catch {
                return Loaded(key: requested, error: CatalogText.message(error))
            }
        }.value
        guard !Task.isCancelled, requested == key else { return }
        loaded = value
    }

    private func section(_ report: CatalogLayerSourceReport) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Divider()
            StudioHeading("Source receipt")
            if report.snapshot.providerId == CatalogFirmsReport.provider {
                CatalogFirmsSection(engine: document.engine, dataset: report.snapshot.datasetId, layer: report.layerId)
                    .id(report.snapshot.planId)
            }
            if report.snapshot.datasetId == CatalogSeamlessTile.dataset {
                CatalogFootprintInspector(assets: report.snapshot.resolvedAssets)
                    .id(report.snapshot.planId)
            }
            let rows = LayerSourceText.rows(report)
            ForEach(Array(rows.enumerated()), id: \.offset) { _, row in
                StudioSourceRow(row.0, row.1)
            }
            let snapshot = report.snapshot
            if let key = snapshot.featureKey {
                StudioSourceRow("Feature key", key.column)
                StudioSourceRow("Identity", "\(key.scope) · \(key.stability)")
            }
            if let detail = snapshot.requestedDetail { StudioSourceRow("Requested detail", detail) }
            if let date = snapshot.licence.checkedOn { StudioSourceRow("Licence checked", CatalogText.date(date)) }
            if !snapshot.resolvedAssets.isEmpty {
                DisclosureGroup("Source assets (\(snapshot.resolvedAssets.count))") {
                    ForEach(Array(snapshot.resolvedAssets.enumerated()), id: \.offset) { _, asset in
                        let url = URL(string: asset.location)
                        StudioSourceRow(url?.host ?? "Source", url?.lastPathComponent ?? "File")
                        if let bytes = asset.bytes { StudioSourceRow("Size", CatalogText.bytes(bytes)) }
                        if let hash = asset.sha256 { StudioSourceRow("SHA-256", hash) }
                    }
                }
            }
            if document.isLocked || document.state.isLocked(report.layerId) {
                Text("Unlock the map and layer to refresh or prepare source files.").font(.caption)
            }
            if !report.snapshot.transformations.isEmpty {
                DisclosureGroup("Transformations") {
                    ForEach(Array(report.snapshot.transformations.enumerated()), id: \.offset) { _, step in
                        Text(step).font(.callout).textSelection(.enabled)
                    }
                }
            }
            VStack(alignment: .leading, spacing: 6) {
                // #360, board 16: preview a refresh of this snapshot.
                if report.snapshot.providerId != CatalogFirmsReport.provider {
                    let kind = document.state.layers.first { $0.id == report.layerId }?.kind
                    let title = LayerSourceText.reviewTitle(kind: kind, hasFeatureKey: report.snapshot.featureKey != nil)
                    Button(title ?? "Preview Refresh…") { refreshing = report }
                        .controlSize(.small)
                        .disabled(title == nil || document.isLocked || document.state.isLocked(report.layerId))
                        .help(kind == "vector" ? "Review the provider request before comparing source data"
                                               : "Inspect saved footprints and grids offline without replacing this layer")
                    if title == nil {
                        Text(kind == "vector" ? "A stable feature key is required for refresh." : "This layer cannot be refreshed.")
                            .font(.caption).foregroundStyle(.secondary)
                    }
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
            LayerOfflineSection(document: document, layerID: report.layerId,
                                hasSubset: snapshot.overture != nil,
                                locations: snapshot.resolvedAssets.map(\.location), credential: snapshot.credential)
        }
        .padding(.vertical, 6)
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
    /// Saved grids can be inspected offline. Only a keyed vector can request a replacement.
    static func reviewTitle(kind: String?, hasFeatureKey: Bool) -> String? {
        switch kind {
        case "raster", "terrain": "Compare Saved Versions…"
        case "vector" where hasFeatureKey: "Preview Refresh…"
        default: nil
        }
    }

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
        // The saved order is the mosaic order, independent of the discovery ranking.
        if let imagery = s.imagery, s.datasetId == CatalogStac.sentinelC1ID || s.datasetId == CatalogStac.landsatID {
            for (index, scene) in imagery.scenes.enumerated() {
                let date = scene.datetime.map { CatalogText.date(String($0.prefix(10))) } ?? "Date unknown"
                var details = [scene.itemId, date]
                if s.datasetId == CatalogStac.sentinelC1ID {
                    if let mask = scene.coverage, mask.sceneId == scene.itemId, mask.assetKey == "scl",
                       let percent = mask.clearPercent, (0...100).contains(percent) {
                        details.append("\(percent.formatted(.number.precision(.fractionLength(0...1))))% locally clear")
                    } else {
                        details.append("Local coverage unknown")
                    }
                } else if let pixels = scene.landsat?.validPixels {
                    details.append("\(CatalogText.count(pixels)) valid \(pixels == 1 ? "pixel" : "pixels") contributed")
                }
                rows.append(("Scene \(index + 1)", details.joined(separator: " · ")))
            }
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
