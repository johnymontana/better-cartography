// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

/// The Labels tool owns only selection and a drag preview. Every persisted
/// change goes through the engine on mouse up, as one document undo step.
@MainActor
final class CanvasLabelEditor: NSObject {
    private let document: MapDocument
    private let overlay: LabelOverlayView
    var permitsInput: () -> Bool = { true }
    let panel: LabelPanel
    var registration: () -> CanvasRegistration? = { nil }
    private var frame: CanvasRegistration?
    private var selectionAnchor: CGPoint?
    private var overrideAvailable = false

    private func current() -> Bool {
        guard enabled, permitsInput(), let frame, registration() == frame else { return false }
        return true
    }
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
        let rule, symbol: UInt64?
        init(_ label: PlacedLabel) {
            layer = label.layerId
            feature = label.featureId
            rule = label.rule
            symbol = label.symbol
        }
        var target: SelectedLabel { SelectedLabel(layerID: layer, featureID: feature) }
    }
    private struct Drag {
        let label: PlacedLabel
        let start: CGPoint
        let rotating: Bool
        var end: CGPoint
        var rotation: Double
    }
    private var selected: PlacedLabel? {
        let matches = labels.filter { LabelID($0) == selectedID }
        guard let point = selectionAnchor else { return matches.last }
        return matches.min { LabelGeometry.distance(point, $0.anchorPoint) < LabelGeometry.distance(point, $1.anchorPoint) }
    }
    private var locked: Bool { document.isLocked || (selectedID.map { document.state.isLocked($0.layer) } ?? true) }

    init(document: MapDocument, overlay: LabelOverlayView, panel: LabelPanel) {
        self.panel = panel
        self.document = document
        self.overlay = overlay
        super.init()
        panel.editor = self
    }

    /// Called after a current settled frame, including the scene-ready
    /// redraw. Keeping identity across an absent/hidden label lets undo bring
    /// the selection back when its feature is placed again.
    func refresh() {
        guard enabled, drag == nil else { return }
        guard let latest = registration() else { suspend(); return }
        frame = latest
        labels = document.engine.placedLabels()
        if selectedID?.target != document.state.selectedLabel || document.state.labelPlacement != nil {
            syncTarget()
            return
        }
        if let selected { readOverride(for: selected) }
        drawSelection()
    }

    /// Cached quads no longer describe the pixels during pan/zoom, resize,
    /// or a scene rebuild. Never hit-test them or leave them on screen.
    func suspend() {
        labels = []
        frame = nil
        panel.subject = nil
        drag = nil
        overlay.clear()
    }

    func clearSelection() {
        selectedID = nil
        selectionAnchor = nil
        panel.subject = nil
        drag = nil
        overlay.clear()
        if document.state.selectedLabel != nil { document.state.selectedLabel = nil }
    }

    /// Honor a selection made in diagnostics without guessing between classes.
    func syncTarget() {
        let target = document.state.selectedLabel
        let placement = document.state.labelPlacement
        guard enabled, selectedID?.target != target || placement != nil else { return }
        drag = nil
        let valid = placement?.current(in: document.engine) ?? true
        let matches = labels.filter { label in
            guard LabelID(label).target == target, valid else { return false }
            guard let placement else { return true }
            return label.layerId == placement.layer && label.featureId == placement.feature
                && label.rule == UInt64(exactly: placement.rule) && label.symbol == UInt64(exactly: placement.symbol)
        }
        selectedID = nil
        selectionAnchor = nil
        panel.subject = nil
        overlay.clear()
        if let label = matches.first, matches.allSatisfy({ LabelID($0) == LabelID(label) }) {
            select(label, fromDiagnostics: true)
        }
    }

    private func announce(_ text: String) {
        guard let window = overlay.window, window.isKeyWindow else { return }
        NSAccessibility.post(element: window, notification: .announcementRequested,
            userInfo: [.announcement: text, .priority: NSAccessibilityPriorityLevel.medium.rawValue])
    }

    private func searchRow(_ label: PlacedLabel, at index: Int) -> LabelSearchRow {
        let layer = document.state.layers.first { $0.id == label.layerId }?.name ?? "Unknown layer"
        return LabelSearchRow(index: index, name: label.text, layer: layer, feature: label.featureId)
    }

    func findLabel() {
        guard let window = overlay.window, window.attachedSheet == nil, drag == nil else { return }
        let alert = NSAlert()
        alert.messageText = "Find a Visible Label"
        guard current(), let frame, !labels.isEmpty else {
            alert.informativeText = current() ? "No labels are placed in this view." : "Wait for the map to finish drawing."
            alert.addButton(withTitle: "OK")
            present(alert, in: window) { _ in }
            return
        }
        let placed = labels
        let rows = LabelSearchRow.distinguish(placed.enumerated().map { searchRow($0.element, at: $0.offset) })
        let choose = alert.addButton(withTitle: "Select")
        choose.isEnabled = false
        alert.addButton(withTitle: "Cancel")
        var index: Int?
        let form = StudioLabelSearch(rows: rows) { value in
            index = value
            choose.isEnabled = value != nil
        }
        let content = NSHostingView(rootView: form)
        content.frame = CGRect(x: 0, y: 0, width: 364, height: 210)
        alert.accessoryView = content
        present(alert, in: window) { editor in
            guard let index, placed.indices.contains(index),
                  editor.selectResult(placed[index], at: frame) else {
                let message = NSAlert()
                message.messageText = "The visible labels changed."
                message.informativeText = "Find the label again on the updated map."
                editor.present(message, in: window) { _ in }
                return
            }
        }
    }

    func selectResult(_ label: PlacedLabel, at expected: CanvasRegistration) -> Bool {
        guard current(), frame == expected, drag == nil, labels.contains(label) else { return false }
        select(label)
        return true
    }

    func cycle(forward: Bool) -> Bool {
        guard current(), !labels.isEmpty, drag == nil else { return false }
        let index = selected.flatMap { labels.firstIndex(of: $0) } ?? (forward ? -1 : 0)
        select(labels[(index + (forward ? 1 : labels.count - 1)) % labels.count])
        return true
    }

    func mouseDown(at point: CGPoint, clickCount: Int) {
        guard current() else { return }
        if let selected, !locked, overrideAvailable,
           let handle = LabelGeometry.handle(quad: selected.points), LabelGeometry.distance(point, handle) <= 9 {
            drag = Drag(label: selected, start: point, rotating: true, end: point,
                        rotation: Double(selected.rotationDeg))
            return
        }
        guard let hit = hit(at: point) else { clearSelection(); return }
        select(hit)
        if clickCount == 2 {
            editText(nil)
        } else if !locked, overrideAvailable {
            drag = Drag(label: hit, start: point, rotating: false, end: point,
                        rotation: Double(hit.rotationDeg))
        }
    }

    func mouseDragged(to point: CGPoint, shift: Bool) {
        guard current(), var drag, !locked, overrideAvailable else { cancelDrag(); return }
        panel.subject = nil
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
        guard current(), let frame, !locked, LabelGeometry.distance(drag.start, drag.end) > 2 else {
            drawSelection()
            return
        }
        var override = selectedOverride
        let changed = document.performEngineEdit(drag.rotating ? "Rotate Label" : "Move Label") { engine in
            guard registration() == frame else { return false }
            if drag.rotating {
                override.rotationDeg = drag.rotation
                if drag.label.followsPath {
                    override.position = try engine.labelAnchorFromCanvas(layerId: drag.label.layerId,
                        xPt: drag.label.anchorPoint.x, yPt: drag.label.anchorPoint.y)
                }
            } else {
                let anchor = LabelGeometry.movedAnchor(drag.label.anchorPoint, from: drag.start, to: drag.end)
                override.position = try engine.labelAnchorFromCanvas(layerId: drag.label.layerId,
                                                                      xPt: anchor.x, yPt: anchor.y)
                if drag.label.followsPath { override.rotationDeg = Double(drag.label.rotationDeg) }
            }
            return try engine.setLabelOverride(layerId: drag.label.layerId, featureId: drag.label.featureId,
                                               labelOverride: override)
        }
        if changed {
            announceEdit(drag.rotating ? "Rotate Label" : "Move Label", label: drag.label, value: override)
            if !drag.rotating { selectionAnchor = LabelGeometry.movedAnchor(drag.label.anchorPoint, from: drag.start, to: drag.end) }
            suspend()
        } else { drawSelection() }
    }

    func contextMenu(at point: CGPoint) -> NSMenu? {
        guard current(), let hit = hit(at: point) else { return nil }
        select(hit)
        guard overrideAvailable else { return nil }
        let menu = NSMenu()
        menu.autoenablesItems = false
        let title = "All labels on feature #\(hit.featureId)" + (hit.followsPath ? " · Rotation pins" : "")
        menu.addItem(withTitle: title, action: nil, keyEquivalent: "").isEnabled = false
        for (title, action) in [("Position and Rotation…", #selector(openNumbers(_:))),
                                (selectedOverride.position == nil ? "Pin Position" : "Unpin Position", #selector(pin(_:))),
                                ("Hide Labels on This Feature", #selector(hideLabel(_:))), ("Edit Text…", #selector(editText(_:))),
                                ("Rotate 0°", #selector(rotateZero(_:))), ("Reset Labels on This Feature", #selector(resetLabel(_:)))] {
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

    private func select(_ label: PlacedLabel, fromDiagnostics: Bool = false) {
        if !fromDiagnostics { document.state.labelPlacement = nil }
        selectedID = LabelID(label)
        selectionAnchor = label.anchorPoint
        // The engine's host context names the label (#323).
        let target = SelectedLabel(layerID: label.layerId, featureID: label.featureId)
        if document.state.selectedLabel != target { document.state.selectedLabel = target }
        readOverride(for: label)
        drawSelection()
        if let item = panel.subject {
            let target = searchRow(label, at: 0).spokenTarget
            let angle = item.angle.formatted(.number.precision(.fractionLength(0...2)))
            announce("\(target), \(angle) degrees. " + (locked ? "Locked." : "Return edits position and rotation."))
        }
    }

    private func readOverride(for label: PlacedLabel) {
        overrideAvailable = false
        selectedOverride = LabelOverride(position: nil, rotationDeg: nil, hidden: false, text: nil)
        do {
            selectedOverride = try document.engine.labelOverrides(layerId: label.layerId)
                .first { $0.featureId == label.featureId }?.labelOverride
                ?? LabelOverride(position: nil, rotationDeg: nil, hidden: false, text: nil)
            overrideAvailable = true
        } catch { document.presentError(error) }
    }

    private func drawSelection() {
        guard enabled, let selected, overrideAvailable else { panel.subject = nil; overlay.clear(); return }
        if panel.subject?.label != selected || panel.subject?.value != selectedOverride || panel.subject?.locked != locked {
            panel.subject = LabelSubject(label: selected, value: selectedOverride,
                                     locked: locked, protected: document.state.isProtectedFromAssistant(selected.layerId))
        }
        overlay.show(quad: selected.points, anchor: selected.anchorPoint, locked: locked)
    }

    private func announceEdit(_ action: String, label: PlacedLabel, value: LabelOverride, delta: String? = nil) {
        let target = searchRow(label, at: 0).spokenTarget
        var parts = ["\(action) applied. \(target)"]
        if let delta { parts.append(delta) }
        else if let point = value.position, point != selectedOverride.position {
            parts.append("Layer coordinates X \(point.x), Y \(point.y)")
        }
        if let rotation = value.rotationDeg, rotation != selectedOverride.rotationDeg {
            parts.append(rotation.formatted(.number.precision(.fractionLength(0...2))) + " degrees")
        }
        announce(parts.joined(separator: ". "))
    }

    private func change(_ action: String, delta: String? = nil, _ update: (inout LabelOverride) -> Void) {
        guard current(), let frame, let selected, selectedID?.target == document.state.selectedLabel,
              overrideAvailable, drag == nil, !locked else { return }
        var override = selectedOverride
        update(&override)
        guard override != selectedOverride else { return }
        if document.performEngineEdit(action, { engine in
            guard registration() == frame else { return false }
            return try engine.setLabelOverride(layerId: selected.layerId, featureId: selected.featureId, labelOverride: override)
        }) {
            announceEdit(action, label: selected, value: override, delta: delta)
            suspend()
        }
    }

    private func at(_ point: CGPoint, label: PlacedLabel) -> MapPoint? {
        do { return try document.engine.labelAnchorFromCanvas(layerId: label.layerId, xPt: point.x, yPt: point.y) }
        catch { document.presentError(error); return nil }
    }

    @objc private func pin(_ sender: Any?) { togglePin() }
    func togglePin() {
        guard current(), let selected, !locked else { return }
        if selectedOverride.position != nil { change("Unpin Label") { $0.position = nil } }
        else if let position = at(selected.anchorPoint, label: selected) {
            change("Pin Label") {
                $0.position = position
                if selected.followsPath { $0.rotationDeg = Double(selected.rotationDeg) }
            }
        }
    }

    func nudge(_ dx: CGFloat, _ dy: CGFloat) {
        guard current(), let selected, !locked, drag == nil else { return }
        let point = CGPoint(x: selected.anchorPoint.x + dx, y: selected.anchorPoint.y + dy)
        if let position = at(point, label: selected) {
            let direction = dx == 0 ? (dy < 0 ? "up" : "down") : (dx < 0 ? "left" : "right")
            let distance = max(abs(dx), abs(dy))
            let delta = distance == 1 ? "1 point " + direction : distance.formatted() + " points " + direction
            change("Nudge Label", delta: delta) {
                $0.position = position
                if selected.followsPath { $0.rotationDeg = Double(selected.rotationDeg) }
            }
        }
    }

    @objc private func openNumbers(_ sender: Any?) { editNumbers() }
    func editNumbers() {
        guard current(), let frame, let selected, !locked, drag == nil, let item = panel.subject,
              let window = overlay.window, let position = item.value.position ?? at(selected.anchorPoint, label: selected) else { return }
        let crs: String
        do { crs = try document.engine.describeLayer(layerId: selected.layerId).crs }
        catch { document.presentError(error); return }
        let alert = NSAlert()
        alert.messageText = "Position and Rotate “\(selected.text)”"
        alert.informativeText = "Feature #\(selected.featureId) · \(item.rule)\nLayer coordinates · \(crs)\nOverrides this feature’s labels. The layer style and source data stay unchanged."
        let apply = alert.addButton(withTitle: "Apply")
        apply.isEnabled = false
        alert.addButton(withTitle: "Cancel")
        var pending: LabelOverride?
        let form = LabelNumberForm(draft: LabelNumbers(position: position, angle: item.angle), item: item, panel: panel,
            valid: { [weak self] in self?.sameTarget(item, at: frame) == true }) { value in
            pending = value
            apply.isEnabled = value != nil && value != item.value
        }
        let content = NSHostingView(rootView: form)
        content.frame = CGRect(x: 0, y: 0, width: 340, height: 164)
        alert.accessoryView = content
        present(alert, in: window) { editor in
            if let pending { editor.applyNumbers(pending, item: item, at: frame) }
        }
    }

    // AppKit still reports the finishing sheet as attached during the
    // completion callback. Let it unwind before checking canvas admission,
    // without bypassing a new sheet or a change in the document.
    private func present(_ alert: NSAlert, in window: NSWindow,
                         commit: @escaping @MainActor (CanvasLabelEditor) -> Void) {
        alert.beginSheetModal(for: window) { [weak self, weak window] response in
            DispatchQueue.main.async { [weak self, weak window] in
                guard let self, let window, self.overlay.window === window, window.attachedSheet == nil else { return }
                if let canvas = self.overlay.superview, !canvas.isHiddenOrHasHiddenAncestor {
                    window.makeFirstResponder(canvas)
                }
                if response == .alertFirstButtonReturn { commit(self) }
            }
        }
    }

    /// A simple resize can change the projected quad under the sheet.
    /// Preserve layer coordinates and the draft across that redraw.
    private func sameTarget(_ item: LabelSubject, at frame: CanvasRegistration) -> Bool {
        guard let latest = registration(), let subject = panel.subject,
              latest.incarnation == frame.incarnation, latest.revision == frame.revision,
              LabelID(item.label) == LabelID(subject.label), item.value == subject.value,
              subject.label.followsPath == item.label.followsPath else { return false }
        return !locked && selectedID?.target == document.state.selectedLabel
    }

    func applyNumbers(_ pending: LabelOverride, item: LabelSubject, at frame: CanvasRegistration) {
        guard current(), sameTarget(item, at: frame) else { return }
        change(pending.position == item.value.position ? "Rotate Label" : "Position Label") { $0 = pending }
    }

    @objc func hideLabel(_ sender: Any?) { change("Hide Label") { $0.hidden = true } }
    @objc private func rotateZero(_ sender: Any?) {
        guard let selected, current() else { return }
        if selected.followsPath {
            guard let position = at(selected.anchorPoint, label: selected) else { return }
            change("Rotate Label") { $0.rotationDeg = 0; $0.position = position }
        } else {
            change("Rotate Label") { $0.rotationDeg = 0 }
        }
    }
    @objc func resetLabel(_ sender: Any?) {
        change("Reset Label") { $0 = LabelOverride(position: nil, rotationDeg: nil, hidden: false, text: nil) }
    }
    @objc private func resetAll(_ sender: Any?) {
        guard current(), !locked, let selectedID else { return }
        document.resetAllLabels(layerID: selectedID.layer)
    }
    @objc func editText(_ sender: Any?) {
        guard current(), let selected, overrideAvailable, !locked,
              let window = overlay.window ?? document.windowForSheet else { return }
        let alert = NSAlert()
        alert.messageText = "Edit Label Text · #\(selected.featureId)"
        alert.informativeText = "Only this feature’s labels change. Leave the text empty to restore the style’s text. Hidden labels can be restored with Reset All Labels in the layer list."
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
        present(alert, in: window) { editor in
            guard editor.selectedID == id,
                  editor.document.engine.documentLifecycleControl().incarnationId() == owner.incarnationId(),
                  editor.document.engine.revision() == revision else { return }
            editor.change("Edit Label Text") { $0.text = field.stringValue.isEmpty ? nil : field.stringValue }
        }
    }
}

private extension PlacedLabel {
    var points: [CGPoint] { quad.map { CGPoint(x: CGFloat($0.x), y: CGFloat($0.y)) } }
    var anchorPoint: CGPoint { CGPoint(x: CGFloat(anchor.x), y: CGFloat(anchor.y)) }
}
