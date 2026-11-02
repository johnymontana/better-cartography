// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Observation

struct GeographicLayerInfo: Decodable, Identifiable, Sendable {
    struct Incoming: Decodable, Sendable { let conflicts, source_added, source_changed, source_removed: Int }
    struct CRS: Decodable, Sendable {
        let code: UInt32?
        let definition: String?
        var text: String { code.map { "EPSG:\($0)" } ?? definition ?? "Unknown CRS" }
    }
    let layer_id, source_id, key_column, base_sha256, local_sha256: String
    let crs: CRS
    let incoming: Incoming?
    var id: String { layer_id }
}
struct GeographicRecord: Decodable, Sendable {
    let id: String
    let parents, source_keys: [String]
    let geometry_wkt: String?
    let attributes: [String: String?]
}
private struct GeographicRead: Decodable, Sendable {
    struct Page: Decodable, Sendable {
        let ids: [String]?
        let next: String?
        let feature: GeographicRecord?
    }
    let revision: UInt64
    let page: Page
}
struct GeographicReview: Decodable, Sendable {
    let revision: UInt64
    let digest: String
    let fork: GeographicLayerInfo
    let affected: [String]
}
enum GeographicChoice: String, CaseIterable {
    case create = "Create feature", attributes = "Edit attributes", delete = "Delete feature"
    case move = "Move vertex", insert = "Insert vertex", remove = "Remove vertex", split = "Split line"
    case merge = "Merge polygons", addRing = "Add ring", removeRing = "Remove ring"
    case addPart = "Add part", removePart = "Remove part", compare = "Compare incoming source"
    case resolve = "Resolve source comparison", discard = "Discard source comparison"
}
private func jsonText(_ value: [String: Any]) throws -> String {
    String(decoding: try JSONSerialization.data(withJSONObject: value), as: UTF8.self)
}
private func readGeographic<T: Decodable>(_ type: T.Type, _ json: String) throws -> T {
    try JSONDecoder().decode(type, from: Data(json.utf8))
}
private struct InvalidGeographicInput: LocalizedError {
    let message: String
    var errorDescription: String? { message }
}

@MainActor @Observable
final class GeographicEditorModel {
    let document: MapDocument
    let io = MetadataRequest()
    var layers: [GeographicLayerInfo] = []
    var source = ""
    var layer = ""
    var key = ""
    var name = "Editable features"
    var keys: [String] = []
    var operation = GeographicChoice.move
    var feature = ""
    var second = ""
    var part = ""
    var ring = ""
    var vertex = "0"
    var fraction = "0.5"
    var x = ""
    var y = ""
    var wkt = ""
    var attribute = ""
    var value = ""
    var isNull = false
    var values: [String: String?] = [:]
    var version = "local"
    var sourceFilter = ""
    var inspectConflicts = false
    var ids: [String] = []
    var next: String?
    var record: GeographicRecord?
    var choices: [String: String] = [:]
    var conflict = ""
    var message = ""
    var review: GeographicReview?
    @ObservationIgnored private var prepared: PreparedGeographicEdit?
    @ObservationIgnored private var history: DocumentLifecycleControl?
    @ObservationIgnored private var catalogScope: AttributeReadScope?
    @ObservationIgnored private var inspectionScope: AttributeReadScope?
    private let staleDraft = "The document changed. Reload the sources and inspect the target before preparing an edit."
    var current: GeographicLayerInfo? { layers.first { $0.id == layer } }
    var candidates: [LayerSummary] { document.state.layers.filter { $0.kind == "vector" && !layers.map(\.id).contains($0.id) } }

