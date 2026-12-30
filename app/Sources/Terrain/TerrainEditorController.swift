// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Observation

struct TerrainEditorNodeRow: Identifiable {
    let id: String
    let title: String
    let operationKey: String
    let algorithm: String
    let type: TerrainValueTypeSpec
    let enabled: Bool

    // Presets can reuse a node UUID for a different operation. Parameters and
    // enabled/order state are deliberately absent so typing keeps its controls.
    var detailIdentity: [String] { [id, operationKey, algorithm] }
}

/// MainActor presentation adapter. Graph construction, defaults, validation,
/// compatibility, comparison and render cancellation all remain in the engine.
@MainActor
@Observable
final class TerrainEditorController {
    @ObservationIgnored private weak var document: MapDocument?
    let layerID: String
    var summary: TerrainSummarySpec?
    var pipeline: TerrainPipelineSpec?
    var scale = 25_000.0
    var catalog: [TerrainCatalogEntrySpec] = []
    var rows: [TerrainEditorNodeRow] = []
    var nodeSummaries: [TerrainEditorNodeSummarySpec] = []
    var selectedNode: String?
    var parameters: [TerrainParameterSpec] = []
    var ports: [TerrainNodePortSpec] = []
    var effectiveDetails: [String] = []
    var builtins: [TerrainPresetSpec] = []
    var presets: [TerrainPresetSpec] = []
    var error: String?
    var sourceStatus: String?
    var comparing = false
    var locked = false
    var unavailable = false
    let sourceRequest = MetadataRequest()
    @ObservationIgnored private let pending = PendingTerrainEdit()
    @ObservationIgnored private var token: TerrainEditHandle?
    @ObservationIgnored private var activationError: Error?
    @ObservationIgnored private var baseline: TerrainEditorBaselineHandle?
    @ObservationIgnored private var committedPipeline: TerrainPipelineSpec?
    @ObservationIgnored private var committedScale: Double?
    @ObservationIgnored private var shuttingDown = false
    @ObservationIgnored var activateWindow: (() -> Void)?
    @ObservationIgnored var restoreCompositionFocus: (() -> Void)?

    @ObservationIgnored lazy var draft = TerrainEditDraft(
        register: { [weak self] in self?.registerDraft() },
        validate: { [weak self] in try self?.validateCandidate() },
        preview: { [weak self] in try self?.previewCandidate() },
        commit: { [weak self] in try self?.commitCandidate() },
        cancel: { [weak self] in self?.discardCandidate() })

    init(document: MapDocument, layerID: String) {
        self.document = document
        self.layerID = layerID
        reload()
    }

    var title: String { document?.state.layers.first(where: { $0.id == layerID })?.name ?? "Terrain" }
    var selected: TerrainNodeSpec? { pipeline?.nodes.first(where: { $0.id == selectedNode }) }
    var messages: [String] {
        TerrainEditorError.distinctMessages([error].compactMap { $0 }
            + draft.errors.keys.sorted().compactMap { draft.errors[$0] })
    }
    var editable: Bool { !locked && !unavailable && !comparing && !shuttingDown }
    var vectorLayers: [LayerSummary] { document?.state.layers.filter { $0.kind == "vector" } ?? [] }

    func renderAction(_ status: TerrainRenderStatusSpec, retry: Bool) {
        guard let document else { return }
        do {
            let changed = retry
                ? try document.engine.retryTerrainRender(layerId: layerID, requestId: status.requestId)
                : try document.engine.cancelTerrainRender(layerId: layerID, requestId: status.requestId)
            if changed { document.changed() }
            document.state.updateTerrainRenderStatus(try document.engine.terrainRenderStatus())
        } catch { self.error = TerrainEditorError.message(error) }
    }

