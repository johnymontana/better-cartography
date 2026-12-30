// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import CartoEngine
import SwiftUI

struct ArtworkAppearanceRecord: Decodable {
    struct Slot: Decodable, Identifiable {
        struct Kind: Decodable { var type: String; var width_pt: Double? }
        struct Paint: Decodable {
            struct Stop: Decodable { var offset: Double; var color: String; var swatch: String? }
            var type: String
            var swatch: String?
            var color: JSONValue?
            var shape, units, asset: String?
            var start, end, origin_pt: [Double]?
            var stops: [Stop]?
            var scale, rotation_deg: Double?
        }
        var id: String
        var kind: Kind
        var paint: Paint
        var opacity: Double?
        var blend: String?
        var enabled: Bool?
        var overprint: Bool?
    }
    struct Handles: Decodable {
        var slot_id: String
        var start_pt, end_pt: [Double]
    }
    var slots: [Slot]
    var gradient_handles: [Handles]?
}

struct ArtworkSlotDraft: Equatable {
    struct Stop: Identifiable, Equatable {
        let id = UUID()
        var offset: String
        var color: String { didSet { if color != oldValue { swatch = nil } } }
        var swatch: String?
    }
    var enabled = true
    var overprint = false
    var opacity = "1"
    var blend = "normal"
    var width = "2"
    var type = "solid"
    var color = ""
    private var initialColor = ""
    var units = "object"
    var x1 = "0", y1 = "0.5", x2 = "1", y2 = "0.5"
    var stops = [Stop(offset: "0", color: "#d9eef0"), Stop(offset: "1", color: "#266578")]
    var asset = ""
    var scale = "1", originX = "0", originY = "0", rotation = "0"

    init() {}
    init(slot: ArtworkAppearanceRecord.Slot) {
        self.init()
        enabled = slot.enabled ?? true
        overprint = slot.overprint ?? false
        opacity = String(slot.opacity ?? 1)
        blend = slot.blend ?? "normal"
        width = String(slot.kind.width_pt ?? 2)
        let paint = slot.paint
        type = paint.type == "gradient" ? (paint.shape ?? "linear") : paint.type
        if case let .string(hex)? = paint.color { color = hex; initialColor = hex }
        units = paint.units ?? "object"
        if let a = paint.start, a.count == 2 { x1 = String(a[0]); y1 = String(a[1]) }
        if let b = paint.end, b.count == 2 { x2 = String(b[0]); y2 = String(b[1]) }
        if let stops = paint.stops { self.stops = stops.map { Stop(offset: String($0.offset), color: $0.color, swatch: $0.swatch) } }
        asset = paint.asset ?? ""
        scale = String(paint.scale ?? 1)
        rotation = String(paint.rotation_deg ?? 0)
        if let xy = paint.origin_pt, xy.count == 2 { originX = String(xy[0]); originY = String(xy[1]) }
    }

    func replacesPaint(in slot: ArtworkAppearanceRecord.Slot) -> Bool {
        guard slot.paint.type == "solid" else { return false }
        return type != "solid" || (!color.isEmpty && color != initialColor)
    }

    func supportsInkOverprint(in slot: ArtworkAppearanceRecord.Slot) -> Bool {
        guard type == "solid", !replacesPaint(in: slot), let paint = slot.paint.color else { return false }
        let model = LayoutInk(paint).mode
        return model == "Spot" || model == "CMYK"
    }

    func patch(stroke: Bool) throws -> [String: Any] {
        func number(_ text: String, _ name: String) throws -> Double {
            guard let value = Double(text), value.isFinite else {
                throw NSError(domain: "ArtworkAppearance", code: 1, userInfo: [NSLocalizedDescriptionKey: "Enter a finite number for " + name + "."])
            }
            return value
        }
        var patch: [String: Any] = ["enabled": enabled, "overprint": overprint, "opacity": try number(opacity, "opacity"), "blend": blend]
        if stroke { patch["width_pt"] = try number(width, "stroke width") }
        switch type {
        case "linear", "radial":
            patch["surface"] = [
                "type": "gradient", "shape": type, "units": units,
                "start": [try number(x1, "start X"), try number(y1, "start Y")],
                "end": [try number(x2, "end X"), try number(y2, "end Y")],
                "stops": try stops.map { stop -> [String: Any] in
                    var entry: [String: Any] = ["offset": try number(stop.offset, "stop position"), "color": stop.color]
                    entry["swatch"] = stop.swatch
                    return entry
                }
            ] as [String: Any]
        case "pattern":
            patch["surface"] = ["type": "pattern", "asset": asset, "scale": try number(scale, "pattern scale"),
                                "origin_pt": [try number(originX, "origin X"), try number(originY, "origin Y")],
                                "rotation_deg": try number(rotation, "pattern rotation")] as [String: Any]
        default:
            if !color.isEmpty, color != initialColor { patch["paint"] = color }
        }
        return patch
    }
}

