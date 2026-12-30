// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

/// Coordinates are the first baseline's centre in the layer CRS. Editing
/// the angle alone must leave an automatically placed name automatic.
struct LabelNumbers {
    private let start: MapPoint
    private let rotation: Double
    var x, y, angle: String

    init(position: MapPoint, angle: Double) {
        start = position
        rotation = angle
        x = String(position.x)
        y = String(position.y)
        self.angle = String(angle)
    }

    private func number(_ input: String) -> Double? {
        guard let n = Double(input.trimmingCharacters(in: .whitespacesAndNewlines)), n.isFinite else { return nil }
        return n
    }

    var issue: String? {
        for (field, input) in [("X", x), ("Y", y), ("Rotation", angle)] where number(input) == nil {
            return "\(field) needs a finite number. Use a decimal point."
        }
        return nil
    }

    func applying(to base: LabelOverride, followsPath: Bool = false) -> LabelOverride? {
        guard let x = number(x), let y = number(y), let angle = number(angle) else { return nil }
        var value = base
        let new = MapPoint(x: x, y: y)
        if new != start { value.position = new }
        if angle != rotation {
            value.rotationDeg = angle
            if followsPath { value.position = new }
        } else if new != start, followsPath {
            value.rotationDeg = rotation
        }
        return value
    }
}

/// Tries below the type, above its rotation handle and beside it. The
/// header offers the same controls when no safe rectangle remains.
enum LabelPalette {
    static let size = CGSize(width: 378, height: 92)
    static func frame(in canvas: CGSize, target: CGRect, rail: CGRect?) -> CGRect? {
        let area = CGRect(origin: .zero, size: canvas).insetBy(dx: 12, dy: 12)
        guard area.width >= size.width, area.height >= size.height else { return nil }
        let x = min(max(area.minX, floor(target.midX - size.width / 2)), area.maxX - size.width)
        let y = min(max(area.minY, floor(target.midY - size.height / 2)), area.maxY - size.height)
        let margin = target.insetBy(dx: -18, dy: -18)
        for origin in [CGPoint(x: x, y: ceil(margin.maxY)), CGPoint(x: x, y: floor(margin.minY - size.height)),
                       CGPoint(x: ceil(margin.maxX), y: y), CGPoint(x: floor(margin.minX - size.width), y: y),
                       CGPoint(x: area.maxX - size.width, y: area.maxY - size.height),
                       CGPoint(x: area.minX, y: area.minY)] {
            let frame = CGRect(origin: origin, size: size)
            if area.contains(frame), !frame.intersects(margin),
               rail?.insetBy(dx: -8, dy: -8).intersects(frame) != true { return frame }
        }
        return nil
    }
}

struct LabelSubject: Equatable {
    let label: PlacedLabel
    let value: LabelOverride
    let locked, protected: Bool
    var angle: Double {
        label.followsPath ? Double(label.rotationDeg) : value.rotationDeg ?? Double(label.rotationDeg)
    }
    var pinned: Bool { value.position != nil }
    var rule: String {
        guard let rule = label.rule, let symbol = label.symbol else { return "Class unavailable" }
        return "Rule \(rule + 1) · Symbol \(symbol + 1)"
    }
}

@MainActor @Observable
final class LabelPanel {
    var subject: LabelSubject?
    var docked = false
    @ObservationIgnored var inspectClass: (LabelSubject) -> Void = { _ in }
    @ObservationIgnored weak var host: NSView?
    @ObservationIgnored weak var editor: CanvasLabelEditor?

    func layout(in canvas: CGSize, target: CGRect?, rail: CGRect?) {
        guard let target, subject != nil else { host?.isHidden = true; docked = false; return }
        guard let frame = LabelPalette.frame(in: canvas, target: target, rail: rail) else {
            host?.isHidden = true
            docked = true
            return
        }
        docked = false
        // MTKView is unflipped. The engine and overlay have a top-left origin.
        host?.frame = CGRect(x: frame.minX, y: canvas.height - frame.maxY, width: frame.width, height: frame.height)
        host?.isHidden = false
    }
}

/// The title, explanation and surrounding padding never steal a canvas pick.
final class LabelPaletteHost: NSHostingView<LabelActions> {
    override func hitTest(_ point: NSPoint) -> NSView? {
        let p = convert(point, from: superview)
        let y = isFlipped ? p.y : bounds.height - p.y
        guard y > 50, y <= 83, p.x >= 10, p.x < bounds.width - 10 else { return nil }
        return super.hitTest(point)
    }
}

struct LabelActions: View {
    let panel: LabelPanel
    @Environment(\.accessibilityReduceTransparency) private var opaque