    func refreshAfterDocumentChange() {
        guard let document, !shuttingDown else { return }
        locked = document.isLocked || document.state.isLocked(layerID)
        do {
            let current = try document.engine.terrainPipeline(layerId: layerID)
            let freshSummary = try document.engine.terrainSummary(layerId: layerID)
            comparing = try document.engine.terrainComparingOriginal(layerId: layerID)
            if locked || current != committedPipeline || freshSummary.mapScaleDenominator != committedScale {
                let hadDraft = draft.isDirty
                pending.cancel()
                reload()
                if hadDraft { error = "The terrain changed or became locked. The uncommitted edit was cancelled; review the current settings." }
            } else {
                summary = freshSummary
                presets = try document.engine.terrainUserPresets()
            }
        } catch {
            gestureActive = false
            pending.cancel()
            draft.clear()
            sourceRequest.cancel()
            endLightRequest()
            unavailable = true
            self.error = TerrainEditorError.message(error)
        }
    }

    func reload() {
        gestureActive = false
        endLightRequest()
        guard let document, !shuttingDown else { return }
        // A clean focused field may outlive its accepted/autosaved draft.
        // Explicit reload also retires that presentation and its callbacks,
        // even when pending.cancel() has no remaining registration to cancel.
        pending.cancel()
        draft.clear()
        do {
            locked = document.isLocked || document.state.isLocked(layerID)
            summary = try document.engine.terrainSummary(layerId: layerID)
            nodeSummaries = try document.engine.terrainEditorNodeSummaries(layerId: layerID)
            catalog = try document.engine.terrainOperationCatalog()
            do { pipeline = try document.engine.terrainPipeline(layerId: layerID) }
            catch {
                pipeline = nil
                committedPipeline = nil
                unavailable = true
                rows = nodeSummaries.enumerated().map { index, node in
                    TerrainEditorNodeRow(id: node.id, title: "\(index + 1). \(node.title)",
                                         operationKey: node.key, algorithm: node.algorithmId,
                                         type: node.outputType, enabled: node.enabled)
                }
                selectedNode = rows.first?.id
                self.error = TerrainEditorError.message(error)
                return
            }
            committedPipeline = pipeline
            scale = summary?.mapScaleDenominator ?? 25_000
            committedScale = summary?.mapScaleDenominator
            builtins = try document.engine.builtinTerrainPresets()
            presets = try document.engine.terrainUserPresets()
            if baseline == nil { baseline = try document.engine.captureTerrainEditorBaseline(layerId: layerID) }
            comparing = try document.engine.terrainComparingOriginal(layerId: layerID)
            unavailable = false
            refreshRows()
        } catch { self.error = TerrainEditorError.message(error) }
    }

    // A quality-only request is transient and never registers Undo. Retire it
    // before starting a draft, on a baseline change, or when leaving the board.
    @ObservationIgnored private var lightRequest: TerrainEditHandle?
    private(set) var previewingLight = false
    private(set) var gestureActive = false
    private(set) var lightNodes: Set<String> = []
    var lightRows: [TerrainEditorNodeRow] {
        rows.filter { lightNodes.contains($0.id) || ["levels_v1", "curve_v1"].contains($0.operationKey) }
    }
    private var initialLights: [String: TerrainNodeSpec] = [:]

    func prepareLight() {
        guard let nodes = pipeline?.nodes else { return }
        for node in nodes where initialLights[node.id] == nil {
            initialLights[node.id] = node
        }
        guard let engine = document?.engine else { return }
        func first(with key: String) -> String? {
            nodes.first { node in
                node.enabled && (try? engine.terrainNodeParameters(node: node).contains { $0.key == key }) == true
            }?.id
        }
        lightNodes = Set(nodes.compactMap { node in
            let settings = try? engine.terrainNodeParameters(node: node)
            return settings?.contains { ["azimuth_deg", "altitude_deg"].contains($0.key) } == true ? node.id : nil
        })
        if let id = first(with: "azimuth_deg") ?? first(with: "altitude_deg") ?? lightRows.first?.id {
            selectedNode = id
            refreshRows()
        } else {
            selectedNode = nil
        }
    }

    func requestLightPreview(_ enabled: Bool) {
        guard enabled != previewingLight else { return }
        if !enabled { endLightRequest(); return }
        guard editable, !draft.isDirty, let baseline, let committedPipeline, let committedScale else {
            error = "Finish the edit and verify the terrain grid and scale before previewing."
            return
        }
        do {
            let document = try permission()
            let request = try document.engine.beginTerrainEditorEdit(baseline: baseline,
                expectedPipeline: committedPipeline, expectedMapScaleDenominator: committedScale)
            do {
                try document.engine.previewTerrainCandidate(edit: request, pipeline: committedPipeline,
                    mapScaleDenominator: committedScale)
            } catch {
                try? document.engine.cancelTerrainEdit(edit: request)
                throw error
            }
            lightRequest = request
            previewingLight = true
            error = nil
            document.changed()
        } catch { self.error = TerrainEditorError.message(error) }
    }

