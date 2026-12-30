// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// Carry the identity shown when a frame menu opened, even across document replacement.
struct FurnitureTarget: Identifiable {
    let id: String
    let title: String
    let page: String
    let owner: DocumentLifecycleControl
    let revision: UInt64
}

enum PageFurniture: String, CaseIterable {
    case legend = "Legend"
    case scaleBar = "Scale Bar"
    case northArrow = "North Arrow"
}

/// The displayed measurements come from the page renderer. A missing measurement
/// carries the same warning the user will see in output.
struct FurnitureRecord: Decodable {
    struct Node: Decodable {
        struct Kind: Decodable {
            struct Format: Decodable { let show_note: Bool }
            let style: String
            let mode: String?
            let units: String?
            let segments: Int?
            let label_format: Format?
        }
        let id: String
        let kind: Kind
    }
    let node: Node
    let frame_id: String
    let labels: [String]?
    let unit: String?
    let ground_length_m: Double?
    let note: String?
    let grid_north_deg: Double?
    let true_north_deg: Double?
    // drawn_deg is local to the arrow box, which can itself be rotated.
    var pageNorth: Double? { node.kind.mode == "grid" ? grid_north_deg : true_north_deg }

    static func angleText(_ degrees: Double) -> String {
        let rounded = (degrees * 100).rounded() / 100
        return (rounded == 0 ? 0.0 : rounded).formatted(.number.precision(.fractionLength(0...2))) + "°"
    }
    let warning: String?
}

struct FurnitureSnapshot {
    let data: FurnitureRecord
    let owner: DocumentLifecycleControl
    let revision: UInt64
}

extension LayoutWorkspaceModel {
    var furnitureTargets: [FurnitureTarget] {
        guard let origin = gestureOrigin() else { return [] }
        let frames = pageItems.filter { $0.kind == .frame }
        let names = Dictionary(grouping: frames, by: \.name)
        return frames.enumerated().map { index, item in
            let title = LayoutItemsSection.title(item, scale: frameRecord(item.id)?.scaleDenominator)
            let qualifier = (names[item.name]?.count ?? 0) > 1 ? " · #\(index + 1)" : ""
            return FurnitureTarget(id: item.id, title: title + qualifier, page: origin.pageID,
                                   owner: origin.history, revision: origin.revision)
        }
    }

    var defaultFurnitureTarget: FurnitureTarget? {
        let frames = furnitureTargets
        if frames.count == 1 { return frames.first }
        return frames.first { $0.id == selectedFrameItem?.id }
    }

    var canAddFurniture: Bool {
        canSwitchSheet && activeFrameContents == nil && !document.isLocked
    }

    @discardableResult
    func addFurniture(_ type: PageFurniture, to target: FurnitureTarget?) -> String? {
        guard let target, let page = selectedPage, target.page == page.id, canAddFurniture,
              pageItems.contains(where: { $0.id == target.id && $0.kind == .frame }) else {
            refuse("Select the map frame to link before adding a \(type.rawValue.lowercased()).")
            return nil
        }
        var added: String?
        let changed = document.performScopedEngineEdit("Add " + type.rawValue, expectedHistory: target.owner,
                                                       onError: { self.fail($0) }) { engine, admission in
            try Self.validateFurnitureScope(engine, target.owner, target.revision)
            func spec(_ point: [Double], heading: String? = nil) throws -> String {
                var object: [String: Any] = ["frame": target.id, "at_pt": point]
                if let heading { object["heading"] = heading }
                return String(decoding: try JSONSerialization.data(withJSONObject: object), as: UTF8.self)
            }
            let json: String
            let right = page.width - max(page.margin(.right), 12)
            let bottom = page.height - max(page.margin(.bottom), 12)
            switch type {
            case .legend:
                json = try engine.pageLegendAddNative(admission: admission, expectedRevision: target.revision,
                    pageId: page.id,
                    specJson: spec([max(page.margin(.left), 18), page.height * 0.7], heading: "Legend"))
            case .scaleBar:
                json = try engine.pageScaleBarAddNative(admission: admission, expectedRevision: target.revision,
                    pageId: page.id,
                    specJson: spec([max(page.margin(.left), right - 190), max(0, bottom - 46)]))
            case .northArrow:
                json = try engine.pageNorthArrowAddNative(admission: admission, expectedRevision: target.revision,
                    pageId: page.id,
                    specJson: spec([max(page.margin(.left), right - 54), max(page.margin(.top), 12)]))
            }
            added = (try? JSONDecoder().decode(LayoutArtItem.self, from: Data(json.utf8)))?.id
            return true
        }
        guard changed else { return nil }
        clearError()
        if let added { selectItems([added]) }
        return added
    }

    var selectedFurniture: LayoutArtItem? {
        let items = selection.items
        guard items.count == 1, let item = items.first, item.kind == .scaleBar || item.kind == .northArrow else { return nil }
        return item
    }

