// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

enum GeographicAction: String, CaseIterable, Identifiable {
    case adjust, create, delete, split, merge, resolve
    case attributes = "set_attributes"
    case move = "move_vertex"
    case insert = "add_vertex"
    case remove = "remove_vertex"
    case addRing = "add_ring"
    case removeRing = "remove_ring"
    case addPart = "add_part"
    case removePart = "remove_part"

    var id: String { rawValue }
    var title: String { self == .adjust ? "Move with canvas or coordinates" : rawValue.replacingOccurrences(of: "_", with: " ").capitalized }
}

struct GeographicDraft: Equatable {
    var name = "Editable copy"
    var key = ""
    var action: GeographicAction = .move { didSet { if action != oldValue { clearFields() } } }
    var id = "" { didSet { if id != oldValue { clearFields() } } }
    var secondID = "" { didSet { if secondID != oldValue { clearFields() } } }
    var mode = "vertex" {
        didSet {
            if mode != oldValue {
                drag = nil
                neighbor = ""
            }
        }
    }
    var snap = "off" {
        didSet {
            if snap != oldValue && snap == "off" { target = ""; tolerance = "8"; snapUnit = "screen_points" }
        }
    }
    var snapUnit = "screen_points"
    var tolerance = "8"
    var target = ""
    var neighbor = ""
    struct Movement: Equatable {
        let start, end: CGPoint
    }
    var drag: Movement?
    // Distinct database keys can compare equal as Swift strings. Keep the
    // same identity for the picker, draft invalidation and reviewed edit.
    var sourceKeyBytes = Data()
    var sourceKey: String {
        get { String(decoding: sourceKeyBytes, as: UTF8.self) }
        set { sourceKeyBytes = Data(newValue.utf8) }
    }
    var choice = "keep_local"
    // Preserve invalid or incomplete input until the user changes it.
    // Never publish the last parseable address under a new visible value.
    var partText = "0"
    var ringText = "0"
    var vertexText = "0"
    var part: Int {
        get { Int(partText) ?? -1 }
        set { partText = String(newValue) }
    }
    var ring: Int {
        get { Int(ringText) ?? -1 }
        set { ringText = String(newValue) }
    }
    var vertex: Int {
        get { Int(vertexText) ?? -1 }
        set { vertexText = String(newValue) }
    }
    var x = ""
    var y = ""
    var shape = "Point"
    var coordinates = ""
    var values: [String: String] = [:]
    var nulls: Set<String> = []

    private mutating func clearFields() {
        drag = nil
        target = ""
        neighbor = ""
        values.removeAll()
        nulls.removeAll()
    }

