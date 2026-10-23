import Observation
import SwiftUI

// MARK: - Document content

/// Everything Undo restores: style, editable route artwork and imported layers.
struct MapState: Equatable {
    var trailColor = Color(red: 0.12, green: 0.42, blue: 0.47)
    var trailWidth = 3.0
    var trailOpacity = 1.0
    var trailCasing = true
    var casingWidth = 1.5
    var trailDashed = false
    var contourOpacity = 0.55
    var indexContours = true
    var hillshade = 0.85
    var waterColor = Color(red: 0.55, green: 0.74, blue: 0.86)
    var labelSize = 10.0
    var labelHalo = true
    var route = RoutePath.initial
    var imported: [LayerID] = []
    var placeSymbols = SymbolStyle.badge
    var placeLabels = true
}

enum LayerID: String, CaseIterable, Identifiable, Hashable {
    case title, legend, scaleBar
    case trail, huts, peakLabels, waterLabels, lakes, rivers, contours, hillshade
    case overturePlaces, overtureBuildings, overtureRoads
    case reliefV2, slopeClasses, viewshed, steepness, facilityCounts
    case trailsSource, demSource, placesSource, buildingsSource, roadsSource

    var id: String { rawValue }

    var name: String {
        switch self {
        case .title: "Title Block"
        case .legend: "Legend"
        case .scaleBar: "Scale Bar"
        case .trail: "High Route"
        case .huts: "Huts"
        case .peakLabels: "Peak Labels"
        case .waterLabels: "Water Labels"
        case .lakes: "Lakes"
        case .rivers: "Streams"
        case .contours: "Contours"
        case .hillshade: "Relief"
        case .overturePlaces: "Points of Interest"
        case .overtureBuildings: "Buildings"
        case .overtureRoads: "Roads & Tracks"
        case .reliefV2: "Relief · Multidirectional"
        case .slopeClasses: "Slope Classes"
        case .viewshed: "Viewshed"
        case .steepness: "Route Steepness"
        case .facilityCounts: "Facilities near Route"
        case .trailsSource: "trails.gpkg"
        case .demSource: "larkspur_dem_10m.tif"
        case .placesSource: "Overture Places"
        case .buildingsSource: "Overture Buildings"
        case .roadsSource: "Overture Transportation"
        }
    }

    var kind: String {
        switch self {
        case .title, .legend, .scaleBar: "Page element"
        case .trail: "Line artwork"
        case .huts: "Point symbols"
        case .peakLabels, .waterLabels: "Manual labels"
        case .lakes: "Area artwork"
        case .rivers: "Line artwork"
        case .contours: "Derived · 50 m"
        case .hillshade: "Raster · derived"
        case .overturePlaces: "Overture · \(Overture.places.count) points"
        case .overtureBuildings: "Overture · \(Overture.buildings.count) footprints"
        case .overtureRoads: "Overture · \(Overture.segments.count) segments"
        case .reliefV2, .slopeClasses, .viewshed: "Derived raster · this Mac"
        case .steepness, .facilityCounts: "Derived from route · this Mac"
        case .trailsSource: "GeoPackage · 214 features"
        case .demSource: "GeoTIFF · 10 m"
        case .placesSource, .buildingsSource, .roadsSource: "GeoParquet · \(Overture.release)"
        }
    }

    var symbol: String {
        switch self {
        case .title: "textformat"
        case .legend: "list.bullet.rectangle"
        case .scaleBar: "ruler"
        case .trail: "point.topleft.down.to.point.bottomright.curvepath"
        case .huts: "house"
        case .peakLabels: "mountain.2"
        case .waterLabels: "character.textbox"
        case .lakes: "drop"
        case .rivers: "water.waves"
        case .contours: "circle.dotted.circle"
        case .hillshade: "sun.max"
        case .overturePlaces: "mappin.and.ellipse"
        case .overtureBuildings: "building.2"
        case .overtureRoads: "road.lanes"
        case .reliefV2: "mountain.2.fill"
        case .slopeClasses: "angle"
        case .viewshed: "eye"
        case .steepness: "chart.bar.xaxis"
        case .facilityCounts: "circle.dashed.inset.filled"
        case .trailsSource: "cylinder.split.1x2"
        case .demSource: "square.grid.3x3.square"
        case .placesSource, .buildingsSource, .roadsSource: "shippingbox"
        }
    }

    var source: LayerID? {
        switch self {
        case .overturePlaces: .placesSource
        case .overtureBuildings: .buildingsSource
        case .overtureRoads: .roadsSource
        default: nil
        }
    }

    var isImported: Bool { source != nil }
    var isDerived: Bool { [.reliefV2, .slopeClasses, .viewshed, .steepness, .facilityCounts].contains(self) }
    var isSource: Bool { [.trailsSource, .demSource, .placesSource, .buildingsSource, .roadsSource].contains(self) }

    static let page: [LayerID] = [.title, .legend, .scaleBar]
    static let baseLayers: [LayerID] = [.trail, .huts, .peakLabels, .waterLabels, .lakes, .rivers, .contours, .hillshade]
    static let baseSources: [LayerID] = [.trailsSource, .demSource]
}

