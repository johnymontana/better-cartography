// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import CoreGraphics
import Foundation
import Observation

/// The Layout workspace's state (#841): the pages as the engine lists them,
/// which one the inspector edits and the unit lengths are shown in. Every
/// change goes to the engine (`Engine.page_add/page_set/page_remove`) as one
/// undo step through `MapDocument.performEngineEdit`; this model keeps no
/// page of its own, so undo, redo, revert and the agent are reflected the
/// next time the document state refreshes.
@MainActor @Observable
final class LayoutWorkspaceModel {
    @ObservationIgnored var appearanceDrafts: [String: ArtworkAppearanceDraftState] = [:]
    var gradientHandles: ArtworkGradientOverlayState?
    var appearanceGestureGeneration = 0
    var artworkDialog: LayoutArtworkDialog?
    @ObservationIgnored var clipboardTask: Task<Bool, Never>?
    @ObservationIgnored var svgImportTask: Task<Bool, Never>?
    let document: MapDocument
    var returnToPrint: StudioProofSession?
    /// The same comparison machinery, separate from Chat’s turn and transcript.
    var titlePreview: AgentProposalModel { document.titlePreview }
    /// The page the inspector edits; the first page when `nil` or removed.
    /// Another page discards the pen's draft (#858).
    var selectedPageID: String? {
        didSet {
            if terrainPlacement?.origin.pageID != selectedPage?.id { terrainPlacement = nil }
            if shapeDrag?.origin.pageID != selectedPage?.id { shapeDrag = nil }
            if let draft = penDraft, draft.pageID != selectedPage?.id { penDraft = nil }
            publishActivePage()
            if isShown { rememberPage() }
        }
    }
    /// The window shows the Layout workspace (`LayoutWorkspaceController`):
    /// the page it shows is then the document's active page (#911).
    var isShown = false {
        didSet {
            if !isShown { shapeDrag = nil; terrainPlacement = nil; terrainReview = nil; exitFrameContents(); pageTerrain.retire() }
            if isShown, selectedPageID == nil {
                let key = document.engine.documentId()
                let recent = defaults.array(forKey: Self.selectionKey) as? [[String: String]]
                if let id = recent?.first(where: { $0["document"] == key })?["page"],
                   pages.contains(where: { $0.id == id }) { selectedPageID = id }
            }
            publishActivePage()
        }
    }
    /// How lengths are shown and typed; points are stored either way.
    /// Presentation only: saved in the user's defaults, not the document.
    var unit: LayoutLengthUnit {
        didSet { if unit != oldValue { defaults.set(unit.rawValue, forKey: Self.unitKey) } }
    }
    /// The engine's words for the last refused edit; cleared by the next
    /// accepted one.
    private(set) var errorMessage: String?