    private func endLightRequest() {
        guard let request = lightRequest else { return }
        lightRequest = nil
        previewingLight = false
        guard let document, !document.terrainRequests.isClosed else { return }
        do { try document.engine.cancelTerrainEdit(edit: request) }
        catch { self.error = TerrainEditorError.message(error) }
        document.changed()
    }

    func makeDirectional(_ expected: TerrainNodeSpec) {
        guard selected == expected, !draft.isDirty, expected.enabled,
              case let .multidirectional(input, _, altitude, z) = expected.operation else { return }
        if structural({
            let document = try permission()
            guard selected == expected, var pipeline, let index = pipeline.nodes.firstIndex(of: expected) else {
                throw TerrainDraftError.message("The operation changed. Choose the shade again.")
            }
            let base = try document.engine.defaultTerrainNode(key: "classic",
                bindings: [TerrainPortBindingSpec(key: "elevation", input: input)], polygonLayer: nil)
            guard case let .classic(_, algorithm, angle, _, _) = base.operation else {
                throw TerrainDraftError.message("Classic shading is unavailable.")
            }
            pipeline.nodes[index].operation = .classic(elevation: input, algorithm: algorithm, azimuthDeg: angle,
                                                        altitudeDeg: altitude, zFactor: z)
            self.pipeline = pipeline
        }), let selected {
            initialLights[selected.id] = selected
        }
    }

    func canRestoreLight(_ node: TerrainNodeSpec) -> Bool {
        guard let original = initialLights[node.id], node.enabled,
              let engine = document?.engine,
              (try? engine.terrainOperationKey(node: node)) == (try? engine.terrainOperationKey(node: original)),
              let values = try? engine.terrainNodeParameters(node: original) else { return false }
        return values.contains { value in
            ["azimuth_deg", "altitude_deg"].contains(value.key)
                && parameters.contains { $0.key == value.key && $0.value != value.value }
        }
    }

    func restoreLight(_ expected: TerrainNodeSpec) {
        guard selected == expected, !draft.isDirty, let original = initialLights[expected.id],
              canRestoreLight(expected) else { return }
        _ = structural {
            let document = try permission()
            guard selected == expected else { throw TerrainDraftError.message("Choose the current shade again.") }
            for value in try document.engine.terrainNodeParameters(node: original)
                where ["azimuth_deg", "altitude_deg"].contains(value.key) {
                try update(value.key, value: value.value)
            }
        }
    }

    private func registerDraft() {
        endLightRequest()
        guard let document, !shuttingDown else { return }
        pending.set(in: document.terrainEdits,
                    validate: { [weak self] in
                        guard let self else { return }
                        guard !self.gestureActive else {
                            throw TerrainDraftError.message("Release the control or press Escape before saving.")
                        }
                        do { try self.draft.validate() }
                        catch { self.activateWindow?(); throw error }
                    },
                    commit: { [weak self] in try self?.draft.accept() },
                    discard: { [weak self] in self?.draft.discard() })
        guard token == nil, activationError == nil else { return }
        do {
            _ = try permission()
            guard let baseline, let committedPipeline, let committedScale else {
                throw TerrainDraftError.message("Resolve the terrain source, grid and map scale before editing.")
            }
            token = try document.engine.beginTerrainEditorEdit(baseline: baseline, expectedPipeline: committedPipeline,
                                                               expectedMapScaleDenominator: committedScale)
        } catch {
            activationError = error
            self.error = TerrainEditorError.message(error)
        }
    }

    private func permission() throws -> MapDocument {
        guard let document, !shuttingDown, !document.terrainRequests.isClosed else {
            throw TerrainDraftError.message("This terrain document is closed.")
        }
        guard !document.isLocked, !document.state.isLocked(layerID) else {
            throw TerrainDraftError.message("Unlock the terrain layer and document before editing.")
        }
        try document.engine.setTerrainWritable(writable: true)
        return document
    }