enum Tool: String, CaseIterable, Identifiable {
    case select, direct, pen, text, pan
    var id: String { rawValue }
    var symbol: String {
        switch self {
        case .select: "cursorarrow"
        case .direct: "cursorarrow.and.square.on.square.dashed"
        case .pen: "pencil.tip.crop.circle.badge.plus"
        case .text: "textformat"
        case .pan: "hand.raised"
        }
    }
    var name: String {
        switch self {
        case .select: "Select (V)"
        case .direct: "Edit Anchors (A)"
        case .pen: "Add Anchor (P)"
        case .text: "Text (T)"
        case .pan: "Pan (H)"
        }
    }
}

enum Workspace: String { case map, catalog, processing, layout }
enum ConceptPanel { case sidebar, inspector }

// MARK: - Assistant

struct Change: Identifiable {
    enum Value { case text(String), color(Color) }
    let id = UUID()
    let label: String
    let before: Value
    let after: Value
}

struct Proposal: Identifiable {
    let id = UUID()
    let request: String
    let title: String
    let rationale: String
    let base: MapState
    let after: MapState
    let touches: Set<LayerID>
    var changes: [Change] { diff(base, after) }
    var changesGeometry: Bool { base.route != after.route }
}

struct Question {
    let request: String
    let text: String
}

enum AssistantPhase {
    var hasCard: Bool { if case .idle = self { return false }; return true }

    case idle
    case thinking(request: String, steps: [String], completed: Int)
    case question(Question)
    case proposal(Proposal)
}

struct HistoryEntry: Identifiable {
    enum Actor { case you, assistant, network, processing, export }
    let id = UUID()
    let actor: Actor
    var title: String
    var detail: String
    var date: Date
}

private struct Snapshot {
    let state: MapState
    let hidden: Set<LayerID>
    let layout: LayoutState
    let label: String
}

struct FetchJob {
    let dataset: Dataset
    let stages: [String]
    var stage: Int
    var fraction: Double
    var finished: Bool { stage >= stages.count }
    var receivedKB: Int { Int(Double(dataset.downloadKB) * fraction) }
}

// MARK: - Model

@MainActor
@Observable
final class ConceptModel {
    var state = MapState()
    var hidden: Set<LayerID> = []
    var locked: Set<LayerID> = [.peakLabels, .waterLabels, .trailsSource, .demSource, .placesSource, .buildingsSource, .roadsSource]
    var selection: LayerID? = .trail
    var tool: Tool = .select { didSet { if tool == .select { selectedNode = nil } } }
    var zoom: Double = 1.0
    var pan: CGSize = .zero

    // Vector editing
    var selectedNode: Int?
    var showSource = false
    var snapToSource = true
    var snapPoint: CGPoint?
    private var gesture: (label: String, pushed: Bool)?

    // Assistant
    var composerText = ""
    var composerFocusRequest = 0
    var phase: AssistantPhase = .idle
    var showAfter = true
    /// Escape hides the question or proposal card; the request stays pending (decision D2).
    var cardHidden = false
    var toast: String?
    var windowWidth: CGFloat = 1440
    var windowHeight: CGFloat = 900
    var showSidebar = true
    var showInspector = true
    var panelOverlay: ConceptPanel?
    /// Simulated text only. This survives panel presentation and never edits MapState.
    var pendingInspectorEdit: String?

    var layout: ConceptLayout.State {
        ConceptLayout.resolve(windowWidth: windowWidth, inspectorRequested: showInspector,
                              sidebarRequested: showSidebar, pendingInspectorEdit: pendingInspectorEdit != nil)
    }

    func reconcilePanels() {
        if (panelOverlay == .inspector && layout.inspectorDocked)
            || (panelOverlay == .sidebar && layout.sidebarDocked) { panelOverlay = nil }
    }

    func toggleInspector() {
        defer { reconcilePanels() }
        if pendingInspectorEdit != nil {
            flash("Inspector kept open — finish or explicitly discard the simulated edit")
            return
        }
        if windowWidth < ConceptLayout.inspectorCollapseWidth {
            showInspector = true
            panelOverlay = panelOverlay == .inspector ? nil : .inspector
        } else { showInspector.toggle(); panelOverlay = nil }
    }

    func toggleSidebar() {
        defer { reconcilePanels() }
        if layout.sidebarDocked { showSidebar = false; panelOverlay = nil }
        else if windowWidth >= ConceptLayout.sidebarCollapseWidth && pendingInspectorEdit == nil {
            showSidebar = true; panelOverlay = nil
        } else { showSidebar = true; panelOverlay = panelOverlay == .sidebar ? nil : .sidebar }
    }

    /// D2: only presentation changes. No Stop, Apply, denial or draft acceptance.
    @discardableResult func dismissTransient() -> Bool {
        if panelOverlay != nil { panelOverlay = nil; return true }
        if gesture != nil { cancelGesture(); return true }
        if frameContents != nil { frameContents = nil; return true }
        if !cardHidden {
            switch phase {
            case .idle: break
            default: cardHidden = true; return true
            }
        }
        return false
    }

    func beginInspectorEdit() {
        showInspector = true
        pendingInspectorEdit = "3.0 pt — unfinished"
        panelOverlay = nil
    }

    func finishInspectorEdit(discard: Bool) {
        pendingInspectorEdit = nil
        reconcilePanels()
        flash(discard ? "Simulated draft discarded explicitly" : "Simulated draft committed explicitly")
    }
    var inspectorTab = 0