/// Unapplied slot fields are kept with their original selection, revision
/// and document when the user inspects another item.
struct ArtworkAppearanceDraftState {
    let record: ArtworkAppearanceRecord
    let selected: String
    let draft, baseline: ArtworkSlotDraft
    let revision: UInt64
    let owner: DocumentLifecycleControl
    let angle: String
}

@MainActor
struct ArtworkAppearanceInspector: View {
    @Bindable var model: LayoutWorkspaceModel
    let item: LayoutArtItem
    @State private var record: ArtworkAppearanceRecord?
    @State private var selected = ""
    @State private var draft = ArtworkSlotDraft()
    @State private var savedDraft = ArtworkSlotDraft()
    @State private var owner: DocumentLifecycleControl?
    @State private var revision: UInt64 = 0
    @State private var failure: String?
    @State private var angle = "0"
    private var slot: ArtworkAppearanceRecord.Slot? { record?.slots.first { $0.id == selected } }

    var body: some View {
        Section("Appearance · " + item.name) {
            if item.graphicStyle != nil {
                Label("Linked graphic style", systemImage: "link")
                Text("Edit the definition in Symbols, or detach this item there to change its local fill and stroke.")
                    .font(.callout)
            } else if let record {
                if !record.slots.isEmpty {
                    Picker("Slot · bottom first", selection: $selected) {
                        ForEach(Array(record.slots.enumerated()), id: \.element.id) { i, slot in
                            Text("\(i + 1). " + slot.kind.type.capitalized + (slot.enabled == false ? " (off)" : "")).tag(slot.id)
                        }
                    }.disabled(draft != savedDraft).onChange(of: selected) { _, _ in if draft == savedDraft { selectSlot() } }
                }
                HStack {
                    Button("Add Fill") { add("fill") }
                    Button("Add Stroke") { add("stroke") }
                }.disabled(draft != savedDraft)
                if let slot {
                    HStack {
                        Button("Duplicate") { send(["action": "duplicate", "slot_id": selected], "Duplicate Appearance Slot", selectNew: true) }
                        Button("Remove") { send(["action": "remove", "slot_id": selected], "Remove Appearance Slot") }
                    }.disabled(draft != savedDraft)
                    HStack {
                        Button("Move Down") { reorder(-1) }.disabled(record.slots.first?.id == selected)
                        Button("Move Up") { reorder(1) }.disabled(record.slots.last?.id == selected)
                    }
                    .disabled(draft != savedDraft)
                    Label("Local \(slot.kind.type) · \(item.name)", systemImage: "square.on.square")
                        .font(.callout).foregroundStyle(.secondary)
                    if let paint = slot.paint.color {
                        let ink = LayoutInk(paint)
                        Text((slot.paint.swatch == nil ? "Direct " : "Linked ") + ink.mode + " · " + ink.label)
                            .font(.caption).textSelection(.enabled)
                        if draft.replacesPaint(in: slot) {
                            Label("Replaces this paint locally. The shared definition stays unchanged.", systemImage: "exclamationmark.triangle")
                                .font(.caption).foregroundStyle(.orange)
                        }
                    }
                    Toggle("Slot enabled", isOn: $draft.enabled)
                    Toggle("Request overprint", isOn: $draft.overprint)
                        .disabled(!draft.overprint && !draft.supportsInkOverprint(in: slot))
                    if draft.supportsInkOverprint(in: slot) {
                        Text("Check Separations. Isolated blend groups can knock out underlying inks.")
                            .font(.caption).foregroundStyle(.secondary)
                    } else {
                        Text("PDF knocks out this paint. Only solid CMYK and spot inks can overprint.")
                            .font(.caption).foregroundStyle(.secondary)
                    }
                    TextField("Slot opacity (0–1)", text: $draft.opacity)
                    Picker("Slot blend", selection: $draft.blend) {
                        ForEach(BlendModes.all, id: \.self) { Text(BlendModes.title($0)).tag($0) }
                    }
                    if slot.kind.type == "stroke" { TextField("Stroke width (pt)", text: $draft.width) }
                    Picker("Paint", selection: $draft.type) {
                        Text("Solid").tag("solid"); Text("Linear gradient").tag("linear")
                        Text("Radial gradient").tag("radial"); Text("Package pattern").tag("pattern")
                    }
                    .onChange(of: draft.type) { _, kind in
                        if kind == "solid", slot.paint.type != "solid", draft.color.isEmpty { draft.color = "#364854" }
                    }
                    if draft.type == "solid" {
                        TextField("Local RGB (hex)", text: $draft.color, prompt: Text("Keep current ink"))
                    } else if draft.type == "pattern" {
                        patternFields
                    } else {
                        gradientFields
                    }
                    Button("Apply to Slot") {
                        do { send(["action": "set", "slot_id": selected, "patch": try draft.patch(stroke: slot.kind.type == "stroke")], "Edit Appearance Slot") }
                        catch { failure = error.localizedDescription }
                    }
                    if draft != savedDraft { Button("Discard Slot Changes") { selectSlot() } }
                    if let ends = record.gradient_handles?.first(where: { $0.slot_id == selected }), let owner {
                        Button("Edit Gradient Handles on Page") {
                            model.gradientHandles = ArtworkGradientOverlayState(itemID: item.id, handles: ends, revision: revision, owner: owner)
                        }.disabled(draft != savedDraft)
                    }
                }
            }
            if let failure { Text(failure).foregroundStyle(.red).textSelection(.enabled) }
            Button("Reload Appearance") { reload() }
        }
        .onAppear {
            if let held = model.appearanceDrafts.removeValue(forKey: item.id),
               held.owner.sharesHistoryWith(other: model.document.engine.documentLifecycleControl()) {
                record = held.record
                selected = held.selected
                savedDraft = held.baseline
                draft = held.draft
                revision = held.revision
                owner = held.owner
                angle = held.angle
            } else { reload() }
        }
        .onChange(of: draft) { _, pending in
            // A direct drag is a separate commit. Finish the form draft first.
            if pending != savedDraft, model.gradientHandles?.itemID == item.id { model.gradientHandles = nil }
        }
        .onChange(of: model.appearanceGestureGeneration) { _, _ in
            let wasEditing = model.gradientHandles?.itemID == item.id
            reload()
            if wasEditing, let ends = record?.gradient_handles?.first(where: { $0.slot_id == selected }), let owner {
                model.gradientHandles = ArtworkGradientOverlayState(itemID: item.id, handles: ends, revision: revision, owner: owner)
            }
        }
        .onChange(of: model.document.state.pageGeneration) { _, _ in
            if model.gradientHandles == nil, draft == savedDraft, revision != model.document.engine.revision() { reload() }
        }
        .onDisappear {
            if draft != savedDraft, let record, let owner {
                model.appearanceDrafts[item.id] = .init(record: record, selected: selected, draft: draft, baseline: savedDraft,
                                                        revision: revision, owner: owner, angle: angle)
            }
            if model.gradientHandles?.itemID == item.id { model.gradientHandles = nil }
        }
    }