    private func validateCandidate() throws {
        if let activationError { throw activationError }
        let document = try permission()
        guard let pipeline else { throw TerrainDraftError.message("The terrain pipeline is unavailable.") }
        if let token { _ = try document.engine.terrainEditPipeline(edit: token) }
        let diagnostics = try document.engine.terrainEditorDiagnostics(layerId: layerID, pipeline: pipeline,
                                                                       mapScaleDenominator: scale)
        if !diagnostics.isEmpty { throw TerrainDraftError.message(diagnostics.joined(separator: "\n")) }
    }

    private func previewCandidate() throws {
        if let activationError { throw activationError }
        let document = try permission()
        guard let pipeline else { return }
        guard let token else { throw TerrainDraftError.message("This terrain edit has ended. Cancel the draft and try again.") }
        try document.engine.previewTerrainCandidate(edit: token, pipeline: pipeline, mapScaleDenominator: scale)
        // The canvas draws on demand. Publishing the transient engine candidate
        // must request its first frame even when the map has been idle. This
        // refreshes presentation only; the draft still owns acceptance and Undo.
        document.changed()
    }

    private func commitCandidate() throws {
        let document = try permission()
        let admission = try document.beginNativeEngineEdit()
        defer { admission.finish() }
        try previewCandidate()
        guard let token else { return }
        if try document.engine.commitTerrainEdit(edit: token) {
            document.registerEngineUndo(actionName: "Edit terrain")
            committedPipeline = pipeline
            committedScale = scale
            document.changed()
        }
        self.token = nil
        activationError = nil
        pending.clear()
        error = nil
        refreshRows()
    }

    private func discardCandidate() {
        gestureActive = false
        if document?.terrainRequests.isClosed == true {
            token = nil
            baseline = nil
            activationError = nil
            comparing = false
            rows = []; parameters = []; ports = []; effectiveDetails = []
            return
        }
        if let document {
            if let token { try? document.engine.cancelTerrainEdit(edit: token) }
            if let baseline { _ = try? document.engine.setTerrainCompareOriginal(baseline: baseline, enabled: false) }
        }
        token = nil
        activationError = nil
        comparing = false
        pipeline = committedPipeline
        if let committedScale { scale = committedScale }
        refreshRows()
        // Discard/Original cancellation likewise needs a frame to replace the
        // displayed preview with the durable result, without an unrelated pan.
        if let document, !document.terrainRequests.isClosed { document.changed() }
    }

    @discardableResult
    func flush() -> Bool {
        do {
            guard let document else { return false }
            try document.flushPendingDocumentEdits()
            comparing = false
            error = nil
            return true
        } catch { self.error = TerrainEditorError.message(error); return false }
    }

    func cancelDraft() {
        gestureActive = false
        endLightRequest()
        pending.cancel()
        // A comparison has no pending draft, but Escape still returns Current.
        if comparing { discardCandidate() }
        draft.clear()
        error = nil
        if document?.terrainRequests.isClosed == false { reload() }
    }

    func restoreInvalidDraftFocusAfterSheet() {
        guard !shuttingDown, pending.isPending, let document,
              !document.terrainRequests.isClosed,
              draft.restoreRejectedFocusAfterSheet() else { return }
        activateWindow?()
    }

    func compositionDidDismiss() {
        guard !shuttingDown, let document, !document.terrainRequests.isClosed else { return }
        restoreCompositionFocus?()
    }

    func shutdown() {
        endLightRequest()
        guard !shuttingDown else { return }
        cancelDraft()
        sourceRequest.cancel()
        shuttingDown = true
    }

    func select(_ id: String?) {
        guard id != selectedNode else { return }
        guard flush() else { return }
        draft.clear()
        selectedNode = id
        refreshRows()
    }

    func fieldID(_ key: String, suffix: String = "") -> String { "\(selectedNode ?? "terrain"):\(key)\(suffix)" }

    func numberText(_ key: String, value: Double, suffix: String = "") -> String {
        draft.numberText(fieldID(key, suffix: suffix), value: value)
    }

