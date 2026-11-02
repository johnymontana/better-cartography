// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// The local construction box, not the transformed bounding box. Editing it
/// preserves placement, rotation and appearance, including inside groups.
struct LayoutShapeGeometry: Codable, Equatable {
    let type: String
    var w: Double?
    var h: Double?
    var corner: Double?
    var sides: Int?
    var points: Int?
    var inner: Double?
    var to: [Double]?
}

struct LayoutShapeTarget: Identifiable {
    let id: String
    let owner: DocumentLifecycleControl
    let revision: UInt64
    let geometry: LayoutShapeGeometry
}

extension LayoutWorkspaceModel {
    var selectedShape: LayoutArtItem? {
        let items = selection.items
        guard items.count == 1, [.rect, .ellipse, .polygon, .star, .line].contains(items[0].kind) else { return nil }
        return items[0]
    }

    func shapeTarget(_ id: String) -> LayoutShapeTarget? {
        struct Record: Decodable {
            struct Node: Decodable { let kind: LayoutShapeGeometry }
            let node: Node
        }
        let engine = document.engine, owner = engine.documentLifecycleControl(), rev = engine.revision()
        do {
            let record = try JSONDecoder().decode(Record.self, from: Data(engine.artGet(artId: id).utf8))
            guard !owner.isClosed(), engine.revision() == rev, owner.incarnationId() == engine.documentLifecycleControl().incarnationId() else {
                refuse("The shape changed. Select it again to edit its dimensions."); return nil
            }
            return LayoutShapeTarget(id: id, owner: owner, revision: rev, geometry: record.node.kind)
        } catch { fail(error); return nil }
    }

    @discardableResult
    func setShapeGeometry(_ target: LayoutShapeTarget, _ geometry: LayoutShapeGeometry) -> Bool {
        guard selectedShape?.id == target.id else { refuse("Select this shape again to edit it."); return false }
        var accepted = false
        document.performScopedEngineEdit("Set Shape Dimensions", expectedHistory: target.owner, onError: { self.fail($0) }) { engine, admission in
            let data = try JSONEncoder().encode(geometry)
            let changed = try engine.artShapeSetNative(admission: admission, artId: target.id,
                expectedRevision: target.revision, geometryJson: String(decoding: data, as: UTF8.self))
            accepted = true
            return changed
        }
        if accepted { clearError() }
        return accepted
    }

    @discardableResult
    func expandShape(_ target: LayoutShapeTarget) -> Bool {
        guard selectedShape?.id == target.id else { refuse("Select this shape again to expand it."); return false }
        let changed = document.performScopedEngineEdit("Expand to Path", expectedHistory: target.owner, onError: { self.fail($0) }) { engine, admission in
            try engine.artShapeExpandNative(admission: admission, artId: target.id, expectedRevision: target.revision)
        }
        if changed { clearError(); setSelection([target.id]); _ = chooseTool(.anchor); focusPageCanvas?() }
        return changed
    }
}

@MainActor
struct LayoutShapeInspector: View {
    @Bindable var model: LayoutWorkspaceModel
    let item: LayoutArtItem
    @State private var editing: LayoutShapeTarget?
    @State private var display: LayoutShapeTarget?

    var body: some View {
        Section {
            if let shape = display?.geometry {
                if let w = shape.w, let h = shape.h {
                    LabeledContent("Local size", value: "\(model.unit.label(w)) × \(model.unit.label(h))")
                } else if let to = shape.to, to.count == 2 {
                    LabeledContent("Endpoint offset", value: "\(model.unit.label(to[0])), \(model.unit.label(to[1]))")
                }
            }
            Button("Edit Shape Dimensions…") {
                model.clearError(); editing = model.shapeTarget(item.id)
            }
            Button("Expand to Path") { if let current = display { model.expandShape(current) } }
                .help("Keep the outline and edit its anchors. Undo restores the shape parameters.")
        } header: {
            Label(item.kind.noun.capitalized, systemImage: item.kind.symbol)
        } footer: {
            Text("Dimensions follow the shape’s own axes. Page placement and rotation stay unchanged.")
        }
        .disabled(!item.isSelectable || model.document.isLocked)
        .onChange(of: model.document.state.refreshGeneration, initial: true) { display = model.shapeTarget(item.id) }
        .sheet(item: $editing) { target in
            LayoutShapeDimensions(model: model, target: target, unit: model.unit)
        }
    }
}

