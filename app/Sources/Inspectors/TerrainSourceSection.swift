// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Foundation
import SwiftUI

// MARK: Engine JSON (#318)

/// `terrain.source_conflict.list`'s `TerrainSourceConflicts`, as
/// `Engine.terrainSourceConflicts` returns it.
struct TerrainSourceConflicts: Codable, Equatable, Sendable {
    struct Facts: Codable, Equatable, Sendable {
        var crs: String?
        var verticalUnit: String?
        var pixelSizeM: Double?
        var extent: [Double]?
        var locations: [String]
        /// `linked_file`, `managed`, `https`, `terrain_tiles`, `legacy_raster`.
        var locationKinds: [String]
    }
    struct Conflict: Codable, Equatable, Sendable {
        struct Detail: Codable, Equatable, Sendable {
            var layerIds: [String]?
        }
        var code: String
        var blocking: Bool
        var reason: String
        var detail: Detail?
    }
    var layerId: String
    var layerName: String
    var recorded: Facts
    var candidate: Facts?
    var conflicts: [Conflict]
    var blocking: Bool
    var retouch: String

    /// Replace DEM keeps the layer ID. The engine matches these derivatives
    /// against the current elevation source identities in their stored lineage.
    var currentDerivedLayerIDs: Set<String> {
        Set(conflicts.filter { $0.code == "derived_layers" }.flatMap { $0.detail?.layerIds ?? [] })
    }
}

// MARK: Text

/// The Source block's text: pure, so tests check it without a view. Every
/// reason is the engine's.
enum TerrainSourceText {
    /// `EPSG:2056 · metres · 10 m cells`: what the current DEM is.
    static func facts(_ f: TerrainSourceConflicts.Facts) -> String {
        var parts = [f.crs ?? "CRS unknown", f.verticalUnit.map(unit) ?? "units unknown"]
        if let size = f.pixelSizeM {
            parts.append("\(size.formatted(.number.precision(.fractionLength(0...2)))) m native")
        }
        return parts.joined(separator: " · ")
    }

    static func unit(_ name: String) -> String {
        switch name {
        case "international_feet": "international feet"
        case "us_survey_feet": "US survey feet"
        default: name
        }
    }

    /// One line per conflict: the engine's reason, with what it blocks.
    static func conflict(_ c: TerrainSourceConflicts.Conflict) -> String {
        c.blocking ? "\(c.reason) — accept to replace anyway" : c.reason
    }

    /// The first source (the one Relink… and Copy into Map change) is a
    /// linked local file.
    static func isLinked(_ report: TerrainSourceConflicts?) -> Bool {
        report?.recorded.locationKinds.first == "linked_file"
    }

    /// The first source is local (linked or managed): it can be relinked.
    static func canRelink(_ report: TerrainSourceConflicts?) -> Bool {
        guard let kind = report?.recorded.locationKinds.first else { return false }
        return kind == "linked_file" || kind == "managed"
    }

    /// The accept toggle's title for a blocking code.
    static func acceptTitle(_ code: String) -> String {
        switch code {
        case "crs_differs": "Accept a different CRS"
        case "vertical_unit_differs": "Accept different height units"
        case "resolution_coarser": "Accept a coarser DEM"
        case "coverage_incomplete": "Accept incomplete coverage"
        default: "Accept \(code)"
        }
    }
}

// MARK: Views

