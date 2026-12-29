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

    func applying(to base: LabelOverride) -> LabelOverride? {
        func number(_ input: String) -> Double? {
            guard let n = Double(input.trimmingCharacters(in: .whitespacesAndNewlines)), n.isFinite else { return nil }
            return n
        }
        guard let x = number(x), let y = number(y), let angle = number(angle) else { return nil }
        var value = base
        let new = MapPoint(x: x, y: y)
        if new != start { value.position = new }
        if angle != rotation { value.rotationDeg = angle }
        return value
    }
}

/// Tries below the type, above its rotation handle and beside it. The
/// header offers the same controls when no safe rectangle remains.
enum LabelPalette {
    static let size = CGSize(width: 372, height: 76)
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
    let rule: String
    let locked, protected: Bool
    var angle: Double { value.rotationDeg ?? Double(label.rotationDeg) }
    var pinned: Bool { value.position != nil }

    static func scope(_ rows: [CanvasLabelReport.Decision]) -> String {
        let visible = rows.filter { $0.placed > 0 }
        if visible.count == 1, let row = visible.first {
            return "Rule \(row.rule + 1) · Symbol \(row.symbol + 1)"
        }
        return visible.isEmpty ? "Class unavailable" : "\(visible.count) classes"
    }
}

@MainActor @Observable
final class LabelPanel {
    var subject: LabelSubject?
    var docked = false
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
                HStack(spacing: 8) {
                    Button("Text…") { panel.editor?.editText(nil) }
                        .help("Edit this feature’s label without changing source data")
                    Button { panel.editor?.editNumbers() } label: {
                        Label("\(item.angle, format: .number.precision(.fractionLength(0...2)))°", systemImage: "rotate.right")
                            .monospacedDigit().frame(maxWidth: .infinity)
                    }.help("Set X, Y and rotation for this label. Arrow keys nudge one point on the map.")
                        .accessibilityLabel("Position and rotation, \(item.angle) degrees")
                    Button { panel.editor?.togglePin() } label: {
                        Label(item.pinned ? "Unpin" : "Pin", systemImage: item.pinned ? "pin.slash" : "pin")
                    }.help("Pin fixes position. Layer locks and Assistant protection are separate.")
                    Menu {
                        Button("Reset This Label") { panel.editor?.resetLabel(nil) }
                            .disabled(!item.label.overridden)
                        Button("Hide This Label") { panel.editor?.hideLabel(nil) }
                        Divider()
                        Text(item.protected ? "Layer protected from Assistant" : "No layer protection from Assistant")
                        Text("Shift-drag handle to snap 15°")
                    } label: { Image(systemName: "ellipsis.circle") }
                        .menuIndicator(.hidden).fixedSize().accessibilityLabel("More for this label")
                }.disabled(item.locked)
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
    let base: LabelOverride
    let validate: (LabelOverride?) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 9) {
            Grid(alignment: .leading, horizontalSpacing: 12, verticalSpacing: 10) {
                GridRow { Text("X"); TextField("Baseline X", text: $draft.x) }
                GridRow { Text("Y"); TextField("Baseline Y", text: $draft.y) }
                GridRow { Text("Clockwise °"); TextField("Rotation", text: $draft.angle) }
            }.monospacedDigit().textFieldStyle(.roundedBorder)
            .onChange(of: draft.applying(to: base), initial: true) { _, value in validate(value) }
            Text(draft.applying(to: base) == nil ? "Enter three finite numbers with decimal points." :
                    "Changing X or Y pins the baseline centre.").font(.callout)
        }
    }
}
