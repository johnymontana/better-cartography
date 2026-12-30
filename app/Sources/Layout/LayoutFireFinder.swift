// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

/// The page and selection inspected when a sheet opened. Its geometry and
/// unit remain fixed until Apply, which checks the same history and revision.
struct LayoutArtworkDialog: Identifiable {
    let id = UUID()
    let observation: LayoutGestureOrigin
    let unit: LayoutLengthUnit
    let items: [LayoutArtItem]
    let bounds: CGRect?

    let source: SpecialistSelection

    @MainActor func canInsert(in layout: LayoutWorkspaceModel) -> Bool {
        !layout.document.isLocked && isInsertion && layout.artworkDialog?.id == id && observation.pageID == layout.selectedPage?.id &&
            source.matches(layout, history: observation.history, revision: observation.revision)
    }

    var isInsertion: Bool { items.isEmpty }
    var scope: StudioArtworkScope? { bounds.map { StudioArtworkScope(items: items, bounds: $0, unit: unit) } }
    var selectionName: String { scope?.title ?? "" }
    var itemNames: [String] { scope?.names ?? [] }
}

extension MapWindowController {
    @IBAction func insertFireFinder(_ sender: Any?) {
        guard canAddMapFrame else { return }
        layoutWorkspace?.model.presentArtworkDialog(forSelection: false)
    }

    @IBAction func transformAndAlignArtwork(_ sender: Any?) {
        guard canAddMapFrame else { return }
        layoutWorkspace?.model.presentArtworkDialog(forSelection: true)
    }
}

extension LayoutWorkspaceModel {
    func presentArtworkDialog(forSelection: Bool) {
        guard artworkDialog == nil else { return }
        guard canOpenPrecision else {
            refuse("Finish the active edit or return to the page before opening a new operation.")
            return
        }
        guard let observation = gestureOrigin() else {
            refuse("The page changed. Reopen the sheet after the layout refreshes.")
            return
        }
        var items: [LayoutArtItem] = []
        var bounds: CGRect?
        if forSelection {
            let wanted = Set(selection.ids)
            guard !wanted.isEmpty else { return }
            do {
                let json = try document.engine.artList(pageId: observation.pageID)
                let page = try JSONDecoder().decode([LayoutArtItem].self, from: Data(json.utf8))
                items = page.filter { wanted.contains($0.id) }
                if let reason = StudioArtworkScope.refusal(for: items, on: page) { refuse(reason); return }
            } catch { fail(error); return }
            guard items.count == wanted.count, !observation.history.isClosed(),
                  observation.history.incarnationId() == document.engine.documentLifecycleControl().incarnationId(),
                  document.engine.revision() == observation.revision else {
                refuse("The selection changed. Select the artwork again.")
                return
            }
            guard let box = LayoutPageSelection.union(items), box == selection.bounds else {
                refuse("The artwork bounds changed. Select the artwork again.")
                return
            }
            bounds = box
        }
        clearError()
        artworkDialog = LayoutArtworkDialog(observation: observation, unit: unit, items: items, bounds: bounds,
                                             source: SpecialistSelection(self))
    }

    @discardableResult
    func insertFireFinder(_ preview: FireFinderPreview, dialog: LayoutArtworkDialog) -> Bool {
        guard !document.isLocked else { refuse(SpecialistSelection.locked); return false }
        guard dialog.canInsert(in: self), dialog.observation.pageID == preview.target, dialog.unit == preview.unit,
              selectedPage?.sizePt == preview.page.sizePt else {
            refuse(SpecialistSelection.stale)
            return false
        }
        return addFireFinder(json: preview.json, observation: dialog.observation)
    }

    private func addFireFinder(json: String, observation: LayoutGestureOrigin) -> Bool {
        guard selectedPage?.id == observation.pageID else { refuse("Select the original page again."); return false }
        var added: String?
        let changed = document.performScopedEngineEdit("Insert Osborne Fire Finder", expectedHistory: observation.history,
                                                       onError: { self.fail($0) }) { engine, admission in
            let record = try engine.artAddFireFinder(admission: admission, expectedRevision: observation.revision,
                                                     pageId: observation.pageID, placementJson: json)
            added = (try? JSONDecoder().decode(LayoutArtItem.self, from: Data(record.utf8)))?.id
            return true
        }
        if changed { clearError(); if let added { selectItems([added]) } }
        return changed
    }