    private static func validateFurnitureScope(_ engine: Engine, _ owner: DocumentLifecycleControl, _ revision: UInt64) throws {
        guard engine.documentLifecycleControl().incarnationId() == owner.incarnationId(),
              engine.revision() == revision else {
            throw EngineError.Failed(message: "The map changed. Check the frame and try again.")
        }
    }

    func readFurniture(_ id: String) throws -> FurnitureSnapshot {
        let engine = document.engine
        guard let origin = gestureOrigin() else {
            throw EngineError.Failed(message: "The page changed. Check the selected item again.")
        }
        let owner = origin.history
        let revision = origin.revision
        let json: String
        switch pageItems.first(where: { $0.id == id })?.kind {
        case .scaleBar: json = try engine.pageScaleBarGet(artId: id)
        case .northArrow: json = try engine.pageNorthArrowGet(artId: id)
        default: throw EngineError.Failed(message: "This item is no longer on the page.")
        }
        try Self.validateFurnitureScope(engine, owner, revision)
        return try FurnitureSnapshot(data: JSONDecoder().decode(FurnitureRecord.self, from: Data(json.utf8)),
                                     owner: owner, revision: revision)
    }

    @discardableResult
    func patchFurniture(_ snapshot: FurnitureSnapshot, key: String, value: Any) -> Bool {
        guard let item = selectedFurniture, item.id == snapshot.data.node.id, item.isSelectable, canAddFurniture else {
            refuse("Select the unlocked item again to edit it.")
            return false
        }
        let title = item.kind == .scaleBar ? "Edit Scale Bar" : "Edit North Arrow"
        let changed = document.performScopedEngineEdit(title, expectedHistory: snapshot.owner, onError: { self.fail($0) }) { engine, admission in
            try Self.validateFurnitureScope(engine, snapshot.owner, snapshot.revision)
            let patch = String(decoding: try JSONSerialization.data(withJSONObject: [key: value]), as: UTF8.self)
            return try item.kind == .scaleBar
                ? engine.pageScaleBarSetNative(admission: admission, expectedRevision: snapshot.revision,
                                            artId: item.id, patchJson: patch)
                : engine.pageNorthArrowSetNative(admission: admission, expectedRevision: snapshot.revision,
                                            artId: item.id, patchJson: patch)
        }
        if changed { clearError() }
        return changed
    }
}

@MainActor
struct StudioFurnitureInspector: View {
    @Bindable var model: LayoutWorkspaceModel
    let item: LayoutArtItem
    @State private var snapshot: FurnitureSnapshot?
    @State private var error: String?

    var body: some View {
        Section(item.kind == .scaleBar ? "Scale bar" : "North arrow") {
            if let snapshot {
                let data = snapshot.data
                let kind = data.node.kind
                Picker("Linked frame", selection: binding(snapshot, "frame", data.frame_id)) {
                    ForEach(model.furnitureTargets) { Text($0.title).tag($0.id) }
                }
                if let units = kind.units, let segments = kind.segments {
                    Picker("Units", selection: binding(snapshot, "units", units)) {
                        Text("Metric").tag("metric")
                        Text("Imperial").tag("imperial")
                    }
                    Picker("Style", selection: binding(snapshot, "style", kind.style)) {
                        Text("Alternating").tag("alternating")
                        Text("Ticks").tag("ticks")
                    }
                    Stepper("Segments · \(segments)", value: binding(snapshot, "segments", segments), in: 1...10)
                    if let show = kind.label_format?.show_note {
                        Toggle("Print scale note", isOn: binding(snapshot, "show_note", show))
                    }
                    if let label = data.labels?.last, let unit = data.unit {
                        LabeledContent("Distance", value: "\(label) \(unit)").monospacedDigit()
                    }
                    if let note = data.note { Text(note).font(.caption).foregroundStyle(.secondary) }
                } else if let mode = kind.mode {
                    Picker("North", selection: binding(snapshot, "mode", mode)) {
                        Text("True north").tag("true")
                        Text("Grid north").tag("grid")
                    }
                    Picker("Style", selection: binding(snapshot, "style", kind.style)) {
                        Text("Arrow").tag("arrow")
                        Text("Split").tag("split")
                    }
                    if let angle = data.pageNorth {
                        LabeledContent("From page up", value: FurnitureRecord.angleText(angle))
                            .monospacedDigit().help("Clockwise, measured on the linked frame")
                    }
                }
                if let warning = data.warning { Label(warning, systemImage: "exclamationmark.triangle") }
            }
            if let error { Text(error).foregroundStyle(.red) }
        }
        .disabled(!item.isSelectable || !model.canAddFurniture)
        .onChange(of: model.document.state.refreshGeneration, initial: true) { reload() }
    }

    private func binding<T>(_ source: FurnitureSnapshot, _ key: String, _ current: T) -> Binding<T> {
        Binding(get: { current }, set: { value in
            model.patchFurniture(source, key: key, value: value)
            reload()
        })
    }

    private func reload() {
        do {
            snapshot = try model.readFurniture(item.id)
            error = nil
        } catch {
            snapshot = nil
            self.error = error.localizedDescription
        }
    }
}