    // Catalog
    var workspace: Workspace = .map
    var collection: CatalogCollection = .suggested
    var catalogQuery = ""
    var interpreting = false
    var interpretation: Interpretation?
    var selectedDataset: Dataset.ID? = "overture.places"
    var area: AcquisitionArea = .mapExtent
    var clipToArea = true
    var fetch: FetchJob?
    var connections: Set<String> = []
    var connectFor: String?
    var demoKeyFilled = false
    var refreshSource: LayerID?
    private var fetchTask: Task<Void, Never>?

    // Layout and production (M5)
    var layoutState = LayoutState.poster
    var layoutSelection: String?
    /// ID of the frame whose contents are being edited; nil = moving frames on the page (#61).
    var frameContents: String?
    var proof = ProofState()
    var acceptedFindings: Set<String> = []
    var showExport = false
    var showFreeze = false
    var export: ExportJob?
    private var exportTask: Task<Void, Never>?
    private var layoutGesture: (label: String, pushed: Bool)?
    private var layoutGestureBase: LayoutState?

    // Geoprocessing
    var recipe: Recipe = .steepness
    var params = ProcessingParams()
    var goal = ""
    var drafting = false
    var draftReveal = Int.max
    var draftedFrom: String?
    var selectedStep: Int?
    var runStep: Int?
    var result: ProcessingResult?
    var runTask: Task<Void, Never>?
    var reliefPreview: CGImage?
    var derivedImages: [LayerID: CGImage] = [:]
    var derivedSegments: [LayerID: [RouteSegment]] = [:]
    var derivedRecipes: [LayerID: (Recipe, ProcessingParams)] = [:]
    var runs: [RunRecord] = [
        RunRecord(recipe: .terrain, date: .now.addingTimeInterval(-2400), outcome: "Completed · contours added"),
    ]

    var history: [HistoryEntry] = [
        HistoryEntry(actor: .you, title: "Placed peak labels", detail: "4 manual labels", date: .now.addingTimeInterval(-3600)),
        HistoryEntry(actor: .assistant, title: "Derived 50 m contours", detail: "From larkspur_dem_10m.tif", date: .now.addingTimeInterval(-2400)),
        HistoryEntry(actor: .you, title: "Drew High Route artwork", detail: "Traced from trails.gpkg fid 112 · 6 anchors", date: .now.addingTimeInterval(-900)),
    ]

    private var undoStack: [Snapshot] = []
    private var redoStack: [Snapshot] = []
    var lastEdit: (label: String, at: Date)?
    private var work: Task<Void, Never>?
    private var toastTask: Task<Void, Never>?

    let terrain = Terrain.make()

    init(arguments args: [String] = ProcessInfo.processInfo.arguments) {
        if let size = try? ConceptLaunchOptions(arguments: args).windowSize {
            windowWidth = size.width; windowHeight = size.height
        }
        guard let i = args.firstIndex(of: "--demo"), i + 1 < args.count else { return }
        let demo = args[i + 1]
        func proposal(_ request: String) {
            phase = Planner.plan(request, selection: selection, base: state, locked: locked, allowLabels: false).outcome
        }
        switch demo {
        case "compact-800", "compact-900", "compact-1100":
            proposal("Make the High Route stand out for print")
            if demo == "compact-900" { panelOverlay = .inspector }
        case "compact-edit":
            beginInspectorEdit()
        case "thinking":
            let plan = Planner.plan("Make the High Route a little quieter", selection: selection, base: state, locked: locked, allowLabels: false)
            phase = .thinking(request: "Make the High Route a little quieter", steps: plan.steps, completed: 2)
        case "question":
            selection = .peakLabels
            proposal("Make the peak labels more legible")
        case "proposal", "stale", "before":
            proposal("Make the High Route stand out for print")
            if demo == "stale" { state.trailWidth = 4.2 }
            if demo == "before" { showAfter = false }
        case "history":
            inspectorTab = 2
        case "nodes":
            tool = .direct; selectedNode = 3; showSource = true
        case "bend":
            tool = .direct; selectedNode = 3; showSource = true
            proposal("Give the pass a gentler bend")
        case "catalog":
            workspace = .catalog
            catalogQuery = "huts, viewpoints and water sources along the route"
            interpretation = Interpretation.make(for: catalogQuery)
            area = interpretation?.area ?? .mapExtent
        case "fetch":
            workspace = .catalog
            interpretation = Interpretation.make(for: "huts and viewpoints")
            catalogQuery = "huts and viewpoints"
            if let d = Catalog.dataset("overture.places") { fetch = FetchJob(dataset: d, stages: Catalog.stages(for: d), stage: 2, fraction: 0.62) }
        case "processing", "terrain", "viewshed", "facilities", "derived":
            workspace = .processing
            if demo == "facilities" { state.imported = [.overturePlaces] }
            goal = ["processing": "How steep is each km of the High Route?", "terrain": "Build a print-quality terrain",
                    "viewshed": "What can you see from Corvid Hut?", "facilities": "Count places within 500 m of the route",
                    "derived": "How steep is each km of the High Route?"][demo]!
            let (r, tweak) = Recipe.interpret(goal)
            recipe = r; tweak(&params); draftedFrom = goal
            if demo == "terrain" { refreshPreview() } else { result = Processor.run(r, params, route: state.route) }
            if demo == "derived" { addResultToMap() }
        case "refresh":
            state.imported = [.overtureRoads, .overtureBuildings, .overturePlaces]
            selection = .overturePlaces
            refreshSource = .placesSource
        case "elevation":
            workspace = .catalog; collection = .elevation; selectedDataset = "copernicus.glo30"
        case "connect":
            workspace = .catalog; collection = .elevation; selectedDataset = "opentopography.srtmgl1"
            connectFor = "opentopography.srtmgl1"; demoKeyFilled = true
        case "local":
            workspace = .catalog; collection = .local; selectedDataset = "local.huts"
        case "imported":
            state.imported = [.overtureRoads, .overtureBuildings, .overturePlaces]
            selection = .overturePlaces
        case "layout":
            workspace = .layout
        case "frame":
            workspace = .layout
            layoutSelection = "main"
            frameContents = "main"
        case "legend":
            workspace = .layout
            state.imported = [.overturePlaces]
            layoutSelection = "legend"
            layoutState.legendOverrides = ["steep": "Steep (guides' rule)"]
        case "preflight":
            workspace = .layout
            inspectorTab = 1
        case "proof":
            workspace = .layout
            inspectorTab = 2
            proof.on = true
        case "export":
            workspace = .layout
            showExport = true
        case "freeze":
            showFreeze = true
        default: break
        }
    }