    /// Only typed geometry primitives and literal attribute values go to
    /// the session. A column name is always preserved exactly, including case.
    func payload(revision: UInt64, fork: Bool) throws -> String {
        var edit: [String: Any] = ["action": action.rawValue, "id": id]
        if !fork && !(action == .adjust && drag != nil) {
            let address = [.adjust, .move, .insert, .remove].contains(action)
            func validate(_ index: Int, _ field: String) throws {
                guard index >= 0 else {
                    throw EngineError.Failed(message: "Enter a whole number starting at 0 for \(field).")
                }
            }
            if address || [.removePart, .addRing, .removeRing].contains(action) { try validate(part, "Part") }
            if address || action == .removeRing { try validate(ring, "Ring") }
            if address || action == .split { try validate(vertex, "Vertex") }
        }
        let at = ["part": part, "ring": ring, "index": vertex]
        var attributes: [String: Any] = values
        for field in nulls { attributes[field] = NSNull() }
        func position() throws -> [Double] {
            guard let a = Double(x), a.isFinite else {
                throw EngineError.Failed(message: "Enter a finite X coordinate in the source CRS.")
            }
            guard let b = Double(y), b.isFinite else {
                throw EngineError.Failed(message: "Enter a finite Y coordinate in the source CRS.")
            }
            return [a, b]
        }
        func path() throws -> Any {
            let data = Data(coordinates.utf8)
            guard data.count <= 262_144, let array = try JSONSerialization.jsonObject(with: data) as? [Any] else {
                throw EngineError.Failed(message: "Enter a coordinate array of at most 256 KiB.")
            }
            return array
        }
        if fork {
            edit = ["action": "fork", "name": name, "key_column": key]
        } else {
            switch action {
            case .resolve:
                edit = ["action": "resolve", "key": sourceKey, "choice": choice]
            case .adjust:
                var origin: [String: Any] = ["id": id]
                if let drag {
                    origin["kind"] = "screen"
                    origin["start"] = [drag.start.x, drag.start.y]
                    origin["end"] = [drag.end.x, drag.end.y]
                } else {
                    origin["kind"] = "coordinate"
                    origin["at"] = at
                    origin["position"] = try position()
                }
                guard let distance = Double(tolerance), distance.isFinite else {
                    throw EngineError.Failed(message: "Enter a finite snapping tolerance.")
                }
                let options: [String: Any] = ["mode": snap, "unit": snapUnit, "tolerance": distance,
                                               "targets": target.isEmpty ? [] : [target]]
                var change: [String: Any] = ["origin": origin, "mode": mode, "snap": options]
                if !neighbor.isEmpty { change["neighbor"] = neighbor }
                edit = ["action": "adjust", "change": change]
            case .create, .addPart:
                let points: Any = shape == "Point" ? try position() : try path()
                edit["geometry"] = ["type": shape, "coordinates": points]
                if action == .create { edit["id"] = nil; edit["attributes"] = attributes }
            case .delete: break
            case .attributes: edit["values"] = attributes
            case .move, .insert, .remove:
                edit[action == .insert ? "after" : "at"] = at
                if action != .remove { edit["position"] = try position() }
            case .split: edit["vertex"] = vertex
            case .merge: edit = ["action": "merge", "left": id, "right": secondID, "resolve": attributes]
            case .addRing: edit["part"] = part; edit["ring"] = try path()
            case .removeRing: edit["part"] = part; edit["ring"] = ring
            case .removePart: edit["part"] = part
            }
        }
        let data = try JSONSerialization.data(withJSONObject: ["expected_revision": revision, "edit": edit])
        return String(decoding: data, as: UTF8.self)
    }
}

struct GeographicInspection: Decodable, Sendable {
    struct Feature: Decodable, Identifiable, Sendable {
        let id: String
        let parents, sources: [String]
        let geometry: RepresentationPath
        let attributes: [String: String?]
    }
    struct Conflict: Decodable, Sendable {
        let key, state: String
        let localIds: [String]
        var keyBytes: Data { Data(key.utf8) }
    }
    let surface: GeographicSurface?
    let canvasError: String?
    let units: String
    let metresPerUnit: Double?
    let family: String
    let features: [Feature]
    let differences: [Conflict]
    let incomingError: String?
}

@MainActor @Observable
final class GeographicEditModel {
    private let document: MapDocument
    private let history: DocumentLifecycleControl
    private var job: EditableJob?
    @ObservationIgnored weak var host: NSViewController?
    private(set) var layerID: String
    private(set) var revision: UInt64 = 0
    private(set) var fields: [String] = []
    private(set) var crs = ""
    private(set) var inspection: GeographicInspection?
    private(set) var adjustment: GeographicAdjustment?
    private(set) var review: String?
    private(set) var details: String?
    private(set) var previewSummary = ""
    private(set) var warnings: [String] = []
    let request = MetadataRequest()
    var draft = GeographicDraft() {
        didSet {
            if oldValue != draft || !oldValue.key.utf8.elementsEqual(draft.key.utf8)
                || !oldValue.name.utf8.elementsEqual(draft.name.utf8) {
                discard()
                message = nil
            }
        }
    }
    var message: String?
    private(set) var extensionSummary: String?
    var name: String { document.state.layers.first { $0.id == layerID }?.name ?? "Select a vector layer" }
    var isFork: Bool { inspection == nil }
    var locked: Bool { document.isLocked || document.state.isLocked(layerID) }
    var height: CGFloat { min(730, max(320, (document.windowForSheet?.contentLayoutRect.height ?? 800) - 42)) }
    var selected: GeographicInspection.Feature? { inspection?.features.first { $0.id == draft.id } }
    var status: String? {
        if request.isLoading { return job == nil ? "Reading layer…" : "Checking the draft…" }
        return message ?? reviewBlock
    }

    func stop() {
        guard request.isLoading else { return }
        let reading = job == nil
        discard()
        message = reading ? "Loading stopped. Choose Reload to read this layer."
            : "Preview stopped. Your draft is unchanged."
    }