    func number(_ parameter: TerrainParameterSpec, suffix: String = "", text: String,
                value: @escaping (Double) -> TerrainParameterValueSpec) {
        guard editable else { return }
        let id = fieldID(parameter.key, suffix: suffix)
        draft.number(id, title: parameter.title, text: text) { number in
            let proposed = value(number)
            let current = parameters.first(where: { $0.key == parameter.key })?.value ?? parameter.value
            try update(parameter.key, value: Self.mergeNumericComponent(current: current, proposed: proposed, suffix: suffix))
        }
    }

    func parameterText(_ parameter: TerrainParameterSpec, value: String) -> String {
        draft.stringText(fieldID(parameter.key), value: value)
    }
    func parameterText(_ parameter: TerrainParameterSpec, text: String) {
        guard editable else { return }
        draft.string(fieldID(parameter.key), text: text) { try update(parameter.key, value: .text(value: $0)) }
    }

    // Multiple controls may deliver changes before SwiftUI rebuilds its rows.
    // Merge only the edited array component into the latest typed candidate.
    private static func mergeNumericComponent(current: TerrainParameterValueSpec, proposed: TerrainParameterValueSpec,
                                              suffix: String) -> TerrainParameterValueSpec {
        let parts = suffix.split(separator: ".")
        guard let first = parts.first, let index = Int(first) else { return proposed }
        switch (current, proposed) {
        case let (.numbers(existing), .numbers(next)) where existing.indices.contains(index) && next.indices.contains(index):
            var result = existing; result[index] = next[index]; return .numbers(values: result)
        case let (.pairs(existing), .pairs(next)) where existing.indices.contains(index) && next.indices.contains(index):
            var result = existing
            if parts.last == "x" { result[index].first = next[index].first } else { result[index].second = next[index].second }
            return .pairs(values: result)
        case let (.stops(existing), .stops(next)) where existing.indices.contains(index) && next.indices.contains(index):
            var result = existing
            if parts.last == "height" { result[index].elevationM = next[index].elevationM } else { result[index].alpha = next[index].alpha }
            return .stops(values: result)
        default: return proposed
        }
    }

    func parameter(_ parameter: TerrainParameterSpec, value: TerrainParameterValueSpec,
                   finish: Bool = false, replacingFields: Bool = false) {
        guard editable else { return }
        if replacingFields {
            // Table insertion/removal can reuse an index for a different
            // point/stop. Validate the old draft before retiring its fields;
            // invalid text must remain correctable rather than disappear.
            guard flush() else { return }
            draft.clear()
        }
        draft.change(fieldID(parameter.key)) { try update(parameter.key, value: value) }
        if finish { _ = flush() }
    }

    private func update(_ key: String, value: TerrainParameterValueSpec) throws {
        let document = try permission()
        guard let node = selected, var pipeline,
              let index = pipeline.nodes.firstIndex(where: { $0.id == node.id }) else { return }
        pipeline.nodes[index] = try document.engine.updateTerrainNodeParameter(node: node, key: key, value: value)
        self.pipeline = pipeline
        refreshRows()
    }

    func scaleText(_ text: String) {
        guard editable else { return }
        draft.number("map-scale", title: "Map scale denominator", text: text) { self.scale = $0 }
    }

    func gesture(_ active: Bool) {
        guard editable else { return }
        if active {
            guard !gestureActive else { return }
            gestureActive = true
            draft.begin()
        } else if gestureActive {
            gestureActive = false
            _ = flush()
        }
    }

    @discardableResult func interruptGesture() -> Bool {
        guard gestureActive else { return false }
        cancelDraft()
        return true
    }