    init(document: MapDocument) { self.document = document }
    func invalidate() {
        io.cancel()
        try? prepared?.discard()
        prepared = nil
        review = nil
        history = nil
    }
    @discardableResult
    func reload(_ preferred: String? = nil) -> Task<Void, Never>? {
        invalidate()
        do {
            let engine = document.engine
            let scope = AttributeReadScope(history: engine.documentLifecycleControl(), revision: engine.revision())
            let refreshed = try readGeographic([GeographicLayerInfo].self, engine.geographicForks())
            guard owns(scope.history, scope.revision) else { message = staleDraft; return nil }
            catalogScope = scope
            layers = refreshed
            let candidate = preferred ?? document.state.selectedLayerID ?? ""
            return choose(layers.contains { $0.id == candidate } ? candidate : "")
        } catch { message = tableErrorMessage(error); return nil }
    }
    @discardableResult
    func choose(_ id: String) -> Task<Void, Never>? {
        invalidate()
        guard let catalogScope, owns(catalogScope.history, catalogScope.revision) else { message = staleDraft; return nil }
        inspectionScope = nil
        part = ""; ring = ""; vertex = "0"; fraction = "0.5"; x = ""; y = ""; wkt = ""
        attribute = ""; value = ""; isNull = false
        layer = id; feature = ""; second = ""; record = nil; values = [:]; choices = [:]
        ids = []; next = nil; inspectConflicts = false; sourceFilter = ""; version = "local"; conflict = ""; message = ""
        if let current { operation = current.incoming == nil ? .move : .resolve; return read() }
        else { return selectSource(candidates.first { $0.id == document.state.selectedLayerID }?.id ?? candidates.first?.id ?? "") }
    }
    @discardableResult
    func selectSource(_ id: String) -> Task<Void, Never>? {
        invalidate()
        inspectionScope = nil
        guard let catalogScope, owns(catalogScope.history, catalogScope.revision) else { message = staleDraft; return nil }
        source = id; key = ""; keys = []
        guard !id.isEmpty, document.terrainRequests.register(io) else { return nil }
        let engine = document.engine, owner = engine.documentLifecycleControl(), revision = engine.revision()
        do {
            let control = try TerrainOperationControl()
            return io.start(cancelPreparation: { control.cancel() }, prepare: {
                try engine.extractResultKeyColumns(sourceLayer: id, control: control)
            }, apply: { [weak self] fields in
                guard let self, self.owns(owner, revision) else { return }
                self.inspectionScope = AttributeReadScope(history: owner, revision: revision)
                self.keys = fields; self.key = fields.first { $0.lowercased() == "site_id" } ?? fields.first ?? ""
            }, failure: { [weak self] in self?.message = tableErrorMessage($0) })
        } catch { message = tableErrorMessage(error); return nil }
    }
    private func owns(_ owner: DocumentLifecycleControl, _ revision: UInt64) -> Bool {
        !owner.isClosed() && document.engine.documentLifecycleControl().sharesHistoryWith(other: owner) && document.engine.revision() == revision
    }
    @discardableResult
    func read(after: String? = nil, detail: String? = nil) -> Task<Void, Never>? {
        invalidate()
        inspectionScope = nil
        guard let catalogScope, owns(catalogScope.history, catalogScope.revision) else { message = staleDraft; return nil }
        record = nil
        if detail == nil { ids = []; next = nil }
        guard !layer.isEmpty, document.terrainRequests.register(io) else { return nil }
        let engine = document.engine, owner = engine.documentLifecycleControl(), target = layer
        var query: [String: Any]
        if let detail { query = ["kind": "feature", "version": version, "id": detail] }
        else if inspectConflicts { query = ["kind": "conflicts"] }
        else {
            query = ["kind": "features", "version": version]
            if !sourceFilter.isEmpty { query["source_key"] = sourceFilter }
        }
        if let after { query["after"] = after }
        do {
            let control = try TerrainOperationControl(), json = try jsonText(query)
            return io.start(cancelPreparation: { control.cancel() }, prepare: {
                try readGeographic(GeographicRead.self, engine.geographicInspection(layer: target, queryJson: json, control: control))
            }, apply: { [weak self] result in
                guard let self else { return }
                guard result.revision == catalogScope.revision, self.owns(owner, result.revision) else {
                    self.message = self.staleDraft; return
                }
                self.inspectionScope = AttributeReadScope(history: owner, revision: result.revision)
                if let ids = result.page.ids { self.ids = ids; self.next = result.page.next }
                self.record = result.page.feature
                self.message = detail != nil && self.record == nil ? "No feature exists in this version." : ""
            }, failure: { [weak self] in self?.message = tableErrorMessage($0) })
        } catch { message = tableErrorMessage(error); return nil }
    }
    func selectIdentity(_ id: String) {
        if inspectConflicts {
            conflict = id; sourceFilter = id; inspectConflicts = false; version = "base"; read(detail: id)
        } else {
            if version == "local" { feature = id; values = [:] }
            read(detail: id)
        }
    }
    func setAttribute() {
        invalidate()
        guard !attribute.isEmpty else { return }
        values.updateValue(isNull ? nil : value, forKey: attribute)
    }
    private func index(_ s: String) throws -> Int {
        guard let i = Int(s), i >= 0 else { throw InvalidGeographicInput(message: "Enter a zero-based index.") }
        return i
    }
    private func action() throws -> [String: Any] {
        if layer.isEmpty { return ["kind": "fork", "source": source, "source_key": key, "name": name] }
        switch operation {
        case .compare: return ["kind": "compare_source", "layer": layer]
        case .discard: return ["kind": "discard_comparison", "layer": layer]
        case .resolve: return ["kind": "resolve_source", "layer": layer, "choices": choices]
        default: break
        }
        var edit: [String: Any] = ["feature": feature]
        let attrs = values.mapValues { $0.map { $0 as Any } ?? NSNull() }
        switch operation {
        case .create: edit = ["operation": "create", "wkt": wkt, "attributes": attrs]
        case .attributes: edit["operation"] = "attributes"; edit["values"] = attrs
        case .delete: edit["operation"] = "delete"
        case .merge: edit = ["operation": "merge_polygons", "first": feature, "second": second, "resolutions": attrs]
        default:
            var path: [String: Int] = [:]
            if !part.isEmpty { path["part"] = try index(part) }
            if !ring.isEmpty { path["ring"] = try index(ring) }
            var change: [String: Any]
            switch operation {
            case .move:
                guard let x = Double(x), let y = Double(y), x.isFinite, y.isFinite else { throw InvalidGeographicInput(message: "Enter two finite coordinates in the displayed source CRS.") }
                change = ["operation": "move_vertex", "path": path, "vertex": try index(vertex), "xy": [x,y]]
            case .insert:
                guard let f = Double(fraction), f > 0, f < 1 else { throw InvalidGeographicInput(message: "Enter a fraction between zero and one.") }
                change = ["operation": "insert_vertex", "path": path, "segment": try index(vertex), "fraction": f]
            case .remove: change = ["operation": "remove_vertex", "path": path, "vertex": try index(vertex)]
            case .split: change = ["operation": "split_line", "vertex": try index(vertex)]
            case .addPart: change = ["operation": "add_part", "part_wkt": wkt]
            case .removePart: change = ["operation": "remove_part", "part": try index(part)]
            case .addRing, .removeRing:
                change = operation == .addRing ? ["operation": "add_ring", "line_wkt": wkt] : ["operation": "remove_ring", "ring": try index(ring)]
                if let p = path["part"] { change["part"] = p }
            default: throw InvalidGeographicInput(message: "Choose a geographic edit.")
            }
            edit["operation"] = "geometry"; edit["edit"] = change
        }
        return ["kind": "edit", "layer": layer, "edit": edit]
    }
    @discardableResult
    func prepare(_ reviewedAction: [String: Any]? = nil, readScope: AttributeReadScope? = nil) -> Task<Void, Never>? {
        invalidate()
        guard let scope = readScope ?? inspectionScope, owns(scope.history, scope.revision) else {
            message = staleDraft; return nil
        }
        guard !document.isLocked, document.terrainRequests.register(io) else { return nil }
        let engine = document.engine, owner = scope.history, revision = scope.revision
        do {
            try engine.setTerrainWritable(writable: !document.isLocked)
            let json = try jsonText(["operation_id": UUID().uuidString, "expected_revision": revision, "action": try reviewedAction ?? action()])
            let control = try TerrainOperationControl()
            return io.start(cancelPreparation: { control.cancel() }, prepare: {
                let result = try engine.prepareGeographicEdit(requestJson: json, control: control)
                return (result, try readGeographic(GeographicReview.self, result.previewJson()))
            }, apply: { [weak self] result, review in
                guard let self, self.owns(owner, review.revision), !self.document.isLocked else { try? result.discard(); return }
                self.history = owner; self.review = review; self.prepared = result; self.message = ""
            }, failure: { [weak self] in self?.message = tableErrorMessage($0) })
        } catch { message = tableErrorMessage(error); return nil }
    }
    @discardableResult
    func accept(undoName: String? = nil) -> Bool {
        guard let prepared, let review, let history, !document.isLocked, owns(history, review.revision) else {
            invalidate(); message = "The document changed. Prepare a new geographic preview."; return false
        }
        do {
            let admission = try document.beginNativeEngineEdit(expectedHistory: history)
            defer { admission.finish() }
            let id = try document.engine.commitGeographicEditNative(admission: admission, prepared: prepared, acceptedDigest: review.digest)
            self.prepared = nil
            document.registerEngineUndo(actionName: undoName ?? (layer.isEmpty ? "Create editable geographic layer" : operation.rawValue))
            document.changed(); document.state.selectedLayerIDs = [id]; reload(id)
            return true
        } catch { invalidate(); message = tableErrorMessage(error); return false }
    }
}