    var reviewBlock: String? {
        if locked { return "Unlock the document and layer before editing geography." }
        if crs.isEmpty { return "Choose a vector layer with a source CRS." }
        if isFork {
            if draft.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return "Name the local copy." }
            if !fields.contains(where: { $0.utf8.elementsEqual(draft.key.utf8) }) {
                return "Select a unique text or integer key to check the copy."
            }
        }
        return nil
    }

    /// This is a shortcut to Add Vertex at the last node of a known part.
    /// Rust still validates the address, type, values and topology.
    var lastLineVertex: RepresentationPath.Vertex? {
        guard let geometry = selected?.geometry,
              geometry.kind == .lineString || geometry.kind == .multiLineString else { return nil }
        return geometry.vertices.last { $0.id.part == draft.part }
    }
    @discardableResult func beginExtension() -> Bool {
        guard !locked, let end = lastLineVertex else { return false }
        draft.action = .insert
        draft.ring = end.id.ring
        draft.vertex = end.id.node
        draft.x = ""
        draft.y = ""
        draft.drag = nil
        discard()
        return true
    }

    func cancel() {
        discard()
        host?.dismiss(nil)
    }

    init(document: MapDocument) {
        self.document = document
        history = document.engine.documentLifecycleControl()
        layerID = document.state.selectedLayerIDs.count == 1 ? document.state.selectedLayerID ?? "" : ""
    }

    func discard() {
        request.cancel()
        job?.cancel()
        job = nil
        review = nil
        adjustment = nil
        previewSummary = ""
        extensionSummary = nil
        warnings = []
    }

    private func check() throws {
        guard !history.isClosed(), document.engine.documentLifecycleControl().incarnationId() == history.incarnationId(),
              revision == document.engine.revision() else {
            throw EngineError.Failed(message: "The document changed. Reload before continuing.")
        }
    }

    private static func pretty(_ text: String) throws -> String {
        let value = try JSONSerialization.jsonObject(with: Data(text.utf8))
        return String(decoding: try JSONSerialization.data(withJSONObject: value, options: [.prettyPrinted, .sortedKeys]), as: UTF8.self)
    }

    @discardableResult
    func load() -> Task<Void, Never>? {
        discard()
        fields = []
        crs = ""
        inspection = nil
        details = nil
        message = nil
        let engine = document.engine
        let id = layerID
        revision = engine.revision()
        guard !id.isEmpty, document.state.layers.contains(where: { $0.id == id && $0.kind == "vector" }),
              document.terrainRequests.register(request) else {
            message = "Select an imported vector layer or an editable copy."
            return nil
        }
        return request.start(prepare: {
            let schema = try engine.describeLayer(layerId: id)
            let fields = schema.columns.map(\.name).filter { $0 != schema.geometryColumn }
            let local = ["bc_feature_id", "bc_parents", "bc_sources"].allSatisfy { fields.contains($0) }
            let text = local ? try engine.prepareEditable(layerId: id, requestJson: nil).run() : nil
            return (schema.crs, fields, text)
        }, apply: { [self] value in
            try check()
            var initial = GeographicDraft()
            if let text = value.2 {
                let info = try CatalogJSON.decode(GeographicInspection.self, from: text)
                inspection = info
                details = try Self.pretty(text)
                initial.id = info.features.first?.id ?? ""
                initial.secondID = info.features.dropFirst().first?.id ?? ""
                initial.shape = info.family == "point" ? "Point" : (info.family == "line" ? "LineString" : "Polygon")
                initial.sourceKey = info.differences.first?.key ?? ""
                if info.features.isEmpty { initial.action = .create }
                else if info.surface != nil { initial.action = .adjust }
            }
            fields = value.1.filter { !["bc_feature_id", "bc_parents", "bc_sources", "rowid"].contains($0) }
            crs = value.0
            draft = initial
        }, failure: { [self] error in message = tableErrorMessage(error) })
    }

    @discardableResult
    func preview() -> Task<Void, Never>? {
        discard()
        guard reviewBlock == nil else { message = reviewBlock; return nil }
        do {
            try check()
            guard document.terrainRequests.register(request) else { return nil }
            let payload = try draft.payload(revision: revision, fork: isFork)
            let work = try document.engine.prepareEditable(layerId: layerID, requestJson: payload)
            job = work
            message = nil
            return request.start(cancelPreparation: { work.cancel() }, prepare: { try work.run() },
                apply: { [self] text in
                    try check()
                    struct Preview: Decodable {
                        let rows: Int
                        let adjustment: GeographicAdjustment?
                        let warnings: [String]
                        let before, after: [GeographicInspection.Feature]
                    }
                    let result = try CatalogJSON.decode(Preview.self, from: text)
                    previewSummary = isFork
                        ? "\(result.rows) \(result.rows == 1 ? "feature" : "features") will be copied into \(draft.name)."
                        : "\(draft.action.title) • \(result.before.count) affected before, \(result.after.count) after • \(result.rows) total"
                    if draft.action == .insert, let start = lastLineVertex,
                       start.id.node == draft.vertex,
                       let end = result.after.first(where: { $0.id == draft.id })?
                           .geometry.vertices.last(where: { $0.id.part == draft.part }) {
                        extensionSummary = "Part \(draft.part) · (\(start.position.x), \(start.position.y)) → (\(end.position.x), \(end.position.y))"
                    }
                    adjustment = result.adjustment
                    warnings = result.warnings
                    review = try Self.pretty(text)
                }, failure: { [self] error in
                    discard()
                    message = tableErrorMessage(error)
                })
        } catch { message = tableErrorMessage(error); return nil }
    }

    @discardableResult
    func apply() -> Bool {
        guard review != nil, let job, !locked else { return false }
        do { try check() } catch { discard(); message = tableErrorMessage(error); return false }
        var changedLayer = ""
        let changed = document.performScopedEngineEdit(isFork ? "Create Editable Copy" : "Edit Local Features",
            changesSchema: true, expectedHistory: history, onError: { [self] error in
                message = tableErrorMessage(error)
            }) { engine, admission in
                changedLayer = try engine.commitEditableNative(admission: admission, job: job)
                return true
            }
        discard()
        if changed {
            layerID = changedLayer
            document.state.selectedLayerIDs = [changedLayer]
            load()
        }
        return changed
    }
}

