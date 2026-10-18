// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI

struct CartoComposerContext: Equatable {
    let title: String
    let systemImage: String

    init(title: String, systemImage: String) {
        self.title = title
        self.systemImage = systemImage
    }
}

@MainActor
struct CartoContextChip: View {
    private let context: CartoComposerContext
    private let onRemove: (() -> Void)?

    init(context: CartoComposerContext, onRemove: (() -> Void)? = nil) {
        self.context = context
        self.onRemove = onRemove
    }

    var body: some View {
        HStack(spacing: 4) {
            Image(systemName: context.systemImage).accessibilityHidden(true)
            Text(context.title).lineLimit(2)
            if let onRemove {
                Button(action: onRemove) {
                    Image(systemName: "xmark").font(.system(size: 8, weight: .bold))
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Remove \(context.title) from assistant context")
                .help("Remove from assistant context")
            }
        }
        .font(.caption.weight(.medium))
        .padding(.horizontal, 8)
        .padding(.vertical, 4)
        .background(.tint.opacity(0.14), in: Capsule())
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Assistant context: \(context.title)")
    }
}

/// Board 01 / #507. Focus, text and actions remain owned by the calling surface.
/// `focusRequest` asks the native editor for keyboard focus each time it changes;
/// `isFocused` reports the editor's actual first-responder state.
@MainActor
struct CartoComposerField: View {
    @Binding private var text: String
    @Binding private var isFocused: Bool
    private let focusRequest: UInt64
    private let context: CartoComposerContext?
    private let placeholder: String
    private let isBusy: Bool
    private let canSubmit: Bool
    private let onSubmit: () -> Void
    private let onRemoveContext: (() -> Void)?
    private let onStop: (() -> Void)?
    private let isInputEnabled: Bool?
    private let isStopEnabled: Bool
    private let isFocusable: Bool

    init(text: Binding<String>, isFocused: Binding<Bool> = .constant(false), focusRequest: UInt64 = 0,
         context: CartoComposerContext? = nil,
         placeholder: String = "Describe a change to your map…",
         isBusy: Bool = false, canSubmit: Bool = true,
         onSubmit: @escaping () -> Void, onRemoveContext: (() -> Void)? = nil,
         onStop: (() -> Void)? = nil, isInputEnabled: Bool? = nil,
         isFocusable: Bool = true, isStopEnabled: Bool = true) {
        _text = text
        _isFocused = isFocused
        self.focusRequest = focusRequest
        self.context = context
        self.placeholder = placeholder
        self.isBusy = isBusy
        self.canSubmit = canSubmit
        self.onSubmit = onSubmit
        self.onRemoveContext = onRemoveContext
        self.onStop = onStop
        self.isInputEnabled = isInputEnabled
        self.isStopEnabled = isStopEnabled
        self.isFocusable = isFocusable
    }

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: "sparkles")
                .font(.system(size: 15, weight: .medium))
                .foregroundStyle(.tint)
                .accessibilityHidden(true)
            if let context {
                CartoContextChip(context: context, onRemove: onRemoveContext)
                    .frame(maxWidth: 160)
                    .layoutPriority(1)
            }
            CartoComposerEditor(text: $text, isFocused: $isFocused, focusRequest: focusRequest, placeholder: placeholder,
                isEnabled: isInputEnabled ?? !isBusy, isFocusable: isFocusable,
                onSubmit: onSubmit)
                .frame(minHeight: 24, idealHeight: 38, maxHeight: 70)
            if isBusy {
                if let onStop {
                    Button(action: onStop) {
                        Image(systemName: "stop.circle.fill")
                            .font(.system(size: 22))
                    }
                    .buttonStyle(.plain)
                    .frame(minWidth: 24, minHeight: 24).layoutPriority(2)
                    .disabled(!isStopEnabled)
                    .accessibilityLabel("Stop Assistant")
                    .help("Stop the assistant (⌘.)")
                } else {
                    CartoBusyIndicator(progress: nil)
                }
            } else {
                Button(action: onSubmit) {
                    Image(systemName: "arrow.up.circle.fill")
                        .font(.system(size: 22))
                }
                .buttonStyle(.plain)
                .disabled(!canSubmit)
                .accessibilityLabel("Send to Assistant")
                .help("Send to Assistant")
            }
        }
        .padding(.leading, 16)
        .padding(.trailing, 10)
        .padding(.vertical, 10)
        .frame(minHeight: 46)
        .cartoFloatingSurface(in: Capsule())
        .accessibilityElement(children: .contain)
    }
}

/// Native text ownership keeps composition, caret and typing Undo independent of
/// the document's engine Undo. This view remains mounted when its surface hides.
@MainActor
private struct CartoComposerEditor: NSViewRepresentable {
    @Binding var text: String
    @Binding var isFocused: Bool
    let focusRequest: UInt64
    let placeholder: String
    let isEnabled: Bool
    /// False while the owning surface is hidden at opacity 0: the retained
    /// field stays mounted but leaves the key-view loop.
    let isFocusable: Bool
    let onSubmit: () -> Void