    private func refreshRows() {
        guard let document, let pipeline else { rows = []; parameters = []; ports = []; return }
        do {
            rows = try pipeline.nodes.enumerated().map { index, node in
                let key = try document.engine.terrainOperationKey(node: node)
                let entry = catalog.first(where: { $0.key == key })
                return TerrainEditorNodeRow(id: node.id, title: "\(index + 1). \(entry?.title ?? key)",
                                            operationKey: key,
                                            algorithm: nodeSummaries.first(where: { $0.id == node.id })?.algorithmId ?? entry?.algorithmId ?? key,
                                            type: entry?.outputType ?? .color, enabled: node.enabled)
            }
            if !rows.contains(where: { $0.id == selectedNode }) { selectedNode = rows.first?.id }
            if let node = selected {
                parameters = try document.engine.terrainNodeParameters(node: node)
                ports = try document.engine.terrainNodePorts(node: node)
                effectiveDetails = try document.engine.terrainNodeEffectiveDetails(layerId: layerID, node: node,
                                                                                    mapScaleDenominator: scale)
            } else { parameters = []; ports = []; effectiveDetails = [] }
        } catch { self.error = TerrainEditorError.message(error) }
    }

    func inputs(_ type: TerrainValueTypeSpec, excluding: String? = nil) -> [(id: String, title: String)] {
        var result: [(String, String)] = type == .elevation ? [("elevation", "Original elevation")] : []
        result += rows.filter { $0.type == type && $0.id != excluding }.map { ($0.id, $0.title) }
        return result
    }

    static func inputID(_ input: TerrainInputSpec?) -> String {
        switch input { case .originalElevation?: "elevation"; case let .node(id)?: id; case nil: "" }
    }
    static func input(_ id: String) -> TerrainInputSpec? {
        id.isEmpty ? nil : id == "elevation" ? .originalElevation : .node(id: id)
    }

    func setPort(_ key: String, id: String) {
        guard editable else { return }
        structural {
            let document = try permission()
            guard let node = selected, var pipeline,
                  let index = pipeline.nodes.firstIndex(where: { $0.id == node.id }) else { return }
            pipeline.nodes[index] = try document.engine.updateTerrainNodePort(node: node, key: key,
                                                                              input: Self.input(id))
            self.pipeline = pipeline
        }
    }

    func setEnabled(_ enabled: Bool, bypass: String? = nil) {
        structural {
            guard var pipeline, let index = pipeline.nodes.firstIndex(where: { $0.id == selectedNode }) else { return }
            pipeline.nodes[index].enabled = enabled
            if let bypass { pipeline.nodes[index].bypass = Self.input(bypass) }
            self.pipeline = pipeline
        }
    }

    func move(_ offset: Int) {
        structural {
            let document = try permission()
            guard let pipeline, let index = pipeline.nodes.firstIndex(where: { $0.id == selectedNode }),
                  pipeline.nodes.indices.contains(index + offset) else { return }
            var order = pipeline.nodes.map(\.id)
            order.swapAt(index, index + offset)
            self.pipeline = try document.engine.reorderTerrainPipeline(pipeline: pipeline, order: order)
        }
    }

    func remove(replacement: String) {
        structural {
            let document = try permission()
            guard let pipeline, let selectedNode else { return }
            self.pipeline = try document.engine.removeTerrainPipelineNode(pipeline: pipeline, node: selectedNode,
                                                                           replacement: Self.input(replacement))
        }
    }

    func setOutput(_ id: String) {
        structural {
            let document = try permission()
            guard let pipeline, let output = Self.input(id) else { return }
            self.pipeline = try document.engine.setTerrainPipelineOutput(pipeline: pipeline, output: output)
        }
    }

    func add(key: String, bindings: [TerrainPortBindingSpec], polygon: String?) {
        structural {
            let document = try permission()
            guard let pipeline else { return }
            let node = try document.engine.defaultTerrainNode(key: key, bindings: bindings, polygonLayer: polygon)
            self.pipeline = try document.engine.insertTerrainPipelineNode(pipeline: pipeline, node: node,
                                                                            index: UInt32(pipeline.nodes.count))
            selectedNode = node.id
        }
    }

    func compose(kind: String, shade: String, polygon: String, filter: String, feather: Double) -> Bool {
        structural {
            let document = try permission()
            guard let pipeline, let shade = Self.input(shade) else {
                throw TerrainDraftError.message("Choose the relief shade to adjust.")
            }
            switch kind {
            case "lake":
                self.pipeline = try document.engine.composeTerrainLakeFlattening(
                    pipeline: pipeline, shade: shade, polygonLayer: polygon,
                    filter: filter.isEmpty ? nil : filter, featherM: feather)
            case "tint":
                self.pipeline = try document.engine.composeTerrainTint(pipeline: pipeline, shade: shade,
                                                                        elevation: .originalElevation, strength: 1)
            default:
                self.pipeline = try document.engine.composeTerrainTone(pipeline: pipeline, shade: shade, kind: kind)
            }
            selectedNode = self.pipeline?.nodes.last?.id
        }
    }