struct GeographicEditInspector: View {
    @Bindable var model: GeographicEditModel

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 9) {
                Image(systemName: model.isFork ? "doc.on.doc" : "point.topleft.down.to.point.bottomright.curvepath")
                    .font(.title2)
                VStack(alignment: .leading, spacing: 3) {
                    Text(model.isFork && !model.crs.isEmpty ? "Prepare Editable Copy" : "Edit Geography")
                        .font(.title2.bold()).accessibilityAddTraits(.isHeader)
                    Text(model.name).font(.headline).lineLimit(1).truncationMode(.middle).help(model.name)
                }
                Spacer()
                VStack(alignment: .trailing, spacing: 3) {
                    Text(model.crs).monospacedDigit().lineLimit(1).help(model.crs)
                    Text("Source X and Y · \(model.inspection?.units ?? "source units")")
                        .foregroundStyle(.secondary)
                }.frame(maxWidth: 240, alignment: .trailing)
            }
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if let info = model.inspection {
                        Label("Local \(info.family) data · \(info.features.count) \(info.features.count == 1 ? "feature" : "features")", systemImage: "internaldrive")
                            .font(.headline)
                        Text("Changes here affect geographic exports of this copy. The linked original stays intact.")
                            .foregroundStyle(.secondary)
                        if let issue = info.incomingError { Text(issue).foregroundStyle(.orange) }
                        if !info.differences.isEmpty {
                            Button("Review source changes (\(info.differences.count))") {
                                model.draft.action = .resolve
                            }
                        }
                        if let text = model.details {
                            DisclosureGroup("Coordinates, attributes, lineage and source comparison") { report(text) }
                        }
                        controls(info)
                    } else if !model.crs.isEmpty {
                        Label("Read-only source", systemImage: "lock").font(.headline)
                        Text("Create a local layer before moving coordinates. The source file and its imported layer stay unchanged. Choose a unique text or integer key. Convert Z and M data separately.")
                        Form {
                            TextField("Local name", text: $model.draft.name)
                            Picker("Source key", selection: $model.draft.key) {
                                Text("Choose a field").tag("")
                                ForEach(model.fields, id: \.self) { Text($0).tag($0) }
                            }
                        }
                    }
                    if model.isFork && !model.crs.isEmpty && model.review == nil {
                        Divider()
                        Text("For page-only paths, choose Draw on Page in Drawing Board’s Edit Geography menu.")
                            .font(.callout).foregroundStyle(.secondary)
                    }
                    if let review = model.review {
                        Text("Review the change").font(.headline)
                        if let result = model.adjustment { GeographicMoveSummary(result: result) }
                        ForEach(model.warnings, id: \.self) { Text($0) }
                        DisclosureGroup("Before and after values") { report(review) }
                    }
                }.frame(maxWidth: .infinity, alignment: .leading)
            }
            Divider()
            if let message = model.status {
                ScrollView { Text(message).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading) }
                    .frame(height: 42)
            } else if model.review != nil {
                VStack(alignment: .leading, spacing: 3) {
                    Label(model.previewSummary, systemImage: "checkmark.circle")
                        .lineLimit(2).help(model.previewSummary)
                    if let summary = model.extensionSummary {
                        Text(summary).monospacedDigit().textSelection(.enabled)
                    }
                    if !model.warnings.isEmpty {
                        Label("Review \(model.warnings.count) warnings above before committing.", systemImage: "exclamationmark.triangle")
                    }
                }.font(.callout)
            }
            HStack {
                Button("Reload") { model.load() }
                Spacer()
                if model.request.isLoading {
                    ProgressView().controlSize(.small)
                    Button("Stop") { model.stop() }
                } else {
                    Button("Preview") { model.preview() }.disabled(model.reviewBlock != nil)
                }
                if model.review != nil { Button("Discard") { model.discard() } }
                Button(model.review == nil ? "Close" : "Cancel") { model.cancel() }
                    .keyboardShortcut(.cancelAction)
                Button(model.isFork && !model.crs.isEmpty ? "Create Local Copy" : "Commit Edit") { model.apply() }
                    .disabled(model.review == nil || model.locked || model.request.isLoading)
                    .accessibilityHint("Apply only the last reviewed change")
            }
        }.padding(18).frame(width: 650, height: model.height)
            .onAppear { model.load() }.onDisappear { model.discard() }
    }

    private func report(_ text: String) -> some View {
        Text(text).font(.system(.caption, design: .monospaced)).textSelection(.enabled)
            .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func features(_ title: String, id: Binding<String>, in info: GeographicInspection) -> some View {
        Picker(title, selection: id) {
            Text("Choose a feature").tag("")
            ForEach(info.features) { feature in
                Text("\(feature.sources.joined(separator: ", ")) • \(feature.id)").tag(feature.id)
            }
        }
    }

    private func controls(_ info: GeographicInspection) -> some View {
        let action = model.draft.action
        return VStack(alignment: .leading, spacing: 9) {
            Form {
                Picker("Command", selection: $model.draft.action) {
                    ForEach(GeographicAction.allCases.filter { $0 != .resolve || !info.differences.isEmpty }) {
                        Text($0.title).tag($0)
                    }
                }
                if action != .create && action != .resolve { features(action == .merge ? "First" : "Feature", id: $model.draft.id, in: info) }
                if action == .merge { features("Second", id: $model.draft.secondID, in: info) }
                if action == .resolve {
                    Picker("Source key", selection: $model.draft.sourceKeyBytes) {
                        ForEach(info.differences, id: \.keyBytes) { difference in
                            Text("\(difference.key) • \(difference.state) • \(difference.localIds.count) local versions").tag(difference.keyBytes)
                        }
                    }
                    Picker("Resolution", selection: $model.draft.choice) {
                        Text("Keep local").tag("keep_local")
                        Text("Use incoming").tag("use_incoming")
                    }
                    Text("Review the source comparison above, then Preview. Incoming changes may replace or remove the local feature.")
                }
                if action == .adjust { GeographicMoveControls(model: model, info: info) }
                if model.draft.drag == nil { addresses(action) }
                else { Button("Use coordinates instead") { model.draft.drag = nil } }
            }
            if action != .resolve && action != .create && action != .merge, let feature = model.selected {
                let count = feature.geometry.vertices.count
                Text("\(count) vertices · \(feature.sources.joined(separator: ", "))")
                    .textSelection(.enabled).lineLimit(2)
                if let end = model.lastLineVertex {
                    HStack {
                        Button("Extend Line") { model.beginExtension() }
                            .disabled(model.locked || model.request.isLoading)
                        Text("Part \(end.id.part) ends at \(String(end.position.x)), \(String(end.position.y))")
                            .font(.callout).foregroundStyle(.secondary).textSelection(.enabled)
                    }
                    if action == .insert, model.draft.vertex == end.id.node {
                        Text("Enter the new endpoint in source X and Y, then Preview.")
                            .font(.callout)
                    }
                }
            }
            if action == .adjust {
                if let surface = info.surface {
                    GeographicEditCanvas(model: model, surface: surface)
                } else if let issue = info.canvasError { Text(issue) }
            }
            if action == .create || action == .attributes || action == .merge {
                GeographicAttributeFields(draft: $model.draft, names: model.fields, features: info.features)
            }
            Text(action == .adjust && !model.draft.neighbor.isEmpty
                ? "Both polygons must share an interior seam vertex with matching edges."
                : "Use zero-based indexes. Ring zero is the exterior. Editing a boundary here leaves neighbors unchanged.")
                .foregroundStyle(.secondary)
        }
    }

    @ViewBuilder
    private func addresses(_ action: GeographicAction) -> some View {
        let point = model.draft.shape == "Point"
        if [.adjust, .move, .insert, .remove, .removePart, .addRing, .removeRing].contains(action) {
            TextField("Part", text: $model.draft.partText)
        }
        if [.adjust, .move, .insert, .remove, .removeRing].contains(action) {
            TextField("Ring", text: $model.draft.ringText)
        }
        if [.adjust, .move, .insert, .remove, .split].contains(action) {
            TextField(action == .insert ? "After vertex" : "Vertex", text: $model.draft.vertexText)
        }
        if action == .adjust || action == .move || action == .insert || (action == .create || action == .addPart) && point {
            HStack {
                TextField("X", text: $model.draft.x)
                TextField("Y", text: $model.draft.y)
            }
        }
        if action == .addRing || (action == .create || action == .addPart) && !point {
            let polygon = model.draft.shape == "Polygon" && action != .addRing
            TextField(polygon ? "Polygon rings" : "XY coordinate pairs", text: $model.draft.coordinates,
                prompt: Text(polygon ? "[[[0,0],[1,0],[0,1],[0,0]]]" : "[[0,0],[1,1]]"), axis: .vertical)
        }
    }
}