/// The engine's conflicts for a candidate DEM, each blocking one with an
/// Accept toggle (the Replace DEM sheet). No reason is composed here.
struct TerrainConflictList: View {
    let conflicts: TerrainSourceConflicts
    @Binding var accepted: Set<String>

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            if let candidate = conflicts.candidate {
                LabeledContent("Current DEM") { Text(TerrainSourceText.facts(conflicts.recorded)) }
                LabeledContent("New DEM") { Text(TerrainSourceText.facts(candidate)) }
            }
            ForEach(Array(conflicts.conflicts.enumerated()), id: \.offset) { _, conflict in
                if conflict.blocking {
                    Toggle(isOn: Binding(
                        get: { accepted.contains(conflict.code) },
                        set: { if $0 { accepted.insert(conflict.code) } else { accepted.remove(conflict.code) } }
                    )) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(TerrainSourceText.acceptTitle(conflict.code))
                            Text(conflict.reason).font(.caption).foregroundStyle(.secondary)
                        }
                    }
                    .toggleStyle(.checkbox)
                } else {
                    Label(conflict.reason, systemImage: "info.circle")
                        .font(.caption).foregroundStyle(.secondary)
                }
            }
            Text("Retouch: \(conflicts.retouch)").font(.caption).foregroundStyle(.secondary)
        }
        .font(.callout)
        .textSelection(.enabled)
    }
}

/// A terrain layer's Source block in the Data tab (#318): where its DEM
/// comes from, Replace DEM…, Relink… or Copy into Map, and Prepare Offline
/// for a remote DEM. Follows board 06's Source rows
/// (`design/native-v0.2/boards/06-imported-layers.jpg`); the actions open a
/// sheet rather than the catalog's card. The engine composes every line.
struct TerrainSourceSection: View {
    let document: MapDocument
    let layerID: String
    @State private var summary: TerrainSummarySpec?
    @State private var report: TerrainSourceConflicts?
    @State private var error: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Source").font(.headline)
            if let report {
                ForEach(Array(report.recorded.locations.enumerated()), id: \.offset) { _, location in
                    LabeledContent("Elevation") {
                        let url = URL(string: location)
                        let name = url?.host != nil ? url?.lastPathComponent : URL(fileURLWithPath: location).lastPathComponent
                        Text(name ?? "External file")
                            .help(url?.host ?? location)
                            .multilineTextAlignment(.trailing)
                    }
                }
                LabeledContent("Native") {
                    Text(TerrainSourceText.facts(report.recorded)).multilineTextAlignment(.trailing)
                }
                ForEach(Array(report.conflicts.enumerated()), id: \.offset) { _, conflict in
                    Label(conflict.reason, systemImage: "info.circle")
                        .font(.caption).foregroundStyle(.secondary)
                }
            }
            if let summary {
                DisclosureGroup("Source details") {
                    TerrainDiagnosticsView(messages: summary.sourceDetails)
                        .foregroundStyle(.secondary)
                }
                .font(.callout)
            }
            if let error {
                Label(error, systemImage: "exclamationmark.triangle")
                    .font(.caption).foregroundStyle(.red).textSelection(.enabled)
            }
            VStack(alignment: .leading, spacing: 5) {
                if document.isLocked || document.state.isLocked(layerID) {
                    Text("Unlock the map and layer to change the elevation source.").font(.caption)
                }
                Button("Replace DEM…") { document.replaceTerrainSource(layerID: layerID) }
                Button(isLinked ? "Copy into Map" : "Relink…") {
                    if isLinked { document.copyTerrainSourceIntoMap(layerID: layerID) }
                    else { document.relinkTerrainSource(layerID: layerID) }
                }
                .disabled(!canRelink)
            }
            .controlSize(.small)
            .disabled(document.isLocked || document.state.isLocked(layerID))
            if isLinked {
                Text("Relink a moved file with the same contents. Use Replace DEM for changed elevation data.")
                    .font(.caption).foregroundStyle(.secondary)
                Button("Relink…") { document.relinkTerrainSource(layerID: layerID) }
                    .controlSize(.small).disabled(document.isLocked || document.state.isLocked(layerID))
            }
            LayerOfflineSection(document: document, layerID: layerID, operation: .terrain,
                                locations: remoteLocations,
                                missingLink: report?.conflicts.contains { $0.code == "linked_file_missing" } == true)
        }
        .font(.callout)
        .textSelection(.enabled)
        .onChange(of: "\(layerID)#\(document.state.refreshGeneration)", initial: true) { load() }
    }

    /// The first source is a linked local file: Copy into Map (and Relink…).
    private var isLinked: Bool {
        TerrainSourceText.isLinked(report)
    }

    /// A managed or linked local source can be relinked; a remote one is
    /// prepared offline instead.
    private var canRelink: Bool {
        TerrainSourceText.canRelink(report)
    }

    private var remoteLocations: [String] {
        guard let f = report?.recorded else { return [] }
        return zip(f.locations, f.locationKinds).compactMap { location, kind in
            ["https", "terrain_tiles"].contains(kind) ? location : nil
        }
    }

    private func load() {
        summary = nil
        report = nil
        do {
            summary = try document.engine.terrainSummary(layerId: layerID)
            let json = try document.engine.terrainSourceConflicts(layerId: layerID, sourcesJson: nil)
            report = try CatalogJSON.decode(TerrainSourceConflicts.self, from: json)
            error = nil
        } catch {
            self.error = CatalogText.message(error)
        }
    }
}