    // MARK: Derived state

    var layerList: [LayerID] { state.imported.reversed() + LayerID.baseLayers }
    var sourceList: [LayerID] { LayerID.baseSources + state.imported.compactMap(\.source) }

    var proposal: Proposal? {
        if case .proposal(let p) = phase { return p }
        return nil
    }

    var isStale: Bool {
        guard let p = proposal else { return false }
        return p.base != state
    }

    var isPreviewing: Bool { proposal != nil && showAfter && !isStale }
    var displayed: MapState { isPreviewing ? proposal!.after : state }

    var isBusy: Bool {
        if case .thinking = phase { return true }
        return false
    }

    var isEditingNodes: Bool { selection == .trail && (tool == .direct || tool == .pen) }

    var canUndo: Bool { !undoStack.isEmpty }
    var canRedo: Bool { !redoStack.isEmpty }
    var undoTitle: String { undoStack.last.map { "Undo \($0.label)" } ?? "Undo" }
    var redoTitle: String { redoStack.last.map { "Redo \($0.label)" } ?? "Redo" }

    // MARK: Direct editing

    func edit(_ label: String, _ change: (inout MapState) -> Void) {
        var next = state
        change(&next)
        guard next != state else { return }
        let now = Date()
        if let last = lastEdit, last.label == label, now.timeIntervalSince(last.at) < 1.5 {
            if let i = history.indices.last { history[i].date = now }
        } else {
            push(label)
            history.append(HistoryEntry(actor: .you, title: label, detail: selection?.name ?? "Map", date: now))
        }
        lastEdit = (label, now)
        state = next
    }

    func binding<T: Equatable>(_ label: String, _ keyPath: WritableKeyPath<MapState, T>) -> Binding<T> {
        Binding(get: { self.state[keyPath: keyPath] },
                set: { value in self.edit(label) { $0[keyPath: keyPath] = value } })
    }

    /// One command per discrete geometry operation.
    func routeCommand(_ label: String, _ change: (inout RoutePath) -> Void) {
        lastEdit = nil
        edit(label) { change(&$0.route) }
        lastEdit = nil
    }

    // Pointer gestures commit once on release; cancelling restores the pre-gesture state.
    private var gestureBase: MapState?

    func beginGesture(_ label: String) {
        gesture = (label, false)
        gestureBase = state
    }

    func updateGesture(_ change: (inout RoutePath) -> Void) {
        guard var g = gesture else { return }
        if !g.pushed { push(g.label); g.pushed = true; gesture = g }
        change(&state.route)
    }

    func endGesture() {
        if let g = gesture, g.pushed {
            history.append(HistoryEntry(actor: .you, title: g.label, detail: "High Route · anchor \((selectedNode ?? 0) + 1)", date: .now))
        }
        gesture = nil; gestureBase = nil; snapPoint = nil; lastEdit = nil
    }

    func cancelGesture() {
        if let g = gesture, g.pushed, let base = gestureBase {
            state = base
            _ = undoStack.popLast()
        }
        gesture = nil; gestureBase = nil; snapPoint = nil
    }

    func toggleVisibility(_ id: LayerID) {
        push(hidden.contains(id) ? "Show \(id.name)" : "Hide \(id.name)")
        if hidden.contains(id) { hidden.remove(id) } else { hidden.insert(id) }
        lastEdit = nil
    }

    func toggleLock(_ id: LayerID) {
        if locked.contains(id) { locked.remove(id) } else { locked.insert(id) }
    }

    func push(_ label: String) {
        undoStack.append(Snapshot(state: state, hidden: hidden, layout: layoutState, label: label))
        redoStack.removeAll()
    }

    func undo() {
        guard let s = undoStack.popLast() else { return }
        redoStack.append(Snapshot(state: state, hidden: hidden, layout: layoutState, label: s.label))
        state = s.state; hidden = s.hidden; layoutState = s.layout; lastEdit = nil
        clampNodeSelection()
        if let sel = selection, sel.isImported, !state.imported.contains(sel) { selection = nil }
        flash("Undid \(s.label)")
    }