    @discardableResult
    private func structural(_ action: () throws -> Void) -> Bool {
        guard editable else { return false }
        // A rejected connection/bypass can be corrected in place. An unrelated
        // invalid text field must first be corrected or explicitly cancelled.
        if draft.errors.keys.contains(where: { $0 != "pipeline" }) || draft.errors.isEmpty {
            guard flush() else { return false }
        }
        draft.change("pipeline", apply: action)
        refreshRows()
        return flush()
    }

    func compare(_ enabled: Bool) {
        endLightRequest()
        guard flush() else { return }
        do {
            let document = try permission()
            guard let baseline else { return }
            _ = try document.engine.setTerrainCompareOriginal(baseline: baseline, enabled: enabled)
            comparing = enabled
            document.changed()
        } catch { self.error = TerrainEditorError.message(error) }
    }

    func reset() {
        command("Reset terrain to Original") { engine in
            guard let baseline else { return false }
            return try engine.resetTerrainToBaseline(baseline: baseline)
        }
    }

    func applyPreset(_ preset: TerrainPresetSpec, builtin: Bool) {
        command("Apply terrain preset") { engine in
            if builtin { return try engine.applyBuiltinTerrainPreset(layerId: layerID, name: preset.name) }
            return try engine.applyTerrainPreset(layerId: layerID, name: preset.name)
        }
    }
    func savePreset(_ name: String) -> Bool { command("Save terrain preset") { try $0.saveNewTerrainPreset(layerId: layerID, name: name) } }
    func replacePreset(_ preset: TerrainPresetSpec) {
        command("Replace terrain preset") { try $0.replaceTerrainPreset(layerId: layerID, name: preset.name, expectedRevision: preset.revision) }
    }
    func removePreset(_ preset: TerrainPresetSpec) -> Bool { command("Remove terrain preset") { try $0.removeTerrainPreset(name: preset.name) } }
    func renamePreset(_ preset: TerrainPresetSpec, name: String, duplicate: Bool) -> Bool {
        command(duplicate ? "Duplicate terrain preset" : "Rename terrain preset") {
            if duplicate { return try $0.duplicateTerrainPreset(name: preset.name, expectedRevision: preset.revision, newName: name) }
            return try $0.renameTerrainPreset(name: preset.name, expectedRevision: preset.revision, newName: name)
        }
    }

    @discardableResult private func command(_ title: String, _ action: (Engine) throws -> Bool) -> Bool {
        guard flush() else { return false }
        do {
            let document = try permission()
            let admission = try document.beginNativeEngineEdit()
            defer { admission.finish() }
            if try action(document.engine) {
                document.registerEngineUndo(actionName: title)
                document.changed()
            }
            error = nil
            reload()
            return true
        } catch {
            self.error = TerrainEditorError.message(error)
            return false
        }
    }

    func verifySources() {
        guard let document else { return }
        do {
            let control = try TerrainOperationControl()
            guard document.terrainRequests.register(sourceRequest) else { return }
            let engine = document.engine
            let id = layerID
            sourceStatus = nil
            sourceRequest.start(cancelPreparation: { control.cancel() }, prepare: {
                try engine.verifyTerrainSources(layerId: id, control: control)
            }, apply: { [weak self] result in
                guard let self, !self.shuttingDown, let document = self.document, !document.terrainRequests.isClosed else { return }
                self.sourceStatus = result.ready ? "Sources match their saved revisions." : result.diagnostics.joined(separator: "\n")
                // Verification retired stale images in shared Session. Request
                // the normal on-demand redraw after the engine lock is free.
                document.changed()
            }, failure: { [weak self] in self?.sourceStatus = TerrainEditorError.message($0) })
        } catch { sourceStatus = TerrainEditorError.message(error) }
    }
}
