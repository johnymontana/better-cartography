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

    var isInsertion: Bool { items.isEmpty }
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
        guard let observation = gestureOrigin() else {
            refuse("The page changed. Reopen the sheet after the layout refreshes.")
            return
        }
        if textDraft != nil || penDraft != nil {
            refuse("Finish or discard the current drawing or text edit first.")
            return
        }
        var items: [LayoutArtItem] = []
        var bounds: CGRect?
        if forSelection {
            let wanted = Set(selection.items.map(\.id))
            guard !wanted.isEmpty else { return }
            do {
                let json = try document.engine.artList(pageId: observation.pageID)
                items = try JSONDecoder().decode([LayoutArtItem].self, from: Data(json.utf8)).filter { wanted.contains($0.id) }
            } catch { fail(error); return }
            guard items.count == wanted.count, !observation.history.isClosed(),
                  observation.history.incarnationId() == document.engine.documentLifecycleControl().incarnationId(),
                  document.engine.revision() == observation.revision else {
                refuse("The selection changed. Select the artwork again.")
                return
            }
            bounds = items.reduce(CGRect.null) { $0.union($1.bounds) }
        }
        clearError()
        artworkDialog = LayoutArtworkDialog(observation: observation, unit: unit, items: items, bounds: bounds)
    }

    @discardableResult
    func addFireFinder(_ placement: [String: Any], observation: LayoutGestureOrigin) -> Bool {
        guard selectedPage?.id == observation.pageID else { refuse("Select the original page again."); return false }
        var added: String?
        let changed = document.performScopedEngineEdit("Insert Osborne Fire Finder", expectedHistory: observation.history,
                                                       onError: { self.fail($0) }) { engine, admission in
            let data = try JSONSerialization.data(withJSONObject: placement)
            let record = try engine.artAddFireFinder(admission: admission, expectedRevision: observation.revision,
                                                     pageId: observation.pageID, placementJson: String(decoding: data, as: UTF8.self))
            added = (try? JSONDecoder().decode(LayoutArtItem.self, from: Data(record.utf8)))?.id
            return true
        }
        if changed { clearError(); if let added { selectItems([added]) } }
        return changed
    }

    func applyPrecisionEdit(_ request: [String: Any], dialog: LayoutArtworkDialog, align: Bool, name: String) -> Bool {
        let ids = dialog.items.map(\.id)
        guard selectedPage?.id == dialog.observation.pageID, Set(ids) == Set(selection.items.map(\.id)) else {
            refuse("The selected artwork changed. Reopen Transform and Align Selection.")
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
                Text("Place an editable bearing dial, two example sight lines, operating notes and manual references. Each caption and path can be edited on the page.")
                Text("Leave placement blank to fit the panel in the upper right. Enter both coordinates to place its top-left corner.")
                    .foregroundStyle(.secondary)
                field("Left", $x); field("Top", $y); field("Panel width", $width)
            } else {
                Picker("Operation", selection: $operation) {
                    ForEach(["Move", "Size", "Rotate", "Align"], id: \.self) { Text($0) }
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
                    Picker("Align to", selection: $alignTo) {
                        Text("Page").tag("page"); Text("Margins").tag("margins")
                        if dialog.items.count > 1 { Text("Selection").tag("selection") }
                    }
                }
            }
            if let error = model.errorMessage { Text(error).foregroundStyle(.red).accessibilityLabel("Error, " + error) }
            HStack {
                Spacer()
                Button("Cancel", role: .cancel) { model.artworkDialog = nil }.keyboardShortcut(.cancelAction)
                Button(dialog.isInsertion ? "Insert" : "Apply") { if apply() { model.artworkDialog = nil } }
                    .keyboardShortcut(.defaultAction)
            }
        }
        .frame(width: 380).padding(20)
        .onAppear {
            if let b = dialog.bounds {
                x = dialog.unit.format(b.minX); y = dialog.unit.format(b.minY)
                width = dialog.unit.format(b.width); height = dialog.unit.format(b.height)
            }
        }
    }

    private func field(_ label: String, _ value: Binding<String>) -> some View {
        TextField("\(label) (\(dialog.unit.symbol))", text: value)
    }

    private func apply() -> Bool {
        let parse = dialog.unit.parse
        if dialog.isInsertion {
            var placement: [String: Any] = [:]
            if !x.isEmpty || !y.isEmpty {
                guard let left = parse(x), let top = parse(y) else { model.refuse("Enter both Left and Top as lengths."); return false }
                placement["at_pt"] = [left, top]
            }
            if !width.isEmpty {
                guard let w = parse(width) else { model.refuse("Enter a panel width in page units."); return false }
                placement["width_pt"] = w
            }
            return model.addFireFinder(placement, observation: dialog.observation)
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
        default: request = ["edge": edge, "to": alignTo]
        }
        return model.applyPrecisionEdit(request, dialog: dialog, align: operation == "Align", name: "\(operation) Artwork")
    }
}
