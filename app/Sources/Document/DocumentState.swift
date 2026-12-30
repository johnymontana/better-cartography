// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import CoreGraphics
import Foundation
import Observation

/// Observable mirror of the parts of the engine's project the UI shows.
/// Refreshed by `MapDocument` after every change; SwiftUI views observe it.
@MainActor
@Observable
final class DocumentState {
    /// The layer tree as the engine lists it: depth first in drawing order,
    /// each group followed by its children (`LayerSummary.parentId`).
    var layers: [LayerSummary] = []
    var parkedWidth: StrokeWidthReview.Draft?
    var extent = ViewExtent(minX: -20_037_508, minY: -20_037_508, maxX: 20_037_508, maxY: 20_037_508)
    /// Map CRS as the engine reports it, e.g. `EPSG:3857`.
    var crs = "EPSG:3857"
    /// The engine's project revision (`Engine.revision()`, #496): it moves
    /// on with every committed change, undo and redo, and only then. For
    /// stale checks and the agent; views reload on `refreshGeneration`.
    private(set) var revision = 0
    /// Bumped by every `refresh(from:)`, committed change or not. Views
    /// that read engine state (the canvas, inspectors, the attribute table,
    /// terrain views) reload when it changes: terrain comparisons, render
    /// requests, attached databases, relinks and assets change what they
    /// show without a new revision.
    private(set) var refreshGeneration = 0
    /// Bumped by every committed change whose receipt names the page facet
    /// (`ChangeFacet.page`: a page's existence, setup or artwork, applied,
    /// undone or redone, by anyone) and when the document is replaced. The
    /// Layout canvas redraws a page's artwork on it, and only on it (#843).
    private(set) var pageGeneration = 0

    // Re-read selected raster metadata after a source edit, not on every pan.
    private(set) var sourceGeneration = 0
    func sourcesChanged() { sourceGeneration &+= 1 }

    func pagesChanged() { pageGeneration &+= 1 }

    /// Drop selected page items whose node no longer exists (#849): an
    /// undo, a revert, the CLI or the assistant removed it. Reads the
    /// engine only while something is selected.
    func pruneSelectedArt(_ engine: Engine) {
        guard !selectedArtIDs.isEmpty,
              let json = try? engine.artList(pageId: nil) else { return }
        let present = Set(LayoutArtItem.decodeList(json).map(\.id))
        let kept = selectedArtIDs.filter { present.contains($0) }
        if kept != selectedArtIDs { selectedArtIDs = kept }
    }
    /// The canvas size in points, which the map scale depends on; the canvas
    /// sets it on layout (`setCanvasSize`).
    private(set) var canvasSize = CGSize(width: 900, height: 600)
    /// The scale denominator (the N of 1 : N) of the engine's view at
    /// `canvasSize`, as the renderer checks scale ranges against it.
    private(set) var scaleDenominator = Double.nan
    /// The layers the engine's view leaves out by scale range, by id, each
    /// with the id of the layer whose range hides it (itself or a group it
    /// is in). Follows the committed view, not one a gesture is moving.
    private(set) var hiddenByScale: [String: String] = [:]
    /// The layers selected in the sidebar.
    var selectedLayerIDs: Set<String> = []
    /// The layer whose attribute-table rows `selectedFeatureIDs` are; `nil`
    /// when no row is selected. Mirrored from the attribute table and pushed
    /// to the engine as host context (#323).
    var selectedFeatureLayerID: String?
    /// The selected attribute-table rows, as feature ids (`rowid`s).
    var selectedFeatureIDs: Set<Int64> = [] {
        didSet { featureSelectionRevision = UInt64(clamping: revision) }
    }
    /// A queued import receipt may arrive after a user already selected
    /// rows in the refreshed layer. Only a newer edit invalidates them.
    private(set) var featureSelectionRevision: UInt64 = 0
    struct TableSummary: Equatable {
        var layerID: String
        var counts: String
        var filtered: Bool
        var offPage: Int
        var sharedName: String?
        var confirmedIDs: Set<Int64> = []
        var revision: Int?
        var incarnation: String?
    }
    var tableSummary: TableSummary?
    /// The label the Labels tool holds, if any.
    var selectedLabel: SelectedLabel? {
        didSet {
            if labelClassRequest?.target != selectedLabel { labelClassRequest = nil }
            if selectedLabel != oldValue { labelPlacement = nil }
        }
    }
    var labelPlacement: LabelPlacementTarget?
    var labelClassRequest: LabelClassRequest?
    /// The page items selected on the Layout canvas (#849), as art ids, in
    /// the order they were selected. Pushed to the engine as host context
    /// (`selected_art_ids`); the Layout canvas prunes ids whose node is gone.
    var selectedArtIDs: [String] = []
    /// The page the Layout workspace shows (#911), as a page id; `nil` while
    /// another workspace is shown. Pushed as host context (`active_page_id`).
    var activePageID: String?
    /// The characters selected in a text node (#911), pushed as
    /// `selected_text_range`. Draft-only and marked text have no stored range.
    var selectedTextRange: HostContextPayload.TextRange?

    /// The one selected layer, which the inspectors edit; `nil` when none or
    /// several are selected.
    var selectedLayerID: String? {
        selectedLayerIDs.count == 1 ? selectedLayerIDs.first : nil
    }

    /// The warnings of the last scene the canvas drew
    /// (`Engine.lastRenderWarnings`), which the style editor shows per
    /// layer. Set by the canvas after each settled frame.
    private(set) var renderWarnings: [String] = []
    /// Requested and displayed quality are distinct while terrain converges.
    private(set) var terrainRenderStatus: [TerrainRenderStatusSpec] = []

