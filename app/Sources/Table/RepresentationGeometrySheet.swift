// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

struct RepresentationSelection: Identifiable {
    let id = UUID()
    let layerID, layerName: String
    let rowid: Int64
    let revision: UInt64
    let history: DocumentLifecycleControl
}

private struct RepresentationFrame: Identifiable, Sendable {
    let id, name: String
    let locked: Bool

    /// Art records are in tree order with parents first. A frame in a locked
    /// group is available for inspection with the same lock as the engine.
    static func choices(in items: [LayoutArtItem]) -> [Self] {
        var locked = Set<String>()
        var frames: [Self] = []
        for item in items {
            let inherited = item.parentID.map { locked.contains($0) } ?? false
            let isLocked = item.locked || inherited
            if isLocked { locked.insert(item.id) }
            if item.kind == .frame { frames.append(Self(id: item.id, name: item.name, locked: isLocked)) }
        }
        return frames
    }
}

struct RepresentationGeometrySheet: View {
    let document: MapDocument
    let selection: RepresentationSelection
    @Environment(\.dismiss) private var dismiss
    @State private var documentLocked = false
    @State private var frames: [RepresentationFrame] = []
    @State private var frameID: String?
    @State private var identity: RepresentationInspection.Identity?
    @State private var inspection: RepresentationInspection?
    @State private var error: String?
    @State private var attempt = 0
    @State private var loading = true
    @State private var showing: PathChoice = .drawing
    @State private var rows: [RepresentationPath.Vertex] = []
    @State private var selected: RepresentationPath.Address?
    @State private var original: RepresentationPath.Position?
    @State private var x = ""
    @State private var y = ""

    private enum PathChoice: String, Hashable { case drawing = "Drawing", source = "Source", held = "Held edit" }
    private struct Load: Hashable { let frameID: String?; let attempt: Int }
    private var load: Load { Load(frameID: frameID, attempt: attempt) }
    private var owner: Bool {
        let current = document.engine.documentLifecycleControl()
        return !current.isClosed() && current.sharesHistoryWith(other: selection.history)
    }
    private var locked: Bool {
        documentLocked || document.state.isLocked(selection.layerID) || frames.contains { $0.id == frameID && $0.locked }
    }
    private var dirty: Bool {
        guard let original else { return false }
        return x != String(original.x) || y != String(original.y)
    }
    private var coordinate: RepresentationPath.Position? {
        guard let a = Double(x), let b = Double(y), a.isFinite, b.isFinite else { return nil }
        return .init(x: a, y: b)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Edit Representation").font(.title2)
            Text(selection.layerName).font(.headline)
            Picker("Apply to", selection: $frameID) {
                Text("All scales · Layer and inheriting frames").tag(nil as String?)
                ForEach(frames, id: \.id) { frame in
                    Text("\(frame.name)\(frame.locked ? " (locked)" : "")").tag(Optional(frame.id))
                }
            }
            .disabled(loading || dirty)
            if frameID == nil {
                Text("A layer path takes precedence over named scale drawings. Use Edit Anchors in Drawing Board for a single representation.")
                    .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            if let info = inspection, info.scope == scope {
                editor(info)
            } else if loading {
                ProgressView("Reading source nodes…")
            }
            if let error { Text(error).foregroundStyle(.red).textSelection(.enabled) }
            if locked { Label("This document, layer or frame is locked.", systemImage: "lock") }
            Divider()
            HStack {
                if identity != nil {
                    Button(dirty ? "Discard Changes and Reload" : "Reload") { attempt += 1 }.disabled(loading)
                }
                Spacer()
                Button("Close") { dismiss() }.keyboardShortcut(.cancelAction)
                Button(showing == .held ? "Apply Held Path" : "Apply Node") { apply() }
                    .keyboardShortcut(.defaultAction)
                    .disabled(!canApply)
            }
        }
        .padding(20).frame(minWidth: 530, idealWidth: 600, minHeight: 360)
        .onReceive(document.publisher(for: \.isLocked, options: [.initial, .new])) { documentLocked = $0 }
        .task(id: load) { await inspect(load) }
        .onChange(of: selected) { _, _ in displayCoordinates() }
        .onChange(of: showing) { _, _ in displayPath() }
    }

    private var scope: String { frameID.map { "frame:\($0)" } ?? "layer" }