/// A modal draft is kept on validation or revision failure; no field mutates
/// the document until Apply. Untouched fields retain full f64 precision.
@MainActor
private struct LayoutShapeDimensions: View {
    let model: LayoutWorkspaceModel
    let target: LayoutShapeTarget
    let unit: LayoutLengthUnit
    @Environment(\.dismiss) private var dismiss
    @State private var values: [String: String] = [:]
    @State private var link = false
    @State private var error: String?
    private var shape: LayoutShapeGeometry { target.geometry }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Shape dimensions").font(.headline)
            Form {
                if let w = shape.w, let h = shape.h {
                    field("Width", initial: unit.format(w), suffix: unit.symbol)
                    field("Height", initial: unit.format(h), suffix: unit.symbol)
                    Toggle("Keep proportions", isOn: $link)
                }
                if shape.type == "rect" { field("Corner radius", initial: unit.format(shape.corner ?? 0), suffix: unit.symbol) }
                if let sides = shape.sides { field("Sides", initial: String(sides)) }
                if let points = shape.points { field("Points", initial: String(points)) }
                if let inner = shape.inner { field("Inner radius", initial: String(format: "%.4g", inner*100), suffix: "%") }
                if let to = shape.to, to.count == 2 {
                    field("Endpoint ΔX", initial: unit.format(to[0]), suffix: unit.symbol)
                    field("Endpoint ΔY", initial: unit.format(to[1]), suffix: unit.symbol)
                }
            }.formStyle(.grouped)
            if let error { Text(error).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true) }
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
                Button("Apply") { apply() }.keyboardShortcut(.defaultAction)
            }
        }.padding(18).frame(minWidth: 340)
        .onAppear { link = shape.type == "ellipse" && shape.w == shape.h }
    }

    private func field(_ name: String, initial: String, suffix: String = "") -> some View {
        LabeledContent(name) {
            HStack(spacing: 4) {
                TextField(name, text: Binding(get: { values[name] ?? initial }, set: { v in
                    values[name] = v == initial ? nil : v; error = nil
                    if link && (name == "Width" || name == "Height"), let w = shape.w, let h = shape.h,
                       let n = unit.parse(v), w > 0, h > 0 {
                        let peer = name == "Width" ? "Height" : "Width"
                        // Display the derived value; Apply computes it from the original ratio.
                        values[peer] = unit.format(name == "Width" ? n*h/w : n*w/h)
                        lastLinkedDimension = name
                    }
                })).labelsHidden().accessibilityLabel(suffix.isEmpty ? name : "\(name) (\(suffix))")
                if !suffix.isEmpty { Text(suffix).foregroundStyle(.secondary) }
            }
        }
    }
    @State private var lastLinkedDimension: String?

    private func apply() {
        var next = shape
        for (name, value) in values {
            if name == "Points" || name == "Sides" {
                guard let n = Int(value.trimmingCharacters(in: .whitespaces)), (3...128).contains(n) else { error = "\(name) must be a whole number from 3 to 128."; return }
                if name == "Points" { next.points = n } else { next.sides = n }
                continue
            }
            if name == "Inner radius" {
                guard let n = Double(value), n.isFinite, n > 0, n < 100 else { error = "Inner radius must be between 0 and 100 percent."; return }
                next.inner = n/100; continue
            }
            guard let n = unit.parse(value) else { error = "Enter a length for \(name.lowercased()), for example 40 mm."; return }
            switch name {
            case "Width": next.w = n
            case "Height": next.h = n
            case "Corner radius": next.corner = n
            case "Endpoint ΔX": next.to?[0] = n
            case "Endpoint ΔY": next.to?[1] = n
            default: break
            }
        }
        if link, let w = shape.w, let h = shape.h, let anchor = lastLinkedDimension {
            if anchor == "Width", let width = next.w { next.h = width*h/w }
            if anchor == "Height", let height = next.h { next.w = height*w/h }
        }
        if model.setShapeGeometry(target, next) { dismiss() }
        else { error = model.errorMessage ?? "The shape could not be changed." }
    }
}