    func redo() {
        guard let s = redoStack.popLast() else { return }
        undoStack.append(Snapshot(state: state, hidden: hidden, layout: layoutState, label: s.label))
        state = s.state; hidden = s.hidden; layoutState = s.layout; lastEdit = nil
        clampNodeSelection()
        flash("Redid \(s.label)")
    }

    func clampNodeSelection() {
        if let n = selectedNode, n >= state.route.nodeCount { selectedNode = state.route.nodeCount - 1 }
    }

    func flash(_ message: String) {
        toastTask?.cancel()
        withAnimation(.snappy) { toast = message }
        toastTask = Task {
            try? await Task.sleep(for: .seconds(2.8))
            guard !Task.isCancelled else { return }
            withAnimation(.snappy) { self.toast = nil }
        }
    }

    // MARK: Assistant

    func focusComposer(prefill: String? = nil) {
        workspace = .map
        if let prefill { composerText = prefill }
        composerFocusRequest += 1
    }

    func ask(_ request: String) {
        composerText = request
        submit()
    }

    func submit() {
        let request = composerText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !request.isEmpty, !isBusy else { return }
        composerText = ""
        if Planner.isDataRequest(request) {
            openCatalog(query: request)
            return
        }
        if Planner.isAnalysisRequest(request) {
            openProcessing(goal: request)
            return
        }
        run(request, allowLabels: false)
    }

    func answer(allow: Bool) {
        guard case .question(let q) = phase else { return }
        if allow {
            run(q.request, allowLabels: true)
        } else {
            withAnimation(.snappy) { phase = .idle }
            flash("Labels stay protected — nothing changed")
        }
    }

    func reprepare() {
        guard let p = proposal else { return }
        run(p.request, allowLabels: p.touches.contains(.peakLabels))
    }

    func stop() {
        guard isBusy else { return }
        work?.cancel()
        withAnimation(.snappy) { phase = .idle }
        flash("Stopped — the map was not changed")
    }

    func discard() {
        guard proposal != nil else { return }
        withAnimation(.snappy) { phase = .idle; showAfter = true }
    }

    func apply() {
        guard let p = proposal, !isStale else { return }
        push("Assistant: \(p.title)")
        lastEdit = nil
        history.append(HistoryEntry(actor: .assistant, title: p.title,
                                    detail: "\(p.changes.count) changes · “\(p.request)”", date: .now))
        withAnimation(.smooth) {
            state = p.after
            phase = .idle
            showAfter = true
        }
        clampNodeSelection()
        flash("Applied as one step · ⌘Z to undo")
    }

    private func run(_ request: String, allowLabels: Bool) {
        work?.cancel()
        let plan = Planner.plan(request, selection: selection, base: state, locked: locked, allowLabels: allowLabels)
        withAnimation(.snappy) { phase = .thinking(request: request, steps: plan.steps, completed: 0); cardHidden = false }
        work = Task {
            for k in 1...plan.steps.count {
                try? await Task.sleep(for: .milliseconds(Int.random(in: 550...900)))
                guard !Task.isCancelled else { return }
                withAnimation(.snappy) { self.phase = .thinking(request: request, steps: plan.steps, completed: k) }
            }
            try? await Task.sleep(for: .milliseconds(350))
            guard !Task.isCancelled else { return }
            withAnimation(.smooth) {
                self.showAfter = true
                self.phase = plan.outcome
            }
        }
    }

    // MARK: Catalog

    func openCatalog(query: String? = nil) {
        withAnimation(.snappy) { workspace = .catalog }
        if let query {
            catalogQuery = query
            searchCatalog()
        }
    }

    func searchCatalog() {
        let q = catalogQuery.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !q.isEmpty else { interpretation = nil; return }
        interpreting = true
        collection = .suggested
        Task {
            try? await Task.sleep(for: .milliseconds(700))
            withAnimation(.snappy) {
                self.interpretation = Interpretation.make(for: q)
                self.interpreting = false
                self.selectedDataset = self.interpretation?.ranked.first ?? self.selectedDataset
                if let a = self.interpretation?.area { self.area = a }
            }
        }
    }

    func startFetch(_ d: Dataset) {
        guard fetch == nil, let layer = d.layer else { return }
        if state.imported.contains(layer) {
            flash("\(layer.name) is already in this map")
            return
        }
        let stages = Catalog.stages(for: d)
        fetch = FetchJob(dataset: d, stages: stages, stage: 0, fraction: 0)
        fetchTask = Task {
            for k in 0..<stages.count {
                guard !Task.isCancelled else { return }
                withAnimation(.snappy) { self.fetch?.stage = k }
                if k == 2 {
                    for f in stride(from: 0.1, through: 1.0, by: 0.1) {
                        try? await Task.sleep(for: .milliseconds(180))
                        guard !Task.isCancelled else { return }
                        withAnimation(.linear(duration: 0.18)) { self.fetch?.fraction = f }
                    }
                } else {
                    try? await Task.sleep(for: .milliseconds(Int.random(in: 450...750)))
                }
            }
            guard !Task.isCancelled else { return }
            self.finishFetch(d, layer)
        }
    }