    private func editor(_ info: RepresentationInspection) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("\(info.keyColumn ?? "Row ID")  \(info.key)   ·   \(info.sourcePath.kind.rawValue)   ·   \(info.crs.name)")
                .font(.callout).textSelection(.enabled)
            Picker("Nodes", selection: $showing) {
                Text("Drawing").tag(PathChoice.drawing)
                Text("Source").tag(PathChoice.source)
                if info.held != nil { Text("Held edit").tag(PathChoice.held) }
            }.pickerStyle(.segmented).disabled(dirty)
            Text(description(info)).font(.callout).foregroundStyle(.secondary)
            ForEach(info.warnings, id: \.self) { warning in Text(warning).font(.callout) }
            Table(rows, selection: $selected) {
                TableColumn("Part") { Text(String($0.id.part + 1)) }.width(45)
                TableColumn("Ring") { Text(info.sourcePath.kind.hasRings ? String($0.id.ring + 1) : "—") }.width(45)
                TableColumn("Node") { Text(String($0.id.node + 1)) }.width(48)
                TableColumn("X") { Text(String($0.position.x)) }
                TableColumn("Y") { Text(String($0.position.y)) }
            }.frame(minHeight: 110, idealHeight: 175, maxHeight: 250)
                .accessibilityLabel("Representation nodes")
                .disabled(dirty)
            HStack {
                TextField("X", text: $x).accessibilityLabel("Node X")
                TextField("Y", text: $y).accessibilityLabel("Node Y")
                if dirty { Button("Revert Node") { displayCoordinates() } }
            }.disabled(locked || selected == nil || !compatible(info))
            if dirty && coordinate == nil { Text("Enter two finite coordinates.").foregroundStyle(.red) }
            if info.held != nil || info.origin == info.scope {
                Button("Reset Geometry in This Scope") { save(info, path: nil) }
                    .disabled(locked || loading || !owner || dirty)
            }
        }
    }

    private func description(_ info: RepresentationInspection) -> String {
        switch showing {
        case .source: return "Apply a node here to use the full source path as the basis for the new drawing."
        case .drawing:
            switch info.origin {
            case "source": return "The drawing uses the original source coordinates."
            case "layer": return "The drawing uses the layer’s edited geometry."
            default: return "This frame uses its own edited geometry."
            }
        case .held:
            guard compatible(info) else {
                return "These held nodes use a different CRS or geometry type. Edit the current source to replace them."
            }
            switch info.heldReason {
            case "orphaned": return "This source key has returned. Check its new location before applying the held path."
            case "ambiguous": return "This key now identifies one source feature. Check it against the held nodes before applying them."
            default: return "Inspect the held nodes before accepting them against the current source."
            }
        }
    }

    private func compatible(_ info: RepresentationInspection) -> Bool {
        showing != .held || (info.held?.crs == info.crs && info.held?.path.kind == info.sourcePath.kind)
    }

    private func path(_ info: RepresentationInspection) -> RepresentationPath? {
        switch showing {
        case .drawing: info.representation?.path ?? info.sourcePath
        case .source: info.sourcePath
        case .held: info.held?.path
        }
    }

    private func displayPath() {
        rows = inspection.flatMap(path)?.vertices ?? []
        selected = rows.first?.id
        displayCoordinates()
    }

    private func displayCoordinates() {
        original = rows.first(where: { $0.id == selected })?.position
        x = original.map { String($0.x) } ?? ""
        y = original.map { String($0.y) } ?? ""
    }

    private var canApply: Bool {
        guard let inspection, inspection.scope == scope, !loading, !locked, owner, compatible(inspection),
              selected != nil, let coordinate else { return false }
        return showing == .held || coordinate != original
    }

    private func apply() {
        guard canApply, let inspection, let selected, let coordinate,
              let edited = path(inspection)?.moving(selected, to: coordinate) else { return }
        save(inspection, path: edited)
    }

    private func save(_ info: RepresentationInspection, path: RepresentationPath?) {
        guard owner, !document.isLocked, !locked, info.scope == scope else { return }
        error = nil
        let changed = document.performScopedEngineEdit(path == nil ? "Reset Representation Geometry" : "Edit Representation Geometry",
                                                       expectedHistory: selection.history, onError: { error = tableErrorMessage($0) }) { engine, admission in
            try engine.featureGeometryEdit(admission: admission, layerId: selection.layerID, key: info.key,
                                           frameId: frameID, editJson: info.editJSON(path: path))
        }
        if changed { dismiss() }
        else if error == nil { error = "The drawing already uses these nodes." }
    }

    private func inspect(_ request: Load) async {
        loading = true
        error = nil
        inspection = nil
        original = nil
        guard owner else { error = "This document has been closed or replaced."; loading = false; return }
        let engine = document.engine
        let previous = identity, layer = selection.layerID, row = selection.rowid, revision = selection.revision
        do {
            let (result, availableFrames) = try await Task.detached {
                let json: String
                if let previous, previous.column != nil {
                    json = try engine.featureGeometryGet(layerId: layer, key: previous.key, frameId: request.frameID)
                } else {
                    json = try engine.featureGeometryInspectRow(layerId: layer, rowid: row, frameId: request.frameID)
                }
                let result = try RepresentationInspection.decode(json)
                guard result.matchesSelection(previous, tableRevision: revision) else {
                    throw EngineError.Failed(message: "The table or its source key changed. Close and select the row again.")
                }
                let art = try JSONDecoder().decode([LayoutArtItem].self, from: Data(engine.artList(pageId: nil).utf8))
                return (result, RepresentationFrame.choices(in: art))
            }.value
            guard !Task.isCancelled, request == load else { return }
            guard owner else { error = "This document has been closed or replaced."; loading = false; return }
            frames = availableFrames
            inspection = result
            identity = result.identity
            showing = .drawing
            displayPath()
            loading = false
        } catch {
            guard !Task.isCancelled, request == load else { return }
            self.error = tableErrorMessage(error)
            loading = false
        }
    }
}