    @ViewBuilder private var patternFields: some View {
        let assets = model.document.engine.listAssets().filter { ["png", "svg"].contains($0.kind) }
        Picker("Pattern asset", selection: $draft.asset) {
            Text("Choose package asset").tag("")
            ForEach(assets, id: \.name) { Text($0.name).tag($0.name) }
        }
        Text("Use File → Import Symbol… to add a PNG or SVG tile to the document.").font(.caption)
        TextField("Scale (pt per pixel)", text: $draft.scale)
        TextField("Pattern origin X (pt)", text: $draft.originX)
        TextField("Pattern origin Y (pt)", text: $draft.originY)
        TextField("Pattern rotation (°)", text: $draft.rotation)
    }

    @ViewBuilder private var gradientFields: some View {
        Text("\(draft.stops.count) stops · \(draft.stops.filter { $0.swatch != nil }.count) linked")
            .font(.caption).foregroundStyle(.secondary)
        Text("Editing a stop color replaces its link with local RGB.").font(.caption)
        Picker("Gradient coordinates", selection: $draft.units) {
            Text("Object fractions").tag("object"); Text("Page points").tag("page")
        }
        TextField("Start X", text: $draft.x1); TextField("Start Y", text: $draft.y1)
        TextField("End X", text: $draft.x2); TextField("End Y", text: $draft.y2)
        HStack {
            TextField("Angle (°)", text: $angle)
            Button("Set Angle") {
                @MainActor func finite(_ text: String, _ name: String) -> Double? {
                    guard let value = Double(text), value.isFinite else {
                        failure = "Enter a finite number for \(name)."
                        return nil
                    }
                    return value
                }
                guard let a = finite(angle, "Angle"), let x = finite(draft.x1, "Start X"),
                      let y = finite(draft.y1, "Start Y"), let endX = finite(draft.x2, "End X"),
                      let endY = finite(draft.y2, "End Y") else { return }
                failure = nil
                let length = hypot(endX - x, endY - y), radians = a * .pi / 180
                draft.x2 = String(x + length * cos(radians))
                draft.y2 = String(y + length * sin(radians))
            }
        }
        ForEach($draft.stops) { $stop in
            HStack {
                TextField("Stop offset", text: $stop.offset)
                TextField("Stop color", text: $stop.color)
                Button { draft.stops.removeAll { $0.id == stop.id } } label: { Image(systemName: "minus.circle") }
                    .accessibilityLabel("Remove stop at " + stop.offset).disabled(draft.stops.count <= 2)
            }
        }
        Button("Add Gradient Stop") {
            let i = max(1, draft.stops.count - 1)
            let low = Double(draft.stops[i - 1].offset) ?? 0, high = Double(draft.stops[i].offset) ?? 1
            draft.stops.insert(.init(offset: String((low + high) / 2), color: "#ffffff"), at: i)
        }.disabled(draft.stops.count >= 32)
    }

