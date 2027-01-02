// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI

/// A one-line field of the Layout workspace (#841): it shows the engine's
/// value, keeps what is typed as a draft, and hands the draft on on Return,
/// Tab or focus loss, or when the document saves (the draft is registered
/// with `PendingDocumentEdits`, phase `.text`). Escape restores the engine's
/// value. Return also ends editing so the next ⌘Z undoes the accepted change.
/// The field keeps no typing undo of its own: ⌘Z is the document's.
struct LayoutCommitField: NSViewRepresentable {
    /// The engine's value, as shown when not editing.
    let text: String
    /// VoiceOver's label, e.g. "Top margin in millimetres".
    let accessibilityName: String
    var prompt = ""
    /// The draft, typed; `false` when it was refused, and the engine's value
    /// is shown again.
    let commit: (String) -> Bool
    /// Called after a commit or a cancel ends the edit.
    var onEnd: () -> Void = {}
    /// Return or Escape may return keys to a canvas. Clicking another field never does.
    var onKeyboardExit: (() -> Void)?
    var retainRejectedDraft = false
    var focusOnAppear = false
    /// The document session the field edits (`DocumentLifecycleControl`'s
    /// incarnation): a draft begun in one session is never handed to a
    /// replacement (Revert) that happens to have the same page ids.
    var session: () -> String? = { nil }

    func makeCoordinator() -> Coordinator { Coordinator(parent: self) }

    func makeNSView(context: Context) -> NSTextField {
        let field = NSTextField(string: text)
        field.isBordered = true
        field.isBezeled = true
        field.bezelStyle = .roundedBezel
        field.controlSize = .regular
        field.alignment = .right
        field.lineBreakMode = .byTruncatingTail
        field.usesSingleLineMode = true
        field.cell?.isScrollable = true
        field.cell?.wraps = false
        // Typing never registers on the document's undo stack: ⌘Z after a
        // commit is the accepted page change.
        field.cell?.allowsUndo = false
        field.delegate = context.coordinator
        context.coordinator.pendingEdits = context.environment.pendingDocumentEdits
        field.setContentHuggingPriority(.defaultLow, for: .horizontal)
        context.coordinator.field = field
        apply(to: field, context: context)
        if focusOnAppear {
            DispatchQueue.main.async { [weak field] in
                guard let field, let window = field.window else { return }
                window.makeFirstResponder(field)
            }
        }
        return field
    }

    func updateNSView(_ field: NSTextField, context: Context) {
        context.coordinator.parent = self
        context.coordinator.pendingEdits = context.environment.pendingDocumentEdits
        // An outside change (undo, the unit, another field) shows unless the
        // user is typing a draft here.
        if !context.coordinator.isEditing, field.stringValue != text { field.stringValue = text }
        apply(to: field, context: context)
    }

    private func apply(to field: NSTextField, context: Context) {
        field.isEnabled = context.environment.isEnabled
        field.placeholderString = prompt
        field.setAccessibilityLabel(accessibilityName)
        field.toolTip = accessibilityName
    }

    static func dismantleNSView(_ field: NSTextField, coordinator: Coordinator) {
        // A field torn down while still holding a draft (its page removed
        // by Remove Page or Undo, the form rebuilt for another page)
        // abandons the draft: a later end-editing from AppKit, in whatever
        // order it tears the field down, must not commit through the stale
        // closure to a page that is gone or replaced. Focus leaving the
        // field first (Return, Tab, a click in the page list) commits it
        // before this point.
        coordinator.dismantle()
    }

    @MainActor
    final class Coordinator: NSObject, NSTextFieldDelegate {
        var parent: LayoutCommitField
        weak var field: NSTextField?
        /// Read from the view's environment on every update.
        weak var pendingEdits: PendingDocumentEdits?
        let pending = PendingDocumentEdit()
        /// A draft differs from the engine's value.
        private(set) var isEditing = false
        /// The session the draft began in.
        private var draftSession: String?
        /// The view was torn down: nothing is committed any more.
        private(set) var isDismantled = false

        init(parent: LayoutCommitField) { self.parent = parent }

        func controlTextDidChange(_ notification: Notification) {
            guard let field, !isDismantled else { return }
            let wasEditing = isEditing
            isEditing = field.stringValue != parent.text
            if isEditing {
                if !wasEditing { draftSession = parent.session() }
                pending.set(in: pendingEdits, phase: .text) { [weak self] in _ = self?.send() }
            } else { pending.cancel() }
        }

        func control(_ control: NSControl, textShouldEndEditing fieldEditor: NSText) -> Bool {
            !parent.retainRejectedDraft || send()
        }

        func controlTextDidEndEditing(_ notification: Notification) { send() }

        func control(_ control: NSControl, textView: NSTextView, doCommandBy selector: Selector) -> Bool {
            switch selector {
            case #selector(NSResponder.insertNewline(_:)):
                guard send() else { return true }
                // End editing so ⌘Z reaches the document.
                if let window = control.window { window.makeFirstResponder(window.contentView) }
                parent.onKeyboardExit?()
                return true
            case #selector(NSResponder.cancelOperation(_:)):
                cancel()
                parent.onKeyboardExit?()
                return true
            default:
                return false
            }
        }

        /// Hand the draft on, once.
        @discardableResult
        func send() -> Bool {
            pending.cancel()
            guard let field else { return true }
            let draft = field.stringValue
            let wasEditing = isEditing
            isEditing = false
            guard wasEditing, !isDismantled, draft != parent.text else { return true }
            // Revert or close abandoned the draft's session: show the
            // current value instead of editing the replacement.
            if let began = draftSession, began != parent.session() {
                field.stringValue = parent.text; parent.onEnd(); return true
            }
            if !parent.commit(draft) {
                if parent.retainRejectedDraft {
                    isEditing = true
                    pending.set(in: pendingEdits, phase: .text) { [weak self] in _ = self?.send() }
                    return false
                }
                field.stringValue = parent.text
            }
            parent.onEnd()
            return true
        }

        /// The view is gone: abandon the draft for good.
        func dismantle() {
            isDismantled = true
            isEditing = false
            pending.cancel()
        }

        func cancel() {
            pending.cancel()
            isEditing = false
            field?.stringValue = parent.text
            if let field, let window = field.window, field.currentEditor() != nil {
                window.makeFirstResponder(window.contentView)
            }
            parent.onEnd()
        }
    }
}

/// A length of the page in the workspace's unit: the engine's points shown
/// as millimetres, inches or points; a typed number may carry its own unit
/// (`12mm`, `0.5in`, `36pt`).
struct LayoutLengthField: View {
    let title: String
    let points: Double
    let unit: LayoutLengthUnit
    /// The parsed length in points; `false` when the engine refused it.
    let commit: (Double) -> Bool
    var session: () -> String? = { nil }
    let invalid: (String) -> Void

    var body: some View {
        LabeledContent {
            HStack(spacing: 4) {
                LayoutCommitField(text: unit.format(points),
                                  accessibilityName: "\(title) in \(unit.spokenName)",
                                  commit: { text in
                    guard let value = unit.parse(text) else { invalid(text); return false }
                    return commit(value)
                }, session: session)
                .frame(minWidth: 60, maxWidth: 110)
                Text(unit.symbol).foregroundStyle(.secondary).accessibilityHidden(true)
                    .fixedSize().frame(minWidth: 24, alignment: .leading)
            }
        } label: { Text(title) }
    }
}