    func applyPrecisionEdit(_ request: [String: Any], dialog: LayoutArtworkDialog, align: Bool, name: String) -> Bool {
        let ids = dialog.items.map(\.id)
        guard selectedPage?.id == dialog.observation.pageID, Set(ids) == Set(selection.ids), !ids.isEmpty else {
            refuse("The selected artwork changed. Reopen Transform and Align Selection.")
            return false
        }
        guard canSwitchSheet, activeFrameContents == nil, crop == nil, !document.isLocked else {
            refuse("Finish the active edit before transforming the selection.")
            return false
        }
        var refused = false
        document.performScopedEngineEdit(name, expectedHistory: dialog.observation.history,
                                         onError: { refused = true; self.fail($0) }) { engine, admission in
            var args = request
            args["art_ids"] = ids
            let data = try JSONSerialization.data(withJSONObject: args)
            let json = String(decoding: data, as: UTF8.self)
            if align {
                return try engine.artAlignNative(admission: admission, expectedRevision: dialog.observation.revision, requestJson: json)
            }
            return try engine.artTransformNative(admission: admission, expectedRevision: dialog.observation.revision, requestJson: json)
        }
        if !refused { clearError() }
        return !refused
    }
}

@MainActor
struct LayoutArtworkSheet: View {
    let model: LayoutWorkspaceModel
    let dialog: LayoutArtworkDialog
    @State private var firePreview: FireFinderPreview?
    private var placement: FireFinderPlacementDraft {
        .init(left: x, top: y, width: width)
    }
    @State private var operation = "Move"
    @State private var x = ""
    @State private var y = ""
    @State private var width = ""
    @State private var height = ""
    @State private var angle = ""
    @State private var edge = "left"
    @State private var alignTo = "page"
    @State private var keepStrokeWidth = false

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(dialog.isInsertion ? "Insert Osborne Fire Finder" : "Transform and Align Selection").font(.title2.bold())
            if dialog.isInsertion {
                if model.document.isLocked {
                    Label(SpecialistSelection.locked, systemImage: "lock")
                } else if let page = model.selectedPage, dialog.canInsert(in: model) {
                    Text("\(page.name) · Placement only").font(.headline).lineLimit(1)
                    FireFinderPlacementView(page: page, draft: placement, unit: dialog.unit, preview: $firePreview)
                } else {
                    Label(SpecialistSelection.stale, systemImage: "exclamationmark.triangle")
                }
                Text("Editable example bearings and notes. Other artwork is hidden here.")
                    .fixedSize(horizontal: false, vertical: true)
                Text("Leave blank for the upper right, or enter both trim offsets.")
                    .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                HStack(spacing: 12) {
                    placementField("Left", $x)
                    placementField("Top", $y)
                    placementField("Panel width", $width)
                }
            } else {
                if let scope = dialog.scope {
                    HStack {
                        Text(dialog.selectionName).fontWeight(.medium).lineLimit(1).truncationMode(.middle)
                        Spacer()
                        Text(scope.dimensions).monospacedDigit()
                    }
                    if dialog.items.count > 1 {
                        ScrollView {
                            Text(dialog.itemNames.joined(separator: " · ")).frame(maxWidth: .infinity, alignment: .leading)
                        }
                        .frame(maxHeight: 52)
                        .font(.callout).foregroundStyle(.secondary)
                    }
                }
                Picker("Operation", selection: $operation) {
                    ForEach(["Move", "Size", "Rotate", "Align", "Distribute"], id: \.self) { op in
                        Text(op).tag(op)
                    }
                }.pickerStyle(.segmented)
                switch operation {
                case "Move": field("Left", $x); field("Top", $y)
                case "Size":
                    field("Width", $width); field("Height", $height)
                    Toggle("Keep stroke widths", isOn: $keepStrokeWidth)
                    Text("Size uses the page-aligned bounds. The top-left corner stays fixed.").foregroundStyle(.secondary)
                case "Rotate":
                    TextField("Turn clockwise by (degrees)", text: $angle)
                    Text("The centre of the selection stays fixed.").foregroundStyle(.secondary)
                default:
                    Picker("Edge", selection: $edge) {
                        ForEach(["left", "center", "right", "top", "middle", "bottom"], id: \.self) { Text($0.capitalized).tag($0) }
                    }
                    Picker(operation == "Align" ? "Align to" : "Distribute across", selection: $alignTo) {
                        Text("Page").tag("page"); Text("Margins").tag("margins")
                        if dialog.items.count > 1 { Text("Selection").tag("selection") }
                    }
                    if operation == "Distribute" {
                        Text(dialog.items.count < 3
                             ? "Select at least three items to distribute."
                             : "Space the chosen edges or centre lines evenly. Positions follow the current order on that axis.")
                            .foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                }
            }
            if let error = model.errorMessage { Text(error).foregroundStyle(.red).accessibilityLabel("Error, " + error) }
            HStack {
                Spacer()
                Button("Cancel", role: .cancel) { model.artworkDialog = nil }.keyboardShortcut(.cancelAction)
                Button(dialog.isInsertion ? "Insert" : "Apply") { if apply() { model.artworkDialog = nil } }
                    .disabled(dialog.isInsertion
                              ? !dialog.canInsert(in: model) || firePreview?.draft != placement
                              : operation == "Distribute" && dialog.items.count < 3)
                    .keyboardShortcut(.defaultAction)
            }
        }
        .frame(width: 424).padding(20)
        .onAppear {
            if let b = dialog.bounds {
                x = dialog.unit.format(b.minX); y = dialog.unit.format(b.minY)
                width = dialog.unit.format(b.width); height = dialog.unit.format(b.height)
            }
        }
    }

    private func placementField(_ label: String, _ value: Binding<String>) -> some View {
        let title = "\(label) (\(dialog.unit.symbol))"
        return VStack(alignment: .leading, spacing: 4) {
            Text(title).font(.callout).foregroundStyle(.secondary).accessibilityHidden(true)
            TextField(title, text: value, prompt: Text("Auto")).labelsHidden()
                .accessibilityLabel(title).monospacedDigit()
        }.frame(maxWidth: .infinity)
    }

    private func field(_ label: String, _ value: Binding<String>) -> some View {
        TextField("\(label) (\(dialog.unit.symbol))", text: value)
    }

    private func apply() -> Bool {
        let parse = dialog.unit.parse
        if dialog.isInsertion {
            guard let firePreview, firePreview.draft == placement else { return false }
            return model.insertFireFinder(firePreview, dialog: dialog)
        }
        guard let b = dialog.bounds else { return false }
        func value(_ text: String, original: Double) -> Double? { text == dialog.unit.format(original) ? original : parse(text) }
        var request: [String: Any]
        switch operation {
        case "Move":
            guard let left = value(x, original: b.minX), let top = value(y, original: b.minY)
            else { model.refuse("Enter a length for both Left and Top."); return false }
            request = ["op": ["type": "move", "dx_pt": left-b.minX, "dy_pt": top-b.minY]]
        case "Size":
            guard let w = value(width, original: b.width), let h = value(height, original: b.height),
                  w >= 0, h >= 0, (w == 0) == (b.width == 0), (h == 0) == (b.height == 0)
            else { model.refuse("Choose positive dimensions. A straight line may keep its existing zero width or height."); return false }
            request = ["op": ["type": "scale", "sx": b.width == 0 ? 1 : w/b.width,
                              "sy": b.height == 0 ? 1 : h/b.height, "keep_stroke_width": keepStrokeWidth],
                       "origin_pt": [b.minX, b.minY]]
        case "Rotate":
            guard let a = Double(angle), a.isFinite else { model.refuse("Enter the clockwise turn in degrees."); return false }
            request = ["op": ["type": "rotate", "angle_deg": a]]
        default:
            return model.placeArtwork(dialog, edge: edge, relativeTo: alignTo, distribute: operation == "Distribute")
        }
        return model.applyPrecisionEdit(request, dialog: dialog, align: false, name: "\(operation) Artwork")
    }
}