    var body: some View {
        if let item = panel.subject {
            VStack(alignment: .leading, spacing: 7) {
                HStack(spacing: 6) {
                    if item.locked { Image(systemName: "lock.fill").accessibilityLabel("Locked").help("Unlock the document or layer to edit") }
                    Text(item.label.text).fontWeight(.semibold).truncationMode(.middle).help(item.label.text)
                    Spacer(minLength: 0)
                    Text("#\(String(item.label.featureId)) · \(item.rule)").font(.caption).foregroundStyle(.secondary).fixedSize()
                }
                HStack(spacing: 6) {
                    Text(item.label.followsPath ? "All labels on feature · Rotate pins" : "All labels on this feature")
                    Spacer(minLength: 0)
                    Label(item.protected ? "Protected" : "Unprotected", systemImage: item.protected ? "shield.fill" : "shield")
                        .help("Layer protection from Assistant is separate from pinning a label.")
                        .accessibilityLabel(item.protected ? "Layer protected from Assistant" : "No layer protection from Assistant")
                }.font(.caption).foregroundStyle(.secondary)
                HStack(spacing: 8) {
                    Button("Text…") { panel.editor?.editText(nil) }
                        .help("Edit this feature’s label without changing source data").disabled(item.locked)
                    Button { panel.editor?.editNumbers() } label: {
                        Label("\(item.angle, format: .number.precision(.fractionLength(0...2)))°", systemImage: "rotate.right")
                            .monospacedDigit().frame(maxWidth: .infinity)
                    }.help("Set X, Y and rotation for this label. Arrow keys nudge one point on the map.")
                        .accessibilityLabel("Position and rotation, \(item.angle.formatted(.number.precision(.fractionLength(0...2)))) degrees").disabled(item.locked)
                    Button { panel.editor?.togglePin() } label: {
                        Label(item.pinned ? "Unpin" : "Pin", systemImage: item.pinned ? "pin.slash" : "pin")
                    }.help("Pin fixes position. Layer locks and Assistant protection are separate.").disabled(item.locked)
                    Menu {
                        Button("Inspect Class in Workbench") { panel.inspectClass(item) }
                            .disabled(item.label.rule == nil || item.label.symbol == nil)
                        Divider()
                        Button("Reset Labels on This Feature") { panel.editor?.resetLabel(nil) }
                            .disabled(item.locked || !item.label.overridden)
                        Button("Hide Labels on This Feature") { panel.editor?.hideLabel(nil) }.disabled(item.locked)
                        Divider()
                        Text("[ and ] select names · Return edits")
                        Text("Shift-drag handle to snap 15°")
                    } label: { Image(systemName: "ellipsis.circle") }
                        .menuIndicator(.hidden).fixedSize().accessibilityLabel("More for this label")
                }
            }
            .lineLimit(1).font(.callout).controlSize(.regular)
            .padding(.horizontal, 12)
            .frame(width: LabelPalette.size.width, height: LabelPalette.size.height)
            .background {
                if opaque { RoundedRectangle(cornerRadius: 15).fill(Color(nsColor: .windowBackgroundColor)) }
                else { RoundedRectangle(cornerRadius: 15).fill(.thickMaterial) }
            }
            .overlay { RoundedRectangle(cornerRadius: 15).strokeBorder(Color(nsColor: .separatorColor)) }
            .accessibilityElement(children: .contain)
            .accessibilityLabel("Label override for feature \(item.label.featureId)")
        }
    }
}

struct LabelNumberForm: View {
    @State var draft: LabelNumbers
    let item: LabelSubject
    let panel: LabelPanel
    let valid: () -> Bool
    let validate: (LabelOverride?) -> Void

    var body: some View {
        let canEdit = panel.subject != nil && valid()
        let value = canEdit ? draft.applying(to: item.value, followsPath: item.label.followsPath) : nil
        VStack(alignment: .leading, spacing: 9) {
            Grid(alignment: .leading, horizontalSpacing: 12, verticalSpacing: 10) {
                GridRow { Text("X"); TextField("Baseline X", text: $draft.x).accessibilityLabel("Baseline X, layer coordinates") }
                GridRow { Text("Y"); TextField("Baseline Y", text: $draft.y).accessibilityLabel("Baseline Y, layer coordinates") }
                GridRow { Text("Clockwise °"); TextField("Rotation", text: $draft.angle).accessibilityLabel("Clockwise rotation in degrees") }
            }.monospacedDigit().textFieldStyle(.roundedBorder)
            .onChange(of: value, initial: true) { _, value in validate(value) }
            Text(!canEdit ? "Waiting for the same label. Copy your draft before cancelling if the map changed." :
                    (draft.issue ?? (item.label.followsPath ? "Moving or turning pins a straight baseline." :
                                     "Changing X or Y pins the baseline centre.")))
                .font(.callout).fixedSize(horizontal: false, vertical: true)
        }
    }
}