    /// The pasteboard's zoom and pan (#843): presentation only, kept while
    /// the window is open, reset to Fit Page when another page is selected.
    var pasteboard = LayoutPasteboard.fit {
        didSet { if pasteboard != oldValue { endFrameAnchorEditing() } }
    }
    /// The canvas's size in points, set by the canvas on layout; the menu's
    /// zoom steps and Fit Page are about its centre.
    @ObservationIgnored var canvasSize = CGSize(width: 900, height: 600) {
        didSet { if canvasSize != oldValue { endFrameAnchorEditing() } }
    }
    @ObservationIgnored var cachedScene: (key: String, scene: LayoutPageScene?)?
    /// The selected page's artwork records, read once per page change
    /// (#849, `LayoutWorkspaceModel+Selection`).
    @ObservationIgnored var cachedItems: (key: String, items: [LayoutArtItem])?
    /// The selected frame's `FrameRecord`, read once per page change
    /// (#847, `LayoutWorkspaceModel+Frame`).
    @ObservationIgnored var cachedFrame: (key: String, record: LayoutFrameRecord?)?
    @ObservationIgnored var cachedTerrain: (key: String, info: TerrainFrameInfo)?
    /// The selected image's `ImageRecord`, read once per page change
    /// (#874, `LayoutWorkspaceModel+Image`).
    @ObservationIgnored var cachedImage: (key: String, record: LayoutImageRecord?)?
    /// Crop mode on one placed image (#874): its crop handles replace the
    /// selection's, and a handle drag is sent only when it ends.
    var crop: LayoutCrop?
    /// Contents mode on one map frame (#852, `FrameContentsMode`): a drag
    /// pans its map and a pinch zooms it, each sent only when it ends.
    var frameContents: LayoutFrameContents? {
        didSet {
            if frameContents != oldValue { endFrameAnchorEditing() }
            if oldValue?.terrain != nil, frameContents?.terrain == nil {
                terrainSpace = false
                pageTerrain.clear()
            }
        }
    }
    let pageTerrain = LayoutPageTerrain()
    var terrainPicker: TerrainFrameChoice?
    var terrainReview: TerrainFrameReview? {
        didSet { if oldValue !== terrainReview { oldValue?.stop() } }
    }
    var lettering: TerrainLettering? {
        didSet { if oldValue !== lettering { oldValue?.retire() } }
    }
    var terrainPlacement: TerrainPlacement?
    @ObservationIgnored var terrainSpace = false
    var frameAnchorEditor: RepresentationAnchorEditor?
    /// Presentation-only targeting controls. Guides themselves are owned by the engine page.
    var snapping = true { didSet { if !snapping { snapFeedback = nil } } }
    var renamingPageID: String?
    var guidesVisible = true {
        didSet {
            if !guidesVisible { guideDrag = nil; snapFeedback = nil }
        }
    }
    var canSwitchSheet: Bool {
        preflightCanChangeSelection && !typographyDraftPending && guideDrag == nil && activeFrameAnchorEditor?.hasDrag != true
    }
    var gridEnabled = false
    var gridSpacingPt = LayoutUnits.pointsPerMillimetre * 10
    var snapFeedback: LayoutSnapFeedback?
    var guideDrag: LayoutGuideDrag?
    @ObservationIgnored var controlSuppressesSnap = false
    @ObservationIgnored var dragOrigin: LayoutGestureOrigin?
    @ObservationIgnored var draggedIDs: [String] = []
    @ObservationIgnored var penOrigin: LayoutGestureOrigin?
    /// The pointer gesture on the page, if one is running (#849): drawn by
    /// the selection overlay, sent to the engine only when it ends.
    var drag: LayoutDrag?
    /// The item a press landed on inside a multiple selection: a click that
    /// does not move selects just it when the button comes up.
    @ObservationIgnored var pressedItemID: String?
    /// The group the canvas is isolated in (#855): a double-click on a
    /// group enters it, Escape leaves it. Clicks, the marquee and Select
    /// All then take only its children. Presentation only.
    var expandedItemGroups: Set<String> = []
    var preflightReveal: PreflightReveal?
    var isolatedGroupID: String?
    /// The canvas's tool (#858, `ToolPalette`); presentation only.
    var tool: LayoutTool = .select {
        didSet { toolChanged(from: oldValue) }
    }
    /// The path the pen is drawing (#858, `PenTool`): drawn by the pen
    /// overlay, sent to the engine only when it is finished.
    var penDraft: LayoutPenDraft? {
        didSet {
            if penDraft == nil { penReview = nil; penOrigin = nil }
        }
    }
    var shapeDrag: LayoutShapeDrag?
    @ObservationIgnored var shapeFromCenter = false
    var penReview: LayoutPenReview?
    var textPress: LayoutTextPress?
    var textDraft: LayoutTextDraft?
    var textSelectionBytes: [Int]?
    var typographyDraftPending = false
    var inspectorTab = LayoutInspectorTab.layout
    var inspectorTabRefusal: String?
    var showTypeLibrary = false
    var showSymbolLibrary = false
    @ObservationIgnored var cachedTypography: (key: String, target: TypographyTarget)?
    @ObservationIgnored var cachedTypeLibrary: (key: String, record: TypographyLibrary)?
    @ObservationIgnored var focusPageCanvas: (() -> Void)?
    /// The anchor tool's selected nodes and running drag (#861, `NodeTool`):
    /// presentation only, a drag sent to the engine only when it ends.
    var nodeSelection = LayoutNodeSelection()
    var nodeDrag: LayoutNodeDrag?
    /// The edited path's `PathRecord`, read once per page change (#861).
    @ObservationIgnored var cachedAnchorPath: (key: String, path: LayoutAnchorPath?)?

    @ObservationIgnored private let defaults: UserDefaults
    @ObservationIgnored private var cachedPages: [LayoutPageSummary] = []
    @ObservationIgnored private var cachedListError: String?
    @ObservationIgnored private var cachedGeneration: Int?
    /// The document that supplied the page geometry displayed for this refresh.
    /// Replacement can complete on a worker before the next main-actor refresh.
    @ObservationIgnored private(set) var pageSnapshotOwner: DocumentLifecycleControl?
    @ObservationIgnored private(set) var pageSnapshotRevision: UInt64 = 0
    static let unitKey = "LayoutWorkspace.displayUnit"
    private static let selectionKey = "LayoutWorkspace.recentPages"

    /// Keep only opaque IDs on this Mac. Presentation never dirties a map.
    private func rememberPage() {
        guard let id = selectedPageID, selectedPage?.id == id,
              let owner = pageSnapshotOwner, !owner.isClosed(),
              owner.incarnationId() == document.engine.documentLifecycleControl().incarnationId() else { return }
        let key = owner.documentId()
        var recent = defaults.array(forKey: Self.selectionKey) as? [[String: String]] ?? []
        recent.removeAll { $0["document"] == key }
        recent.insert(["document": key, "page": id], at: 0)
        defaults.set(Array(recent.prefix(64)), forKey: Self.selectionKey)
    }

