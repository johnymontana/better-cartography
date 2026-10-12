// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Observation

/// Native pointer/tool adapter, bound to one terrain and one artwork. No brush
/// sampling, quantization, projection, graph composition or persistence here.
@MainActor
@Observable
final class TerrainBrushController {
    @ObservationIgnored private weak var document: MapDocument?
    private(set) var layerID: String?
    private(set) var artworks: [TerrainRetouchLayerSpec] = []
    private(set) var shadeNodes: [TerrainEditorNodeSummarySpec] = []
    private(set) var selectedArtworkID = ""
    var selectedShadeID = ""
    var mode: TerrainBrushModeSpec = .lighten
    private(set) var armed = false
    private(set) var locked = false
    private(set) var comparing = false
    var radius = 100.0
    var hardness = 0.5
    var strength = 0.25
    var error: String?
    let stroke = TerrainStrokeDraft()
    let request = MetadataRequest()
    @ObservationIgnored var activateWindow: (() -> Void)?
    @ObservationIgnored private let pending = PendingTerrainEdit()
    @ObservationIgnored private let configurationPending = PendingTerrainEdit()
    @ObservationIgnored private var acceptedConfiguration = [100.0, 0.5, 0.25]
    @ObservationIgnored private var gesture: TerrainStrokeHandle?
    @ObservationIgnored private var points: [TerrainMapBrushPointSpec] = []
    @ObservationIgnored private var previewTask: Task<Void, Never>?
    @ObservationIgnored private var strokeMode: TerrainBrushModeSpec = .lighten
    @ObservationIgnored private var strokeConfiguration = [100.0, 0.5, 0.25]

    @ObservationIgnored lazy var optionsDraft = TerrainEditDraft(
        register: { [weak self] in self?.registerConfiguration() },
        validate: { [weak self] in try self?.validateConfiguration() }, preview: {},
        commit: { [weak self] in
            guard let self else { return }
            self.acceptedConfiguration = [self.radius, self.hardness, self.strength]
        }, cancel: { [weak self] in
            guard let self else { return }
            self.radius = self.acceptedConfiguration[0]
            self.hardness = self.acceptedConfiguration[1]
            self.strength = self.acceptedConfiguration[2]
        })

    init(document: MapDocument) { self.document = document }
    var title: String { document?.state.layers.first(where: { $0.id == layerID })?.name ?? "Terrain" }
    var selected: TerrainRetouchLayerSpec? { artworks.first { $0.id == selectedArtworkID } }
    var editable: Bool { layerID != nil && !locked && document?.terrainRequests.isClosed == false }
    var messages: [String] {
        TerrainEditorError.distinctMessages([error].compactMap { $0 }
            + optionsDraft.errors.keys.sorted().compactMap { optionsDraft.errors[$0] })
    }

    func open(layerID: String) -> Bool {
        guard let document else { return false }
        do {
            try document.flushPendingDocumentEdits()
            cancelStroke()
            self.layerID = layerID
            selectedArtworkID = ""
            error = nil
            refresh()
            return true
        } catch { report(error); return false }
    }

    func refresh() {
        guard let document, let layerID, !document.terrainRequests.isClosed else { return }
        locked = document.isLocked || document.state.isLocked(layerID)
        if locked { cancelStroke(); setArmed(false) }
        do {
            artworks = try document.engine.terrainRetouchLayers(layer: layerID)
            shadeNodes = try document.engine.terrainEditorNodeSummaries(layerId: layerID)
                .filter { $0.outputType == .scalarShade }
            comparing = try document.engine.terrainComparingOriginal(layerId: layerID)
            if !artworks.contains(where: { $0.id == selectedArtworkID }) {
                cancelStroke()
                selectedArtworkID = artworks.first?.id ?? ""
                resetMode()
            }
            if !shadeNodes.contains(where: { $0.id == selectedShadeID }) {
                selectedShadeID = shadeNodes.last?.id ?? ""
            }
            if selected?.enabled == false { cancelStroke(); setArmed(false) }
        } catch { cancelStroke(); setArmed(false); self.error = TerrainEditorError.message(error) }
    }

    func selectArtwork(_ id: String) {
        guard !stroke.isPending else { return }
        selectedArtworkID = id
        resetMode()
    }

    private func resetMode() { mode = selected?.kind == .mask ? .paintMask : .lighten }