    func updateTerrainRenderStatus(_ status: [TerrainRenderStatusSpec]) {
        if status != terrainRenderStatus { terrainRenderStatus = status }
    }

    /// Each vector layer's columns, for the style editor's SQL completion;
    /// dropped when a layer is added or removed.
    let schemas = LayerSchemaCache()

    func updateRenderWarnings(_ warnings: [String]) {
        if warnings != renderWarnings { renderWarnings = warnings }
    }

    func refresh(from engine: Engine) {
        let listed = engine.listLayers()
        if let draft = parkedWidth, draft.incarnation != engine.documentLifecycleControl().incarnationId() { parkedWidth = nil }
        // Columns do not depend on the order, so reordering keeps them.
        if Set(listed.map(\.id)) != Set(layers.map(\.id)) { schemas.reset() }
        layers = listed
        let ids = Set(layers.map(\.id))
        if let draft = parkedWidth, !ids.contains(draft.layer) { parkedWidth?.lostTarget = true }
        if !selectedLayerIDs.isSubset(of: ids) {
            selectedLayerIDs.formIntersection(ids)
        }
        if let layer = selectedFeatureLayerID, !ids.contains(layer) {
            selectedFeatureLayerID = nil
            selectedFeatureIDs = []
        }
        if let label = selectedLabel, !ids.contains(label.layerID) {
            selectedLabel = nil
        }
        extent = engine.viewExtent()
        crs = engine.crs()
        refreshScale(from: engine)
        revision = Int(clamping: engine.revision())
        refreshGeneration &+= 1
    }

    func apply(_ snapshot: DocumentStateSnapshot) {
        guard snapshot.revision >= revision else { return }
        if Set(snapshot.layers.map(\.id)) != Set(layers.map(\.id)) { schemas.reset() }
        layers = snapshot.layers
        let ids = Set(layers.map(\.id))
        if let draft = parkedWidth, !ids.contains(draft.layer) { parkedWidth?.lostTarget = true }
        selectedLayerIDs.formIntersection(ids)
        if let layer = selectedFeatureLayerID, !ids.contains(layer) { selectedFeatureLayerID = nil; selectedFeatureIDs = [] }
        if let label = selectedLabel, !ids.contains(label.layerID) { selectedLabel = nil }
        extent = snapshot.extent; crs = snapshot.crs; revision = snapshot.revision
        scaleDenominator = snapshot.scale; hiddenByScale = snapshot.hidden
        refreshGeneration &+= 1
    }

    /// The canvas was laid out at `size` (points): recheck scale ranges.
    func setCanvasSize(_ size: CGSize, engine: Engine) {
        guard size.width >= 1, size.height >= 1, size != canvasSize else { return }
        canvasSize = size
        refreshScale(from: engine)
    }

    private func refreshScale(from engine: Engine) {
        let width = UInt32(canvasSize.width.rounded())
        let height = UInt32(canvasSize.height.rounded())
        scaleDenominator = engine.viewScaleDenominator(width: width, height: height)
        let hidden = engine.layersHiddenByScale(width: width, height: height)
        hiddenByScale = Dictionary(hidden.map { ($0.id, $0.hiddenBy) }, uniquingKeysWith: { first, _ in first })
    }

    /// Whether the engine refuses edits to the layer other than showing,
    /// hiding and unlocking it: it, or a group it is in, is locked. Used to
    /// disable controls; the engine enforces it.
    func isLocked(_ id: String) -> Bool {
        var next: String? = id
        while let current = next, let layer = layers.first(where: { $0.id == current }) {
            if layer.locked { return true }
            next = layer.parentId
        }
        return false
    }

    /// Whether the assistant asks before changing the layer (#508): it, or a
    /// group it is in, is protected from the assistant. Display only; the
    /// engine's policy decides.
    func isProtectedFromAssistant(_ id: String) -> Bool {
        var next: String? = id
        while let current = next, let layer = layers.first(where: { $0.id == current }) {
            if layer.assistantProtected { return true }
            next = layer.parentId
        }
        return false
    }
}

/// One-shot handoff from the live label palette to the style inspector.
/// The host selection remains feature-scoped.
struct LabelClassRequest: Equatable {
    let id = UUID()
    let target: SelectedLabel
    let rule, symbol: Int
    let incarnation: String
    let revision: Int
}

/// A label selected with the Labels tool: its layer and feature.
struct SelectedLabel: Equatable, Sendable {
    let layerID: String
    let featureID: Int64
}

/// Worker-read values only; no observer or UI authority crosses this boundary.
struct DocumentStateSnapshot: Sendable {
    let layers: [LayerSummary]
    let extent: ViewExtent
    let crs: String
    let revision: Int
    let scale: Double
    let hidden: [String: String]
    static func capture(engine: Engine, size: CGSize) -> Self? {
        for _ in 0..<3 {
            let control = engine.documentLifecycleControl()
            let revision = engine.revision()
            let snapshot = Self(engine: engine, size: size)
            let current = engine.documentLifecycleControl()
            if !control.isClosed(), current.incarnationId() == control.incarnationId(),
               revision == snapshot.revision, engine.revision() == revision { return snapshot }
        }
        return nil
    }
    private init(engine: Engine, size: CGSize) {
        layers = engine.listLayers(); extent = engine.viewExtent(); crs = engine.crs()
        scale = engine.viewScaleDenominator(width: UInt32(size.width.rounded()), height: UInt32(size.height.rounded()))
        hidden = Dictionary(engine.layersHiddenByScale(width: UInt32(size.width.rounded()), height: UInt32(size.height.rounded())).map { ($0.id, $0.hiddenBy) }, uniquingKeysWith: { first, _ in first })
        revision = Int(clamping: engine.revision())
    }
}