    private func finishFetch(_ d: Dataset, _ layer: LayerID) {
        push("Add \(layer.name)")
        lastEdit = nil
        history.append(HistoryEntry(actor: .network, title: "Added \(layer.name)",
                                    detail: "\(d.provider) · \(d.estimate) · release \(Overture.release)", date: .now))
        withAnimation(.smooth) {
            state.imported.append(layer)
            fetch = nil
            workspace = .map
            selection = layer
            tool = .select
        }
        flash("Added \(layer.name) · ⌘Z removes the layer; the download stays in the project")
    }

    func applyRefresh(keepEdits: Bool) {
        guard let source = refreshSource else { return }
        let layer: LayerID = source == .placesSource ? .overturePlaces : source == .buildingsSource ? .overtureBuildings : .overtureRoads
        push("Refresh \(layer.name)")
        lastEdit = nil
        history.append(HistoryEntry(actor: .network, title: "Refreshed \(layer.name)",
                                    detail: "Overture 2026-10-15.0 · +2 −1 ~4 · " + (keepEdits ? "your edits kept" : "new values taken"), date: .now))
        refreshSource = nil
        flash("Refreshed \(layer.name) · ⌘Z restores the previous snapshot")
    }

    func cancelFetch() {
        guard let f = fetch else { return }
        fetchTask?.cancel()
        withAnimation(.snappy) { fetch = nil }
        flash(f.fraction > 0
              ? "Canceled — nothing was added. \(f.receivedKB) KB already received was discarded."
              : "Canceled — nothing was downloaded or added.")
    }

    // MARK: Layout and production (M5)

    /// One undo step per layout edit, same contract as map edits (#61/#383).
    func layoutEdit(_ label: String, _ change: (inout LayoutState) -> Void) {
        var next = layoutState
        change(&next)
        guard next != layoutState else { return }
        push(label)
        lastEdit = nil
        history.append(HistoryEntry(actor: .you, title: label, detail: layoutState.page.name, date: .now))
        layoutState = next
    }

    func beginLayoutGesture(_ label: String) {
        layoutGesture = (label, false)
        layoutGestureBase = layoutState
    }

    func updateLayoutGesture(_ change: (inout LayoutPage) -> Void) {
        guard var g = layoutGesture else { return }
        if !g.pushed { push(g.label); g.pushed = true; layoutGesture = g }
        change(&layoutState.pages[layoutState.selectedPage])
    }

    func endLayoutGesture() {
        if let g = layoutGesture, g.pushed {
            history.append(HistoryEntry(actor: .you, title: g.label, detail: layoutState.page.name, date: .now))
        }
        layoutGesture = nil; layoutGestureBase = nil
    }

    /// A preflight remedy is a real document edit: undoable, and the finding clears
    /// because the list is re-evaluated from state — never hidden (#382).
    func applyPreflightFix(_ d: Diagnostic) {
        switch d.id {
        case "BLEED-01": layoutEdit("Set Bleed to 3 mm") { $0.pages[0].bleedMM = 3 }
        case "FONT-01": layoutEdit("Use Helvetica Neue for Title") { $0.fontFixed = true }
        case "TXT-01": layoutEdit("Expand Text Box") { s in
            if let i = s.pages[0].items.firstIndex(where: { $0.id == "note" }) {
                s.pages[0].items[i].rect.size.height += 0.05
                s.pages[0].items[i].overset = false
            }
        }
        case "CLR-01": layoutEdit("Map Spot to Process in Preset") { $0.spotMappedToProcess = true }
        default: break
        }
        flash("Applied — preflight re-evaluated the document")
    }

    func startExport(preset: String) {
        guard export == nil else { return }
        showExport = false
        let stages = ["Prepare immutable snapshot · r7",
                      "Revalidate preflight",
                      "Render page 1 of 2 · A2 at 300 ppi",
                      "Render page 2 of 2",
                      "Write PDF to a staged file",
                      "Validate boxes, fonts and output intent"]
        export = ExportJob(preset: preset, stages: stages, stage: 0, fraction: 0)
        exportTask = Task {
            for k in 0..<stages.count {
                withAnimation(.snappy) { self.export?.stage = k }
                try? await Task.sleep(for: .milliseconds(Int.random(in: 500...850)))
                guard !Task.isCancelled else { return }
            }
            guard !Task.isCancelled else { return }
            withAnimation(.smooth) { self.export = nil }
            history.append(HistoryEntry(actor: .export, title: "Exported \(preset)",
                                        detail: "2 pages · validated · accepted warnings recorded in the report", date: .now))
            flash("Export complete — written atomically; the document was not changed")
        }
    }

    func cancelExport() {
        exportTask?.cancel()
        withAnimation(.snappy) { export = nil }
        flash("Canceled — no file was written and no existing file was replaced")
    }

    /// Insert ▸ Map Frame: a locator preset on the shared source snapshot — suggested
    /// scale, detail groups hidden by override, extent indicator linked (#59/#378).
    func addLocatorFrame() {
        workspace = .layout
        let id = "locator-\(Int(Date().timeIntervalSince1970))"
        layoutEdit("Add Locator Frame") { s in
            guard let main = s.pages[s.selectedPage].items.first(where: { $0.kind == .frame }) else { return }
            let scale = main.scaleDenominator * 10
            let thousands = Int(scale / 1000)
            s.pages[s.selectedPage].items.insert(
                LayoutItem(id: id, kind: .locator, name: "Locator · 1:\(thousands) 000",
                           rect: CGRect(x: 0.68, y: 0.055, width: 0.24, height: 0.155),
                           scaleDenominator: scale, crs: "WGS 84 / Web Mercator",
                           contentZoom: 0.62,
                           hiddenGroups: ["Peak labels", "Contours", "Route artwork"],
                           extentIndicatorFor: main.id),
                at: 1)
        }
        layoutSelection = id
        flash("Locator added — same snapshot, 10× smaller scale, extent indicator linked")
    }