// MARK: Actions

extension MapDocument {
    /// Replace DEM…: the import sheet in its replacing form.
    func replaceTerrainSource(layerID: String) {
        guard !isLocked, !state.isLocked(layerID), let presenter = windowForSheet?.contentViewController else { return }
        weak var controller: NSViewController?
        let sheet = NSHostingController(rootView: TerrainImportSheet(document: self, replacing: layerID) {
            controller?.dismiss(nil)
        })
        controller = sheet
        sheet.sizingOptions = .preferredContentSize
        presenter.presentAsSheet(sheet)
    }

    /// Relink…: choose the moved file; the engine refuses a file whose
    /// bytes differ from the recorded ones (`source_changed`).
    func relinkTerrainSource(layerID: String) {
        guard !isLocked, !state.isLocked(layerID) else { return }
        let panel = NSOpenPanel()
        panel.title = "Relink Elevation Data"
        panel.message = "Choose the same elevation file at its new location. A file with other data is a new DEM: use Replace DEM…"
        panel.canChooseDirectories = false
        guard panel.runModal() == .OK, let url = panel.url else { return }
        runTerrainSourceChange(layerID: layerID, mode: .linked(path: url.path))
    }

    /// Copy into Map: the linked DEM becomes a managed copy in the package.
    /// Returns the preparation task (tests await it).
    @discardableResult
    func copyTerrainSourceIntoMap(layerID: String) -> Task<Void, Never>? {
        guard !isLocked else { return nil }
        return runTerrainSourceChange(layerID: layerID, mode: .managed)
    }

    @discardableResult
    func runTerrainSourceChange(layerID: String, mode: TerrainLinkModeSpec) -> Task<Void, Never>? {
        guard !isLocked, !state.isLocked(layerID) else { return nil }
        do {
            let control = try TerrainOperationControl()
            let admission = try beginNativeEngineEdit()
            try engine.setTerrainWritable(writable: !isLocked)
            let operation = try engine.beginTerrainRelink(layerId: layerID, mode: mode, sourceIndex: 0, control: control)
            // The document owns the request: `terrainRequests` holds it
            // weakly and its task holds it weakly, so a local would be
            // released before preparation finishes and the commit skipped.
            // One per layer: a second change of the same layer cancels the
            // first through the request.
            let request = terrainSourceRequests[layerID] ?? MetadataRequest()
            terrainSourceRequests[layerID] = request
            guard terrainRequests.register(request) else { admission.finish(); return nil }
            return request.start(nativeAdmission: admission, cancelPreparation: { control.cancel() }, prepare: {
                try operation.prepare()
            }, apply: { [weak self] prepared in
                guard let self, !self.isLocked, !self.state.isLocked(layerID) else { return }
                let commit = try self.beginNativeEngineEdit()
                defer { commit.finish() }
                let layer = try self.engine.commitPreparedTerrainSource(prepared: prepared)
                let name = switch mode {
                case .linked: "Relink DEM of “\(layer.name)”"
                case .managed: "Copy DEM of “\(layer.name)” into map"
                }
                self.registerEngineUndo(actionName: name)
                self.changed()
            }, failure: { [weak self] error in self?.presentError(error) })
        } catch {
            presentError(error)
            return nil
        }
    }
}