private struct GeographicAttributeFields: View {
    @Binding var draft: GeographicDraft
    let names: [String]
    let features: [GeographicInspection.Feature]

    private var fields: [String] {
        if draft.action != .merge { return names }
        let left = features.first { $0.id == draft.id }
        let right = features.first { $0.id == draft.secondID }
        return names.filter { left?.attributes[$0] != right?.attributes[$0] }
    }

    private func current(_ name: String, feature id: String) -> String {
        if let feature = features.first(where: { $0.id == id }), let value = feature.attributes[name] {
            return value ?? "Null"
        }
        return "—"
    }

    var body: some View {
        Text(draft.action == .merge ? "Resolve every differing value" : "Fields to write").font(.headline)
        ForEach(fields, id: \.self) { name in
            if draft.action == .merge {
                Text("\(name) • First \(current(name, feature: draft.id)) • Second \(current(name, feature: draft.secondID))")
            } else if draft.action == .attributes {
                Text("\(name) • Current \(current(name, feature: draft.id))")
            }
            HStack {
                Toggle(name, isOn: Binding(get: { draft.values[name] != nil }, set: { enabled in
                    draft.values[name] = enabled ? "" : nil
                    if !enabled { draft.nulls.remove(name) }
                }))
                if draft.values[name] != nil {
                    TextField("Value for \(name)", text: Binding(get: { draft.values[name] ?? "" }, set: { draft.values[name] = $0 }))
                        .disabled(draft.nulls.contains(name))
                    Toggle("Null", isOn: Binding(get: { draft.nulls.contains(name) }, set: { enabled in
                        if enabled { draft.nulls.insert(name) } else { draft.nulls.remove(name) }
                    })).accessibilityLabel("Null \(name)")
                }
            }
        }
    }
}

extension MapDocument {
    @IBAction func showGeographicFeatures(_ sender: Any?) {
        guard let window = windowForSheet, window.attachedSheet == nil,
              let presenter = window.contentViewController else { return }
        if let owner = window.windowController as? MapWindowController {
            guard owner.hasMapCommandTarget, !proposalModel.hasComparison,
                  owner.canChangeStudioPresentation() else { return }
            if owner.overlay != nil { owner.dismissOverlay() }
            guard owner.allowsCanvasTool else { return }
        }
        let model = GeographicEditModel(document: self)
        let sheet = NSHostingController(rootView: GeographicEditInspector(model: model))
        sheet.sizingOptions = .preferredContentSize
        model.host = sheet
        presenter.presentAsSheet(sheet)
    }
}
