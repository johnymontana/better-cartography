// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine

/// The Labels tool owns only selection and a drag preview. Every persisted
/// change goes through the engine on mouse up, as one document undo step.
@MainActor
final class CanvasLabelEditor: NSObject {
    private let document: MapDocument
    private let overlay: LabelOverlayView
    var permitsInput: () -> Bool = { true }
    private var labels: [PlacedLabel] = []
    /// Escape rolls back the preview, leaving settled hit targets available.
    func cancelDrag() {
        guard drag != nil else { return }
        drag = nil
        drawSelection()
    }
    private var selectedID: LabelID?
    private var selectedOverride = LabelOverride(position: nil, rotationDeg: nil, hidden: false, text: nil)
    var hasActiveGesture: Bool { drag != nil }
    private var drag: Drag?
    var enabled = false {
        didSet { if !enabled { clearSelection() }; suspend() }
    }

    private struct LabelID: Equatable {
        let layer: String
        let feature: Int64
        init(_ label: PlacedLabel) { layer = label.layerId; feature = label.featureId }
    }
    private struct Drag {
        let label: PlacedLabel
        let start: CGPoint
        let rotating: Bool
        var end: CGPoint
        var rotation: Double
    }
    private var selected: PlacedLabel? { labels.last { LabelID($0) == selectedID } }
    private var locked: Bool { selectedID.map { document.state.isLocked($0.layer) } ?? true }

    init(document: MapDocument, overlay: LabelOverlayView) {
        self.document = document
        self.overlay = overlay
    }

    /// Called after a current settled frame, including the scene-ready
    /// redraw. Keeping identity across an absent/hidden label lets undo bring
    /// the selection back when its feature is placed again.
    func refresh() {
        guard enabled, drag == nil else { return }
        labels = document.engine.placedLabels()
        if let selected { readOverride(for: selected) }
        drawSelection()
    }

    /// Cached quads no longer describe the pixels during pan/zoom, resize,
    /// or a scene rebuild. Never hit-test them or leave them on screen.
    func suspend() {
        labels = []
        drag = nil
        overlay.clear()
    }

    func clearSelection() {
        selectedID = nil
        drag = nil
        overlay.clear()
        if document.state.selectedLabel != nil { document.state.selectedLabel = nil }
    }

    func mouseDown(at point: CGPoint, clickCount: Int) {
        guard enabled else { return }
        if let selected, !locked,
           let handle = LabelGeometry.handle(quad: selected.points), LabelGeometry.distance(point, handle) <= 9 {
            drag = Drag(label: selected, start: point, rotating: true, end: point,
                        rotation: Double(selected.rotationDeg))
            return
        }
        guard let hit = hit(at: point) else { clearSelection(); return }
        select(hit)
        if clickCount == 2 {
            editText(nil)
        } else if !locked {
            drag = Drag(label: hit, start: point, rotating: false, end: point,
                        rotation: Double(hit.rotationDeg))
        }
    }

    func mouseDragged(to point: CGPoint, shift: Bool) {
        guard var drag, !locked else { return }
        drag.end = point
        if drag.rotating {
            drag.rotation = LabelGeometry.rotation(from: drag.start, to: point, around: drag.label.anchorPoint,
                                                   initial: Double(drag.label.rotationDeg), snap: shift)
            let delta = drag.rotation - Double(drag.label.rotationDeg)
            overlay.show(quad: drag.label.points.map { LabelGeometry.rotated($0, around: drag.label.anchorPoint, degrees: delta) },
                         anchor: drag.label.anchorPoint, locked: false)
        } else {
            let anchor = LabelGeometry.movedAnchor(drag.label.anchorPoint, from: drag.start, to: point)
            overlay.show(quad: drag.label.points.map { LabelGeometry.movedAnchor($0, from: drag.start, to: point) },
                         anchor: anchor, locked: false)
        }
        self.drag = drag
    }

    func mouseUp(at point: CGPoint, shift: Bool) {
        mouseDragged(to: point, shift: shift)
        guard let drag else { return }
        self.drag = nil
        guard !locked, LabelGeometry.distance(drag.start, drag.end) > 2 else { drawSelection(); return }
        var override = selectedOverride
        let changed = document.performEngineEdit(drag.rotating ? "Rotate Label" : "Move Label") { engine in
            if drag.rotating {
                override.rotationDeg = drag.rotation
            } else {
                let anchor = LabelGeometry.movedAnchor(drag.label.anchorPoint, from: drag.start, to: drag.end)
                override.position = try engine.labelAnchorFromCanvas(layerId: drag.label.layerId,
                                                                      xPt: anchor.x, yPt: anchor.y)
            }
            return try engine.setLabelOverride(layerId: drag.label.layerId, featureId: drag.label.featureId,
                                               labelOverride: override)
        }
        if changed { suspend() } else { drawSelection() }
    }