    private func permission() throws -> MapDocument {
        guard let document, let layerID, !document.terrainRequests.isClosed else {
            throw TerrainDraftError.message("This terrain document is closed.")
        }
        guard !document.isLocked, !document.state.isLocked(layerID) else {
            throw TerrainDraftError.message("Unlock the terrain layer and document before retouching.")
        }
        try document.engine.setTerrainWritable(writable: true)
        return document
    }

    private func registerConfiguration() {
        guard let document else { return }
        configurationPending.set(in: document.terrainEdits, validate: { [weak self] in
            guard let self else { return }
            do { try self.optionsDraft.validate() }
            catch { self.activateWindow?(); throw error }
        }, commit: { [weak self] in try self?.optionsDraft.accept() },
        discard: { [weak self] in self?.optionsDraft.discard() })
    }

    func validateConfiguration() throws {
        let document = try permission()
        try document.engine.validateTerrainBrush(radiusM: radius, hardness: hardness, strength: strength)
    }

    func addArtwork(kind: TerrainRetouchKindSpec) {
        do {
            let document = try permission()
            try document.flushPendingDocumentEdits()
            guard let layerID else { return }
            let input: TerrainInputSpec? = kind == .shade && !selectedShadeID.isEmpty
                ? .node(id: selectedShadeID) : nil
            let id = try document.engine.addTerrainRetouch(layer: layerID, kind: kind, shade: input)
            document.registerEngineUndo(actionName: "Add terrain retouch")
            selectedArtworkID = id
            document.changed()
            refresh()
            resetMode()
            error = nil
        } catch { report(error) }
    }

    func setEnabled(_ enabled: Bool) {
        mutate("Enable terrain retouch") { document, layer, edits in
            try document.engine.setTerrainRetouchEnabled(layer: layer, edits: edits, enabled: enabled)
        }
    }
    func resetArtwork() {
        mutate("Reset terrain retouch") { document, layer, edits in
            try document.engine.resetTerrainRetouch(layer: layer, edits: edits)
        }
    }
    private func mutate(_ name: String, action: (MapDocument, String, String) throws -> Bool) {
        do {
            let document = try permission()
            try document.flushPendingDocumentEdits()
            guard let layerID, selected != nil else { return }
            if try action(document, layerID, selectedArtworkID) {
                document.registerEngineUndo(actionName: name)
                document.changed()
            }
            error = nil
            refresh()
        } catch { report(error) }
    }
    func compare(_ enabled: Bool) {
        do {
            let document = try permission()
            try document.flushPendingDocumentEdits()
            guard let layerID else { return }
            if try document.engine.setTerrainCompareWithoutRetouch(layer: layerID, enabled: enabled) {
                document.changed()
            }
            comparing = enabled
            if enabled { setArmed(false) }
            error = nil
        } catch { report(error) }
    }

    func setArmed(_ enabled: Bool) {
        if !enabled { cancelStroke() }
        armed = enabled && editable && selected?.enabled == true
        document?.windowControllers.compactMap { $0 as? MapWindowController }
            .forEach { $0.setTerrainBrushMode(armed) }
    }

    func arm() {
        do {
            let document = try permission()
            try document.flushPendingDocumentEdits()
            try validateConfiguration()
            comparing = false
            guard selected?.enabled == true else {
                throw TerrainDraftError.message("Create or enable retouch artwork before painting.")
            }
            setArmed(true)
            document.windowForSheet?.makeKeyAndOrderFront(nil)
            error = nil
        } catch { report(error) }
    }

    /// Called synchronously by mouseDown, before capturing any worker.
    func begin(at point: TerrainMapBrushPointSpec) -> Bool {
        guard armed, !stroke.isPending else { return false }
        do {
            let document = try permission()
            try document.flushPendingDocumentEdits()
            try validateConfiguration()
            guard let layerID, selected?.enabled == true else { return false }
            gesture = try document.engine.beginTerrainStroke(layer: layerID, edits: selectedArtworkID)
            stroke.begin()
            points = [point]
            strokeMode = mode
            strokeConfiguration = [radius, hardness, strength]
            pending.set(in: document.terrainEdits, validate: { [weak self] in try self?.validateStroke() },
                        commit: { [weak self] in try self?.acceptStroke() },
                        discard: { [weak self] in self?.discardStroke() })
            error = nil
            schedulePreview()
            return true
        } catch { report(error); return false }
    }