    func freezeRoute(keepOriginal: Bool) {
        showFreeze = false
        push("Freeze High Route to Artwork")
        lastEdit = nil
        history.append(HistoryEntry(actor: .you, title: "Froze High Route to Artwork",
                                    detail: "1 compound path · labels stay editable · live layer \(keepOriginal ? "kept hidden" : "replaced")",
                                    date: .now))
        flash("Frozen as one step · ⌘Z restores the live-only state")
    }
}

// MARK: - Scripted local planner (stands in for the on-device model)

enum Planner {
    struct Plan {
        let steps: [String]
        let outcome: AssistantPhase
    }

    static func isDataRequest(_ request: String) -> Bool {
        let r = request.lowercased()
        return ["find ", "import", "overture", "dataset", "fetch", "download", "add data", "add buildings", "add roads", "add places", "add huts"]
            .contains { r.contains($0) }
    }

    static func isAnalysisRequest(_ request: String) -> Bool {
        let r = request.lowercased()
        return ["how steep", "zonal", "viewshed", "visible from", "can you see", "profile", "statistic", "analy",
                "build a terrain", "build terrain", "slope class", "within 500", "count places"].contains { r.contains($0) }
    }

    static func plan(_ request: String, selection: LayerID?, base: MapState,
                     locked: Set<LayerID>, allowLabels: Bool) -> Plan {
        let r = request.lowercased()
        let context = "Reading context — \(selection?.name ?? "whole map"), 1:25 000 page"
        let protected = locked.filter { !$0.isSource }.map(\.name).sorted()
        let guardStep = protected.isEmpty
            ? "No protected layers"
            : "Keeping protected: \(protected.joined(separator: ", "))"

        // Geometry
        if r.contains("bend") || r.contains("gentl") || r.contains("curve") {
            let after = with(base) { $0.route = RouteOps.gentlerBend($0.route) }
            return Plan(steps: [context, "Finding the sharpest bend — anchor at Corvid Hut", "Keeping both endpoints fixed", "Drafting one geometry change"],
                        outcome: .proposal(Proposal(request: request, title: "Ease the bend at the pass",
                            rationale: "The anchor at Corvid Hut becomes smooth with longer handles. Both adjacent segments change; endpoints and labels do not move.",
                            base: base, after: after, touches: [.trail])))
        }
        if r.contains("generaliz") || r.contains("simplif") || r.contains("50 000") || r.contains("fewer") {
            let after = with(base) { $0.route = RouteOps.generalize($0.route) }
            return Plan(steps: [context, "Ranking anchors by visual contribution", "Checking deviation from trails.gpkg", "Drafting a generalized path"],
                        outcome: .proposal(Proposal(request: request, title: "Generalize the route for 1:50 000",
                            rationale: "Removes the anchors that contribute least at the smaller scale. Deviation from the source rises; it is shown so you can judge it.",
                            base: base, after: after, touches: [.trail])))
        }
        if r.contains("snap") || r.contains("source") || r.contains("align") || r.contains("fit") {
            let after = with(base) { $0.route = RouteOps.fitToSource($0.route) }
            return Plan(steps: [context, "Measuring artwork against trails.gpkg fid 112", "Moving interior anchors onto the source line", "Drafting one geometry change"],
                        outcome: .proposal(Proposal(request: request, title: "Fit the route to its source",
                            rationale: "Interior anchors move onto the surveyed line and handles follow. The source data is not modified.",
                            base: base, after: after, touches: [.trail])))
        }

        // Labels
        if r.contains("label") || r.contains("text") || r.contains("legib") {
            if locked.contains(.peakLabels) && !allowLabels {
                return Plan(steps: [context, "Request affects Peak Labels"],
                            outcome: .question(Question(request: request,
                                text: "Peak Labels are protected manual work. May I change their size and halo for this request only?")))
            }
            let after = with(base) {
                $0.labelSize = min(base.labelSize + 1.5, 16); $0.labelHalo = true
                $0.contourOpacity = min(base.contourOpacity, 0.4)
            }
            return Plan(steps: [context, "Measuring label contrast over relief", "Drafting label changes — positions stay fixed"],
                        outcome: .proposal(Proposal(request: request, title: "Improve label legibility",
                            rationale: "Larger type with a halo separates names from the contours. Label positions you placed by hand are untouched.",
                            base: base, after: after, touches: [.peakLabels, .contours])))
        }

        // Relief
        if r.contains("contour") || r.contains("terrain") || r.contains("relief") || r.contains("shade") {
            let after = with(base) { $0.contourOpacity = 0.28; $0.indexContours = true; $0.hillshade = 1.0 }
            return Plan(steps: [context, guardStep, "Comparing relief against line work", "Drafting 3 changes as one step"],
                        outcome: .proposal(Proposal(request: request, title: "Let the relief carry the terrain",
                            rationale: "Fainter contours with emphasised index lines and stronger shading read as landform first, detail second.",
                            base: base, after: after, touches: [.contours, .hillshade])))
        }

        // Emphasis
        if r.contains("pop") || r.contains("stand") || r.contains("emphas") || r.contains("bold") || r.contains("print") || r.contains("hierarch") {
            let after = with(base) {
                $0.trailColor = Color(red: 0.78, green: 0.25, blue: 0.16)
                $0.trailWidth = max(base.trailWidth, 3.6); $0.trailCasing = true; $0.casingWidth = 1.8
                $0.contourOpacity = min(base.contourOpacity, 0.4)
            }
            return Plan(steps: [context, guardStep, "Checking figure–ground against relief", "Drafting changes as one step"],
                        outcome: .proposal(Proposal(request: request, title: "Bring the High Route forward",
                            rationale: "A warm red on a light casing is the strongest figure on this palette; contours step back to make room.",
                            base: base, after: after, touches: [.trail, .contours])))
        }

        let after = with(base) {
            $0.trailOpacity = 0.72; $0.trailWidth = 2.4
            $0.trailColor = Color(red: 0.24, green: 0.45, blue: 0.48); $0.casingWidth = 1.0
        }
        return Plan(steps: [context, guardStep, "Comparing contrast against relief and contours", "Drafting 4 changes as one step"],
                    outcome: .proposal(Proposal(request: request, title: "Quiet the High Route",
                        rationale: "A slightly thinner, softer line keeps the route legible while the peaks and labels lead the hierarchy.",
                        base: base, after: after, touches: [.trail])))
    }