    func contextMenu(at point: CGPoint) -> NSMenu? {
        guard enabled, permitsInput(), let hit = hit(at: point) else { return nil }
        select(hit)
        let menu = NSMenu()
        menu.autoenablesItems = false
        for (title, action) in [("Hide Label", #selector(hideLabel(_:))), ("Edit Text…", #selector(editText(_:))),
                                ("Rotate 0°", #selector(rotateZero(_:))), ("Reset Label", #selector(resetLabel(_:)))] {
            let item = NSMenuItem(title: title, action: action, keyEquivalent: "")
            item.target = self
            item.isEnabled = !locked
            menu.addItem(item)
        }
        if let layer = document.state.layers.first(where: { $0.id == hit.layerId }),
           let overrides = try? document.engine.labelOverrides(layerId: hit.layerId), !overrides.isEmpty {
            menu.addItem(.separator())
            let item = NSMenuItem(title: "Reset All Labels in “\(layer.name)”…", action: #selector(resetAll(_:)), keyEquivalent: "")
            item.target = self
            item.isEnabled = !locked
            menu.addItem(item)
        }
        return menu
    }

    private func hit(at point: CGPoint) -> PlacedLabel? {
        labels.reversed().first { LabelGeometry.contains(point, quad: $0.points) }
    }

    private func select(_ label: PlacedLabel) {
        selectedID = LabelID(label)
        // The engine's host context names the label (#323).
        document.state.selectedLabel = SelectedLabel(layerID: label.layerId, featureID: label.featureId)
        readOverride(for: label)
        drawSelection()
        overlay.setAccessibilityLabel("Selected label: \(label.text)\(locked ? ", locked" : "")")
    }

    private func readOverride(for label: PlacedLabel) {
        selectedOverride = LabelOverride(position: nil, rotationDeg: nil, hidden: false, text: nil)
        do {
            selectedOverride = try document.engine.labelOverrides(layerId: label.layerId)
                .first { $0.featureId == label.featureId }?.labelOverride
                ?? LabelOverride(position: nil, rotationDeg: nil, hidden: false, text: nil)
        } catch { document.presentError(error) }
    }

    private func drawSelection() {
        guard enabled, let selected else { overlay.clear(); return }
        overlay.show(quad: selected.points, anchor: selected.anchorPoint, locked: locked)
    }

    private func change(_ action: String, _ update: (inout LabelOverride) -> Void) {
        guard permitsInput(), let selected, !locked else { return }
        var override = selectedOverride
        update(&override)
        if document.performEngineEdit(action, { try $0.setLabelOverride(layerId: selected.layerId,
                                                                         featureId: selected.featureId,
                                                                         labelOverride: override) }) {
            suspend()
        }
    }

    @objc private func hideLabel(_ sender: Any?) { change("Hide Label") { $0.hidden = true } }
    @objc private func rotateZero(_ sender: Any?) { change("Rotate Label") { $0.rotationDeg = 0 } }
    @objc private func resetLabel(_ sender: Any?) {
        guard permitsInput(), let selected, !locked else { return }
        if document.performEngineEdit("Reset Label", { try $0.clearLabelOverride(layerId: selected.layerId,
                                                                                featureId: selected.featureId) }) {
            suspend()
        }
    }
    @objc private func resetAll(_ sender: Any?) {
        guard permitsInput(), !locked, let selectedID else { return }
        document.resetAllLabels(layerID: selectedID.layer)
    }
    @objc private func editText(_ sender: Any?) {
        guard permitsInput(), let selected, !locked,
              let window = overlay.window ?? document.windowForSheet else { return }
        let alert = NSAlert()
        alert.messageText = "Edit Label Text"
        alert.informativeText = "Leave the text empty to restore the style’s text. Hidden labels can be restored with Reset All Labels in the layer list."
        let field = NSTextField(string: selectedOverride.text ?? selected.text)
        field.frame = NSRect(x: 0, y: 0, width: 340, height: 24)
        field.setAccessibilityLabel("Label text")
        alert.accessoryView = field
        alert.addButton(withTitle: "Apply")
        alert.addButton(withTitle: "Cancel")
        alert.window.initialFirstResponder = field
        let id = LabelID(selected)
        let owner = document.engine.documentLifecycleControl()
        let revision = document.engine.revision()
        let previous = window.firstResponder as? NSView
        alert.beginSheetModal(for: window) { [weak self, weak previous, weak window] response in
            guard let self, let window, self.overlay.window === window else { return }
            if let previous, previous.window === window, !previous.isHiddenOrHasHiddenAncestor {
                window.makeFirstResponder(previous)
            }
            guard response == .alertFirstButtonReturn, self.selectedID == id,
                  self.document.engine.documentLifecycleControl().incarnationId() == owner.incarnationId(),
                  self.document.engine.revision() == revision else { return }
            self.change("Edit Label Text") { $0.text = field.stringValue.isEmpty ? nil : field.stringValue }
        }
    }
}

private extension PlacedLabel {
    var points: [CGPoint] { quad.map { CGPoint(x: CGFloat($0.x), y: CGFloat($0.y)) } }
    var anchorPoint: CGPoint { CGPoint(x: CGFloat(anchor.x), y: CGFloat(anchor.y)) }
}