    func append(_ point: TerrainMapBrushPointSpec) {
        guard stroke.isDrawing else { return }
        if let last = points.last, last.x == point.x, last.y == point.y { return }
        // The public engine contract admits at most 8192 points. Never silently
        // decimate or accept a truncated path when a pointer stream reaches it.
        guard points.count < 8192 else {
            cancelStroke()
            error = "This stroke exceeded 8192 points and was cancelled. Paint a shorter stroke."
            return
        }
        points.append(point)
        stroke.changed()
        request.cancel()
        schedulePreview()
    }

    func release(at point: TerrainMapBrushPointSpec) {
        guard stroke.isDrawing else { return }
        append(point)
        guard stroke.isPending else { return }
        stroke.released()
        prepareLatest()
    }

    private func schedulePreview() {
        previewTask?.cancel()
        previewTask = Task { [weak self] in
            do { try await Task.sleep(for: .milliseconds(80)) } catch { return }
            guard let self, self.stroke.isDrawing else { return }
            self.prepareLatest()
        }
    }

    func retryStroke() {
        guard stroke.isPending, !stroke.isDrawing else { return }
        prepareLatest()
    }

    private func prepareLatest() {
        previewTask?.cancel()
        previewTask = nil
        request.cancel()
        guard stroke.isPending, let gesture else { return }
        let revision = stroke.preparing()
        do {
            let document = try permission()
            let control = try TerrainStrokeControl()
            let path = TerrainBrushPathSpec(mode: strokeMode, radiusM: strokeConfiguration[0],
                hardness: strokeConfiguration[1], strength: strokeConfiguration[2], points: points)
            let capture = try document.engine.captureTerrainBrushPath(gesture: gesture, path: path, control: control)
            guard document.terrainRequests.register(request) else {
                control.cancel()
                throw TerrainDraftError.message("This terrain document is closed.")
            }
            request.start(cancelPreparation: { control.cancel() }, prepare: { try capture.prepare() },
                          apply: { [weak self] prepared in
                guard let self, self.stroke.isPending, self.stroke.revision == revision else { return }
                let document = try self.permission()
                try document.engine.previewTerrainStroke(prepared: prepared)
                guard self.stroke.completed(revision) else { return }
                document.changed()
                if !self.stroke.isDrawing { try self.pending.acceptCurrent() }
            }, failure: { [weak self] error in
                guard let self else { return }
                self.stroke.failed(revision)
                self.report(error)
            })
        } catch { stroke.failed(revision); report(error) }
    }

    private func validateStroke() throws {
        do {
            try stroke.validate()
            let document = try permission()
            guard let gesture else { throw TerrainDraftError.message("This stroke has ended. Cancel it and try again.") }
            try document.engine.validateTerrainStroke(gesture: gesture)
        } catch { report(error); throw TerrainEditorError.presentable(error) }
    }

    private func acceptStroke() throws {
        try validateStroke()
        let document = try permission()
        guard let gesture else { return }
        if try document.engine.commitTerrainStroke(gesture: gesture) {
            document.registerEngineUndo(actionName: "Retouch terrain")
        }
        self.gesture = nil
        pending.clear()
        stroke.clear()
        points.removeAll(keepingCapacity: false)
        error = nil
        document.changed()
        refresh()
    }

    private func discardStroke() {
        previewTask?.cancel()
        previewTask = nil
        request.cancel()
        if let gesture, let document { try? document.engine.cancelTerrainStroke(gesture: gesture) }
        gesture = nil
        stroke.clear()
        points.removeAll(keepingCapacity: false)
        document?.changed()
    }
    func cancelStroke() { if pending.isPending { pending.cancel() } }
    func cancelEdits() {
        cancelStroke()
        configurationPending.cancel()
        if comparing, let document, let layerID {
            _ = try? document.engine.setTerrainCompareWithoutRetouch(layer: layerID, enabled: false)
            document.changed()
        }
        comparing = false
        error = nil
    }
    func shutdown() {
        cancelEdits()
        setArmed(false)
        request.cancel()
        activateWindow = nil
    }
    func flush() -> Bool {
        do { try document?.flushPendingDocumentEdits(); comparing = false; return true }
        catch { report(error); return false }
    }
    func restoreRejectedFocusAfterSheet() {
        if configurationPending.isPending && optionsDraft.restoreRejectedFocusAfterSheet() { activateWindow?() }
    }
    private func report(_ error: Error) {
        self.error = TerrainEditorError.message(error)
        activateWindow?()
    }
}