    private static func with(_ s: MapState, _ f: (inout MapState) -> Void) -> MapState {
        var c = s; f(&c); return c
    }
}

// MARK: - Diffing

func diff(_ a: MapState, _ b: MapState) -> [Change] {
    var out: [Change] = []
    func pct(_ v: Double) -> String { "\(Int((v * 100).rounded()))%" }
    func pt(_ v: Double) -> String { String(format: "%.1f pt", v) }
    func m(_ v: Double) -> String { "\(Int(v.rounded())) m" }
    func onOff(_ v: Bool) -> String { v ? "On" : "Off" }
    if a.trailColor != b.trailColor { out.append(Change(label: "Route color", before: .color(a.trailColor), after: .color(b.trailColor))) }
    if a.trailWidth != b.trailWidth { out.append(Change(label: "Route width", before: .text(pt(a.trailWidth)), after: .text(pt(b.trailWidth)))) }
    if a.trailOpacity != b.trailOpacity { out.append(Change(label: "Route opacity", before: .text(pct(a.trailOpacity)), after: .text(pct(b.trailOpacity)))) }
    if a.trailCasing != b.trailCasing { out.append(Change(label: "Casing", before: .text(onOff(a.trailCasing)), after: .text(onOff(b.trailCasing)))) }
    if a.casingWidth != b.casingWidth { out.append(Change(label: "Casing width", before: .text(pt(a.casingWidth)), after: .text(pt(b.casingWidth)))) }
    if a.route != b.route {
        let ra = a.route, rb = b.route
        if ra.nodeCount != rb.nodeCount {
            out.append(Change(label: "Anchors", before: .text("\(ra.nodeCount)"), after: .text("\(rb.nodeCount)")))
        } else {
            for k in 0..<ra.nodeCount where ra.kinds[k] != rb.kinds[k] {
                out.append(Change(label: "Anchor \(k + 1) type", before: .text(ra.kinds[k].name), after: .text(rb.kinds[k].name)))
            }
            let moved = (0..<ra.nodeCount).filter { Ground.metres(ra.anchor($0), rb.anchor($0)) > 0.5 }.count
            if moved > 0 {
                out.append(Change(label: "Anchors moved", before: .text("—"), after: .text("\(moved) of \(ra.nodeCount)")))
            }
        }
        let endsFixed = ra.anchor(0) == rb.anchor(0) && ra.anchor(ra.nodeCount - 1) == rb.anchor(rb.nodeCount - 1)
        out.append(Change(label: "Endpoints", before: .text(""), after: .text(endsFixed ? "Fixed" : "Moved")))
        out.append(Change(label: "Max deviation from source", before: .text(m(ra.deviationMetres)), after: .text(m(rb.deviationMetres))))
    }
    if a.contourOpacity != b.contourOpacity { out.append(Change(label: "Contour opacity", before: .text(pct(a.contourOpacity)), after: .text(pct(b.contourOpacity)))) }
    if a.indexContours != b.indexContours { out.append(Change(label: "Index contours", before: .text(onOff(a.indexContours)), after: .text(onOff(b.indexContours)))) }
    if a.hillshade != b.hillshade { out.append(Change(label: "Relief intensity", before: .text(pct(a.hillshade)), after: .text(pct(b.hillshade)))) }
    if a.labelSize != b.labelSize { out.append(Change(label: "Label size", before: .text(pt(a.labelSize)), after: .text(pt(b.labelSize)))) }
    if a.labelHalo != b.labelHalo { out.append(Change(label: "Label halo", before: .text(onOff(a.labelHalo)), after: .text(onOff(b.labelHalo)))) }
    return out
}