    private func reload(prefer: String? = nil, excluding: Set<String> = []) {
        do {
            let engine = model.document.engine
            let observed = engine.documentLifecycleControl(), stamp = engine.revision()
            let data = Data(try engine.artAppearanceGet(artId: item.id).utf8)
            let next = try JSONDecoder().decode(ArtworkAppearanceRecord.self, from: data)
            let keep = prefer ?? selected
            selected = next.slots.first(where: { !excluding.isEmpty && !excluding.contains($0.id) })?.id
                ?? next.slots.first(where: { $0.id == keep })?.id ?? next.slots.first?.id ?? ""
            record = next; owner = observed; revision = stamp
            failure = nil; selectSlot()
        } catch { failure = error.localizedDescription }
    }

    private func selectSlot() {
        if let slot {
            draft = ArtworkSlotDraft(slot: slot)
            savedDraft = draft
            if let x = Double(draft.x1), let y = Double(draft.y1), let ex = Double(draft.x2), let ey = Double(draft.y2) {
                angle = String(atan2(ey-y, ex-x) * 180 / .pi)
            }
        }
        model.gradientHandles = nil
    }
    private func add(_ kind: String) {
        var spec: [String: Any] = ["kind": kind, "paint": "#364854"]
        if kind == "stroke" { spec["width_pt"] = 2 }
        send(["action": "add", "spec": spec], "Add Appearance Slot", selectNew: true)
    }
    private func reorder(_ delta: Int) {
        guard var ids = record?.slots.map(\.id), let i = ids.firstIndex(of: selected), ids.indices.contains(i + delta) else { return }
        ids.swapAt(i, i + delta)
        send(["action": "reorder", "slot_ids": ids], "Reorder Appearance Slots")
    }
    private func send(_ edit: [String: Any], _ label: String, selectNew: Bool = false) {
        guard let owner else { return }
        let previous = Set(record?.slots.map(\.id) ?? [])
        var refused = false
        model.document.applyArtworkAppearanceEdit(edit, label: label, artID: item.id, revision: revision, owner: owner) { error in
            refused = true
            failure = tableErrorMessage(error)
        }
        if !refused { reload(excluding: selectNew ? previous : []) }
    }
}

extension MapDocument {
    /// The inspector and the direct page handles submit the same revision-bound command.
    @MainActor @discardableResult
    func applyArtworkAppearanceEdit(_ edit: [String: Any], label: String, artID: String,
                                    revision: UInt64, owner: DocumentLifecycleControl,
                                    onError: @escaping (Error) -> Void) -> Bool {
        do {
            let data = try JSONSerialization.data(withJSONObject: edit)
            let json = String(decoding: data, as: UTF8.self)
            return performScopedEngineEdit(label, expectedHistory: owner, onError: onError) { engine, admission in
                try engine.artAppearanceEditNative(admission: admission, artId: artID, expectedRevision: revision, editJson: json)
            }
        } catch {
            onError(error)
            return false
        }
    }
}