    init(document: MapDocument, defaults: UserDefaults = .standard) {
        self.document = document
        self.defaults = defaults
        unit = defaults.string(forKey: Self.unitKey).flatMap(LayoutLengthUnit.init(rawValue:)) ?? .millimetres
    }

    /// The pages, in page order, read from the engine once per document
    /// refresh (`DocumentState.refreshGeneration`, bumped by every edit, undo,
    /// redo and revert), so views observing this follow them.
    var pages: [LayoutPageSummary] {
        let generation = document.state.refreshGeneration
        if generation != cachedGeneration {
            let engine = document.engine
            let owner = engine.documentLifecycleControl()
            let revision = engine.revision()
            (cachedPages, cachedListError) = LayoutPageSummary.decodeList(engine.pageList())
            pageSnapshotOwner = !owner.isClosed() && owner.incarnationId() == engine.documentLifecycleControl().incarnationId()
                && revision == engine.revision() ? owner : nil
            pageSnapshotRevision = revision
            cachedGeneration = generation
        }
        return cachedPages
    }

    /// Why the engine's page list could not be read, refreshed with `pages`;
    /// `nil` when it was read (empty or not).
    var pageListError: String? {
        _ = pages
        return cachedListError
    }

    var selectedPage: LayoutPageSummary? {
        let pages = pages
        return pages.first { $0.id == selectedPageID } ?? pages.first
    }

    func select(_ id: String?) {
        if id != selectedPage?.id {
            guard finishTextEditing() else { return }
            textPress = nil
            guideDrag = nil
            snapFeedback = nil
            pasteboard = .fit
            // The page item selection is of one page (#849).
            drag = nil
            isolatedGroupID = nil
            crop = nil
            // The anchor tool's nodes are of a path on that page (#861).
            nodeDrag = nil
            nodeSelection = LayoutNodeSelection()
            frameContents = nil
            if !document.state.selectedArtIDs.isEmpty { document.state.selectedArtIDs = [] }
        }
        selectedPageID = id
    }

    // MARK: Edits, one undo step each

    /// Add a page of `preset` at the end and select it.
    @discardableResult
    func addPage(_ preset: LayoutPagePreset, landscape: Bool) -> LayoutPageSummary? {
        addPage(LayoutPageSpec(sizePt: preset.sizePt(landscape: landscape)))
    }

    /// Add a page from `spec` at the end and select it; `nil` when the
    /// engine refused it (`errorMessage` says why).
    @discardableResult
    func addPage(_ spec: LayoutPageSpec) -> LayoutPageSummary? {
        var added: LayoutPageSummary?
        let changed = document.performEngineEdit("Add Page", onError: { [weak self] in self?.fail($0) }) { engine in
            let json = try engine.pageAdd(specJson: spec.jsonText)
            // The page is added: the step is recorded even if its summary
            // could not be read back.
            added = try? JSONDecoder().decode(LayoutPageSummary.self, from: Data(json.utf8))
            return true
        }
        guard changed else { return nil }
        errorMessage = nil
        if let added { select(added.id) }
        return added
    }

    /// Send `patch` for the page `pageID` as one undo step named
    /// `actionName`. `true` when the engine accepted it (changed or not);
    /// `false` when it refused it, with `errorMessage` saying why.
    @discardableResult
    func apply(_ patch: LayoutPagePatch, to pageID: String, actionName: String) -> Bool {
        guard !patch.isEmpty else { return true }
        var refused = false
        document.performEngineEdit(actionName, onError: { [weak self] error in
            refused = true; self?.fail(error)
        }) { engine in
            try engine.pageSet(pageId: pageID, patchJson: patch.jsonText)
        }
        if !refused { errorMessage = nil }
        return !refused
    }

    /// Remove the page and its artwork as one undo step; the page after it
    /// (or before, for the last) is selected.
    @discardableResult
    func removePage(_ pageID: String) -> Bool {
        guard let report = pageDependencies(pageID) else { return false }
        return removePage(report, disposition: nil)
    }

    /// The document session now (`DocumentLifecycleControl`'s incarnation);
    /// fields compare it so a draft never reaches a reverted document.
    func session() -> String? {
        let control = document.engine.documentLifecycleControl()
        return control.isClosed() ? nil : control.incarnationId()
    }

    // MARK: Typed values

    /// A typed length for `page`, in points, or `nil` (and a message) when it
    /// is not a number of the unit.
    func length(_ text: String, title: String) -> Double? {
        guard let points = unit.parse(text) else {
            errorMessage = "“\(text)” is not a length for \(title): type a number of \(unit.spokenName), or add mm, in or pt."
            return nil
        }
        return points
    }

    func clearError() { errorMessage = nil }

    /// Show `message` as the refusal of a typed value the engine never saw
    /// (#847: a scale or centre that is not a number).
    func refuse(_ message: String) { errorMessage = message }

    func fail(_ error: Error) {
        errorMessage = if case let EngineError.Failed(message) = error { message } else { error.localizedDescription }
    }
}