    func makeCoordinator() -> Coordinator { Coordinator(self) }
    func makeNSView(context: Context) -> NSScrollView {
        let field = AgentComposerTextView(frame: .zero)
        field.delegate = context.coordinator
        field.drawsBackground = false
        field.font = .systemFont(ofSize: 14)
        field.textColor = .labelColor
        field.isRichText = false
        field.isAutomaticQuoteSubstitutionEnabled = false
        field.allowsUndo = true
        field.isHorizontallyResizable = false
        field.isVerticallyResizable = true
        field.minSize = NSSize(width: 0, height: 24)
        field.maxSize = NSSize(width: CGFloat.greatestFiniteMagnitude, height: CGFloat.greatestFiniteMagnitude)
        field.textContainer?.widthTracksTextView = true
        field.textContainerInset = NSSize(width: 0, height: 3)
        field.autoresizingMask = [.width]
        field.string = text
        field.setAccessibilityLabel("Ask Assistant")
        field.setAccessibilityHelp("Return sends or answers; Shift-Return inserts a line. Escape hides the composer and keeps the draft.")
        field.placeholder = placeholder
        field.submit = { [weak coordinator = context.coordinator, weak field] in
            if let field { coordinator?.submit(field) }
        }
        field.focusChanged = { [weak coordinator = context.coordinator] value in coordinator?.focusChanged(value) }
        let scroll = NSScrollView()
        scroll.drawsBackground = false
        scroll.hasVerticalScroller = true
        scroll.autohidesScrollers = true
        scroll.documentView = field
        return scroll
    }
    func updateNSView(_ scroll: NSScrollView, context: Context) {
        context.coordinator.parent = self
        guard let field = scroll.documentView as? AgentComposerTextView else { return }
        field.isEditable = isEnabled
        field.acceptsKeyboardFocus = isFocusable
        field.placeholder = placeholder
        if field.string != text, !field.hasMarkedText() {
            let selection = field.selectedRange()
            field.string = text
            field.setSelectedRange(NSRange(location: min(selection.location, (text as NSString).length), length: 0))
            field.typingUndo.removeAllActions()
        }
        // A SwiftUI FocusState cannot reach an AppKit text view, so an explicit
        // request counter moves first responder once per request.
        if focusRequest != context.coordinator.handledFocusRequest {
            context.coordinator.handledFocusRequest = focusRequest
            // Next main-queue turn: becoming first responder reports focus back
            // through a binding, which must not change during this update.
            let request = focusRequest
            DispatchQueue.main.async { [weak field, weak coordinator = context.coordinator] in
                guard let field, let coordinator else { return }
                Self.focusField(field, coordinator: coordinator, request: request)
            }
        }
    }
    @discardableResult
    private static func focusField(_ field: NSTextView, coordinator: Coordinator, request: UInt64) -> Bool {
        guard coordinator.mounted, coordinator.parent.focusRequest == request,
              let window = field.window, !field.isHiddenOrHasHiddenAncestor else { return false }
        return window.firstResponder === field || window.makeFirstResponder(field)
    }
    static func dismantleNSView(_ scroll: NSScrollView, coordinator: Coordinator) {
        coordinator.mounted = false
        (scroll.documentView as? NSTextView)?.delegate = nil
    }
    @MainActor final class Coordinator: NSObject, NSTextViewDelegate {
        var mounted = true
        var parent: CartoComposerEditor
        var handledFocusRequest: UInt64
        init(_ parent: CartoComposerEditor) { self.parent = parent; handledFocusRequest = parent.focusRequest }
        func textDidChange(_ notification: Notification) {
            guard mounted, let field = notification.object as? NSTextView else { return }
            parent.text = field.string
        }
        func undoManager(for view: NSTextView) -> UndoManager? { (view as? AgentComposerTextView)?.typingUndo }
        func focusChanged(_ value: Bool) { if mounted, parent.isFocused != value { parent.isFocused = value } }
        /// Return reads the field's current text, not the last rendered
        /// `canSubmit`: SwiftUI may not have re-rendered since the last keystroke.
        /// The model's own send/answer guards decide whether anything runs.
        func submit(_ field: NSTextView) {
            guard mounted, parent.isEnabled else { return }
            if parent.text != field.string { parent.text = field.string }
            parent.onSubmit()
        }
    }
}

@MainActor
final class AgentComposerTextView: NSTextView {
    let typingUndo = UndoManager()
    var submit: (() -> Void)?
    var focusChanged: ((Bool) -> Void)?
    var placeholder = "" { didSet { needsDisplay = true } }
    var acceptsKeyboardFocus = true
    override var undoManager: UndoManager? { typingUndo }
    override var acceptsFirstResponder: Bool { acceptsKeyboardFocus && super.acceptsFirstResponder }
    override func becomeFirstResponder() -> Bool {
        // makeFirstResponder does not consult acceptsFirstResponder.
        guard acceptsKeyboardFocus else { return false }
        let accepted = super.becomeFirstResponder()
        if accepted { focusChanged?(true) }
        return accepted
    }
    override func resignFirstResponder() -> Bool {
        let accepted = super.resignFirstResponder()
        if accepted { focusChanged?(false) }
        return accepted
    }
    override func keyDown(with event: NSEvent) {
        if (event.keyCode == 36 || event.keyCode == 76),
           event.modifierFlags.intersection([.shift, .command, .control, .option]).isEmpty,
           !hasMarkedText() { submit?(); return }
        super.keyDown(with: event)
    }
    override func cancelOperation(_ sender: Any?) {
        // Escape during IME composition belongs to the input context, which
        // handles it before this method; never treat it as a hide request.
        if hasMarkedText() { return }
        window?.windowController?.cancelOperation(sender)
    }
    override func draw(_ dirtyRect: NSRect) {
        super.draw(dirtyRect)
        if string.isEmpty && !placeholder.isEmpty {
            (placeholder as NSString).draw(at: NSPoint(x: 4, y: textContainerInset.height),
                withAttributes: [.font: font ?? NSFont.systemFont(ofSize: 14), .foregroundColor: NSColor.placeholderTextColor])
        }
    }
}
