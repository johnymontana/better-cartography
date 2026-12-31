// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Observation
import SwiftUI

/// What an `ExpressionField` asks the engine, set on the style editor's
/// environment: the engine and the document's schema cache.
struct StyleSQLContext {
    /// The vector layer whose style is being edited.
    let layerID: String
    let engine: Engine
    let schemas: LayerSchemaCache
    var finishField: @MainActor () -> Void = {}
}

extension EnvironmentValues {
    /// `nil` outside a document's style editor: the field then neither
    /// completes nor checks.
    @Entry var styleSQLContext: StyleSQLContext?
}

/// The columns of each vector layer (`Engine.describeLayer`) and the style
/// SQL helpers (`Engine.styleSqlHelpers`), fetched once and shared by every
/// expression field of a document. `DocumentState.refresh` drops the
/// columns when a layer is added or removed.
@MainActor
@Observable
final class LayerSchemaCache {
    /// By layer id; a layer the engine could not describe has none.
    private(set) var columns: [String: [ColumnInfo]] = [:]
    private(set) var jsonProperties: [String: [ColumnInfo]] = [:]
    private(set) var helpers: [String]?
    @ObservationIgnored private var loading: Set<String> = []
    @ObservationIgnored private var tileLayers: Set<String> = []
    /// Bumped by `reset`, so a fetch that started before it is dropped and
    /// the fields on screen (which watch it) load their layer's columns again.
    private(set) var generation = 0

    /// Fetch `layerID`'s columns off the main actor unless they are cached or
    /// on their way.
    func load(_ layerID: String, engine: Engine) {
        if helpers == nil { helpers = engine.styleSqlHelpers() }
        guard columns[layerID] == nil, !loading.contains(layerID) else { return }
        loading.insert(layerID)
        let generation = generation
        Task {
            let schema = await Task.detached { try? engine.describeLayer(layerId: layerID) }.value
            guard generation == self.generation else { return }
            loading.remove(layerID)
            columns[layerID] = schema?.columns ?? []
            jsonProperties[layerID] = schema?.jsonProperties ?? []
            if schema?.table.hasPrefix("__carto_tiles_") == true { tileLayers.insert(layerID) }
        }
    }

    /// A completed scene may have discovered more tile properties. Reset
    /// an in-flight first describe too, so a pre-fetch result cannot win.
    func sceneDidLoad() {
        if !tileLayers.isEmpty || !loading.isEmpty { reset() }
    }

    /// Forget every layer's columns (the layer list changed).
    func reset() {
        guard !columns.isEmpty || !loading.isEmpty else { return }
        generation += 1
        columns = [:]
        jsonProperties = [:]
        tileLayers = []
        loading = []
    }
}

/// Style SQL for one layer: a rule's filter or a property's expression.
/// Monospaced, growing to six lines; Return (or the field losing focus)
/// commits, Shift-Return or Option-Return starts a new line, Escape reverts.
///
/// As you type, a popover under the field offers the layer's columns (with
/// their types) and the engine's helpers starting with the word at the
/// cursor; ↑/↓ move, Tab or Return inserts, Escape closes, ⌥Esc opens it
/// with nothing typed. 300 ms after the last keystroke the engine checks the
/// SQL (`checkStyleSql`, DuckDB's parser and binder, nothing run) and the
/// verdict shows under the field: DuckDB's message in red, or a green check.
/// Invalid SQL can still be committed: the render then draws defaults and
/// warns, as it always has.
struct ExpressionField: View {
    let layerID: String
    let kind: StyleSqlKind
    @Binding var text: String
    var prompt = ""
    /// What VoiceOver calls the field, e.g. "Filter" or "Color SQL".
    var accessibilityName = "SQL"
    let onCommit: () -> Void
    /// Escape with no popover open.
    var onCancel: () -> Void = {}

    @Environment(\.styleSQLContext) private var context
    @State private var verdict = Verdict.none
    @State private var check: Task<Void, Never>?

    private static let checkDelay = Duration.milliseconds(300)

    enum Verdict: Equatable, Sendable {
        /// Empty, or not checked yet.
        case none
        case valid
        case invalid(String)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            SQLTextView(
                text: $text, prompt: prompt, accessibilityName: accessibilityName,
                columns: columns, helpers: helpers, onCommit: onCommit, onCancel: onCancel)
            verdictLine
        }
        // On appearing, and again whenever the cache is reset (a layer was
        // added or removed, perhaps by undo, the CLI or an agent) while this
        // field stays on screen.
        .onChange(of: context?.schemas.generation, initial: true) { _, _ in
            if let context { context.schemas.load(layerID, engine: context.engine) }
        }
        .onChange(of: text, initial: true) { _, _ in scheduleCheck() }
        .onDisappear { check?.cancel() }
    }

    @ViewBuilder
    private var verdictLine: some View {
        switch verdict {
        case .none:
            EmptyView()
        case .valid:
            Label("Valid", systemImage: "checkmark.circle.fill")
                .font(.footnote)
                .foregroundStyle(.green)
                .accessibilityLabel("\(accessibilityName) is valid")
        case let .invalid(message):
            Label {
                Text(message).lineLimit(3).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
            } icon: {
                Image(systemName: "xmark.octagon.fill")
            }
            .font(.footnote)
            .foregroundStyle(.red)
            .help(message)
            .accessibilityElement(children: .combine)
            .accessibilityLabel("\(accessibilityName) error: \(message)")
        }
    }

    private var columns: [SQLCompletion.Candidate] {
        (context?.schemas.columns[layerID] ?? []).map { .init(column: $0.name, type: $0.dataType) }
        + (context?.schemas.jsonProperties[layerID] ?? []).map { .init(jsonProperty: $0.name) }
    }

    private var helpers: [SQLCompletion.Candidate] {
        (context?.schemas.helpers ?? []).map { .init(helper: $0) }
    }

    /// Check the text once it has stayed put for `checkDelay` (at once when
    /// the field appears). The verdict stays until the next one arrives, so
    /// an error does not flicker away while typing.
    private func scheduleCheck() {
        check?.cancel()
        let sql = text
        guard let context, !sql.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            check = nil
            verdict = .none
            return
        }
        let firstCheck = check == nil && verdict == .none
        let engine = context.engine
        let layerID = layerID
        let kind = kind
        check = Task {
            if !firstCheck {
                try? await Task.sleep(for: Self.checkDelay)
                guard !Task.isCancelled else { return }
            }
            let result = await Task.detached { () -> Verdict in
                do {
                    let message = try engine.checkStyleSql(layerId: layerID, kind: kind, sql: sql)
                    return message.map { .invalid(Self.firstLine($0)) } ?? .valid
                } catch {
                    return .invalid(Self.firstLine(String(describing: error)))
                }
            }.value
            guard !Task.isCancelled, sql == text else { return }
            verdict = result
        }
    }

    nonisolated private static func firstLine(_ message: String) -> String {
        message.split(whereSeparator: \.isNewline).first.map(String.init) ?? message
    }
}

// MARK: - The text view

/// A plain-text, monospaced `NSTextView` that sizes itself to its text (one
/// to `maxLines` lines, scrolling beyond) and owns its keys: SwiftUI's
/// `TextField` hands Return, Tab, the arrows and Escape to the field editor
/// before a key handler sees them, and the completion popover needs them.
struct SQLTextView: NSViewRepresentable {
    @Binding var text: String
    let prompt: String
    let accessibilityName: String
    let columns: [SQLCompletion.Candidate]
    let helpers: [SQLCompletion.Candidate]
    let onCommit: () -> Void
    let onCancel: () -> Void
    var commitOnFocusLoss = true
    var singleLine = false
    var selectOnMount = false
    @Environment(\.inspectorPresentationContext) private var presentation

    static let maxLines = 6
    static let inset = NSSize(width: 3, height: 3)

    func makeCoordinator() -> Coordinator { Coordinator(parent: self) }

    func makeNSView(context: Context) -> NSScrollView {
        let textView = SQLNSTextView()
        textView.isRichText = false
        textView.importsGraphics = false
        textView.allowsUndo = true
        textView.usesFindBar = false
        textView.isAutomaticQuoteSubstitutionEnabled = false
        textView.isAutomaticDashSubstitutionEnabled = false
        textView.isAutomaticTextReplacementEnabled = false
        textView.isAutomaticSpellingCorrectionEnabled = false
        textView.isContinuousSpellCheckingEnabled = false
        textView.isGrammarCheckingEnabled = false
        textView.isAutomaticLinkDetectionEnabled = false
        textView.isAutomaticTextCompletionEnabled = false
        textView.smartInsertDeleteEnabled = false
        textView.font = singleLine ? .systemFont(ofSize: NSFont.systemFontSize) : Self.font
        textView.textColor = .textColor
        textView.drawsBackground = false
        textView.textContainerInset = Self.inset
        textView.isVerticallyResizable = true
        textView.isHorizontallyResizable = false
        textView.autoresizingMask = [.width]
        textView.textContainer?.widthTracksTextView = true
        textView.string = text
        textView.delegate = context.coordinator
        textView.onFocusChange = { [weak coordinator = context.coordinator] focused in
            coordinator?.focusChanged(focused)
        }
        textView.onAppearanceChange = { [weak coordinator = context.coordinator] in
            coordinator?.appearanceChanged()
        }

        let scroll = ExpressionScrollView()
        scroll.restoreBorder = { [weak coordinator = context.coordinator, weak textView] in
            guard let textView else { return }
            coordinator?.drawBorder(focused: textView.window?.firstResponder === textView)
        }
        scroll.drawsBackground = false
        scroll.hasVerticalScroller = !singleLine
        scroll.autohidesScrollers = true
        scroll.borderType = .noBorder
        scroll.documentView = textView
        context.coordinator.textView = textView
        context.coordinator.scrollView = scroll
        context.coordinator.drawBorder(focused: false)
        apply(to: textView, context: context)
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {
        context.coordinator.parent = self
        guard let textView = scroll.documentView as? SQLNSTextView else { return }
        // AppKit owns the provisional string until the input method commits.
        // A layout pass must not replace marked text with the previous binding.
        if !textView.hasMarkedText(), textView.string != text {
            // An outside change (undo, a revert): show it, caret at the end.
            textView.string = text
            textView.setSelectedRange(NSRange(location: (text as NSString).length, length: 0))
            context.coordinator.closePopover()
        }
        apply(to: textView, context: context)
        if selectOnMount, !text.isEmpty { context.coordinator.focusRename() }
    }

    private func apply(to textView: SQLNSTextView, context: Context) {
        let enabled = context.environment.isEnabled
        textView.isEditable = enabled
        textView.textColor = enabled ? .textColor : .disabledControlTextColor
        textView.placeholder = prompt
        if let unit = context.environment.studioMeasurementUnit {
            textView.font = .monospacedDigitSystemFont(ofSize: NSFont.systemFontSize, weight: .regular)
            textView.alignment = .right
            textView.setAccessibilityHelp(unit.isEmpty ? "Press Return to apply" : "Value in \(unit). Press Return to apply.")
        }
        textView.setAccessibilityLabel(accessibilityName)
        textView.setAccessibilityPlaceholderValue(prompt)
        let preview = context.environment.cartoAccessibilityPreview
        context.coordinator.increasedContrast = context.environment.colorSchemeContrast == .increased || preview.increasedContrast
        textView.needsDisplay = true
    }

    static func dismantleNSView(_ scroll: NSScrollView, coordinator: Coordinator) {
        coordinator.closePopover()
    }

    /// One line per line of text, up to `maxLines`, at the width offered.
    func sizeThatFits(_ proposal: ProposedViewSize, nsView scroll: NSScrollView, context: Context) -> CGSize? {
        let width = proposal.width.flatMap { $0.isFinite ? $0 : nil } ?? 200
        guard let view = scroll.documentView as? NSTextView else { return nil }
        return Self.fieldSize(width: width, view: view, singleLine: singleLine)
    }

    /// SwiftUI can request a size while AppKit is still replacing text. Asking
    /// the editor's layout manager to lay out at that point can raise an
    /// NSRangeException, and changing its container also moves the user's caret.
    /// Measure the plain characters separately. The real editor tracks its view.
    static func fieldSize(width: CGFloat, view: NSTextView, singleLine: Bool) -> CGSize {
        let font: NSFont = singleLine ? .systemFont(ofSize: NSFont.systemFontSize) : Self.font
        let line = ceil(font.ascender - font.descender + font.leading)
        let maxHeight = line * CGFloat(singleLine ? 1 : Self.maxLines)
        var height = line
        if !singleLine, !view.string.isEmpty {
            let padding = view.textContainer?.lineFragmentPadding ?? 0
            let available = max(1, width - 2 * (Self.inset.width + padding))
            // A final newline opens an empty line for the insertion point.
            let text = view.string
            let measured = text.last?.isNewline == true ? text + "\u{200B}" : text
            let rect = (measured as NSString).boundingRect(
                with: CGSize(width: available, height: maxHeight),
                options: [.usesLineFragmentOrigin, .usesFontLeading], attributes: [.font: font])
            height = min(max(line, ceil(rect.height)), maxHeight)
        }
        return CGSize(width: width, height: ceil(height + 2 * Self.inset.height))
    }

    static var font: NSFont {
        .monospacedSystemFont(ofSize: NSFont.systemFontSize, weight: .regular)
    }

    // MARK: Coordinator

    @MainActor
    final class Coordinator: NSObject, NSTextViewDelegate {
        var parent: SQLTextView
        /// Captured from this mounted field's owner, never refreshed by a new
        /// parent value. Revert may replace the engine before SwiftUI retires
        /// the old coordinator or a queued native callback is delivered.
        private let editorID: String?
        private var canDeliver: Bool {
            guard let editorID else { return true }
            return parent.presentation?.acceptsEditor(editorID) == true
        }
        fileprivate weak var textView: SQLNSTextView?
        weak var scrollView: NSScrollView?

        /// Typing undoes within the field until the text is committed or
        /// reverted; then ⌘Z goes to the document (the committed change).
        private let typingUndo = UndoManager()
        private var editingSinceCommit = false

        private let completion = CompletionModel()
        private var popover: NSPopover?
        private var token: SQLCompletion.Token?
        /// A pick or a close: hold the popover until the next keystroke.
        private var suppressed = false
        /// `accept` is replacing the word: that change opens nothing.
        private var inserting = false

        init(parent: SQLTextView) {
            self.parent = parent
            editorID = parent.presentation?.editorID
        }

        // Focus, commit, revert.

        private var offeredFocus = false

        func focusRename() {
            guard !offeredFocus else { return }
            offeredFocus = true
            // The List finishes its double-click before the new row editor
            // becomes a window descendant. Do not steal focus on a later resize.
            DispatchQueue.main.async { [weak self] in
                guard let self, self.canDeliver, let view = self.textView,
                      let window = view.window, window.isKeyWindow, window.attachedSheet == nil,
                      !view.isHiddenOrHasHiddenAncestor, !view.hasMarkedText(), !self.editingSinceCommit,
                      window.makeFirstResponder(view) else { return }
                view.selectAll(nil)
            }
        }

        func focusChanged(_ focused: Bool) {
            guard canDeliver else { return }
            if !focused {
                closePopover()
                if parent.commitOnFocusLoss, parent.presentation?.suppressesImplicitCommit != true { commit() }
            }
            drawBorder(focused: focused)
        }

        /// A text field's look: a hairline border, the focus colour while
        /// editing.
        func drawBorder(focused: Bool) {
            guard let scrollView else { return }
            hasFocus = focused
            scrollView.wantsLayer = true
            guard let layer = scrollView.layer else { return }
            layer.cornerRadius = 4
            layer.masksToBounds = true
            layer.borderWidth = focused ? (increasedContrast ? 3 : 2) : 1
            // Resolve the dynamic colours for the view's (light or dark) look.
            scrollView.effectiveAppearance.performAsCurrentDrawingAppearance {
                let outline = increasedContrast ? NSColor.labelColor : NSColor.separatorColor
                layer.borderColor = (focused ? NSColor.keyboardFocusIndicatorColor : outline).cgColor
                layer.backgroundColor = NSColor.textBackgroundColor.cgColor
            }
        }

        var increasedContrast = false {
            didSet { if oldValue != increasedContrast { drawBorder(focused: hasFocus) } }
        }
        private var hasFocus = false

        func appearanceChanged() {
            // The scroll view may replace its backing layer after its text
            // view receives the appearance change. Resolve dynamic colors on
            // that final layer, using the current responder, not a stale flag.
            Task { @MainActor [weak self] in
                guard let self, let editor = scrollView?.documentView else { return }
                drawBorder(focused: editor.window?.firstResponder === editor)
            }
        }

        private func commit() {
            guard canDeliver else { return }
            parent.onCommit()
            if parent.presentation?.document?.inspectorEdits.hasPendingEdits != true { endTypingUndo() }
        }

        private func endTypingUndo() {
            typingUndo.removeAllActions()
            editingSinceCommit = false
        }

        func undoManager(for view: NSTextView) -> UndoManager? {
            guard canDeliver else { return typingUndo }
            return (editingSinceCommit || parent.singleLine) ? typingUndo : view.window?.undoManager
        }

        func textView(_ textView: NSTextView, shouldChangeTextIn range: NSRange, replacementString: String?) -> Bool {
            guard canDeliver else { return false }
            if !editingSinceCommit, !typingUndo.isUndoing, !typingUndo.isRedoing {
                editingSinceCommit = true
            }
            return true
        }

        func textDidChange(_ notification: Notification) {
            guard canDeliver, let textView else { return }
            parent.text = textView.string
            guard !inserting else { return }
            suppressed = false
            updateCompletion(force: false)
        }

        func textViewDidChangeSelection(_ notification: Notification) {
            guard canDeliver else { return }
            // Moving the caret off the word closes the popover; along it,
            // refilters.
            if popover?.isShown == true { updateCompletion(force: false) }
        }

        func textView(_ textView: NSTextView, doCommandBy selector: Selector) -> Bool {
            guard canDeliver else { return true }
            let open = popover?.isShown == true && !completion.candidates.isEmpty
            switch selector {
            case #selector(NSResponder.insertNewline(_:)):
                if open { accept(); return true }
                if !parent.singleLine, NSApp.currentEvent?.modifierFlags.contains(.shift) == true {
                    textView.insertNewlineIgnoringFieldEditor(nil)
                    return true
                }
                closePopover()
                commit()
                return true
            case #selector(NSResponder.insertTab(_:)):
                if open { accept(); return true }
                textView.window?.selectNextKeyView(nil)
                return true
            case #selector(NSResponder.insertBacktab(_:)):
                textView.window?.selectPreviousKeyView(nil)
                if textView.window?.firstResponder === textView {
                    (textView as? SQLNSTextView)?.backtabInInspector()
                }
                return true
            case #selector(NSResponder.moveUp(_:)):
                guard open else { return false }
                completion.move(by: -1)
                announceSelection()
                return true
            case #selector(NSResponder.moveDown(_:)):
                guard open else { return false }
                completion.move(by: 1)
                announceSelection()
                return true
            case #selector(NSResponder.cancelOperation(_:)):
                if popover?.isShown == true {
                    suppressed = true
                    closePopover()
                } else {
                    if parent.presentation != nil { parent.onCancel() }
                    else { endTypingUndo(); parent.onCancel() }
                }
                return true
            case #selector(NSResponder.complete(_:)):
                suppressed = false
                updateCompletion(force: true)
                return true
            default:
                return false
            }
        }

        // Completion.

        private func updateCompletion(force: Bool) {
            guard canDeliver, let textView, !suppressed, textView.isEditable else { return closePopover() }
            let caret = textView.selectedRange()
            guard caret.length == 0,
                  let token = SQLCompletion.token(in: textView.string, caret: caret.location, allowEmpty: force)
            else { return closePopover() }
            let candidates = SQLCompletion.candidates(for: token, columns: parent.columns, helpers: parent.helpers)
            guard !candidates.isEmpty else { return closePopover() }
            self.token = token
            let changed = completion.candidates != candidates
            completion.candidates = candidates
            if changed || completion.selected >= candidates.count { completion.selected = 0 }
            showPopover()
            if changed { announceSelection() }
        }

        private func showPopover() {
            guard let scrollView, scrollView.window != nil else { return }
            if popover == nil {
                let list = CompletionList(model: completion) { [weak self] index in
                    self?.completion.selected = index
                    self?.accept()
                }
                let host = NSHostingController(rootView: list)
                host.sizingOptions = .preferredContentSize
                let popover = NSPopover()
                popover.contentViewController = host
                popover.behavior = .applicationDefined
                popover.animates = false
                self.popover = popover
            }
            guard let popover, !popover.isShown else { return }
            popover.show(relativeTo: scrollView.bounds, of: scrollView,
                         preferredEdge: scrollView.isFlipped ? .maxY : .minY)
            // Typing goes on in the field, whatever the popover's window did.
            textView?.window?.makeKey()
        }

        func closePopover() {
            token = nil
            if popover?.isShown == true { popover?.performClose(nil) }
        }

        /// Replace the word with the selected candidate, as one typing step.
        private func accept() {
            guard let textView, let token, completion.candidates.indices.contains(completion.selected) else {
                return closePopover()
            }
            let candidate = completion.candidates[completion.selected]
            let insertion = SQLCompletion.insertion(of: candidate, for: token)
            closePopover()
            textView.window?.makeKey()
            guard textView.shouldChangeText(in: token.range, replacementString: insertion) else { return }
            textView.replaceCharacters(in: token.range, with: insertion)
            textView.setSelectedRange(NSRange(location: token.range.location + (insertion as NSString).length, length: 0))
            inserting = true
            textView.didChangeText()
            inserting = false
        }

        /// VoiceOver stays in the field; say which candidate is selected.
        private func announceSelection() {
            guard let textView, completion.candidates.indices.contains(completion.selected) else { return }
            let candidate = completion.candidates[completion.selected]
            NSAccessibility.post(element: textView, notification: .announcementRequested, userInfo: [
                .announcement: "\(candidate.spokenDescription), \(completion.selected + 1) of \(completion.candidates.count)",
                .priority: NSAccessibilityPriorityLevel.high.rawValue,
            ])
        }
    }
}

/// Reports focus changes and draws the prompt while empty.
private final class SQLNSTextView: NSTextView {
    var onFocusChange: ((Bool) -> Void)?
    var onAppearanceChange: (() -> Void)?
    var placeholder = ""

    override func unmarkText() {
        super.unmarkText()
        window?.contentView?.needsLayout = true
    }

    override func insertText(_ string: Any, replacementRange: NSRange) {
        let completing = hasMarkedText()
        super.insertText(string, replacementRange: replacementRange)
        if completing { window?.contentView?.needsLayout = true }
    }

    /// AppKit can return to this same field when a SwiftUI scroll view
    /// provides no reverse key loop. Fall back to the preceding editable
    /// field in this panel, in visual order. Never cross a document or tab.
    func backtabInInspector() {
        guard let window, !hasMarkedText(),
              let panel = enclosingScrollView?.superview?.enclosingScrollView?.documentView else { return }
        var fields: [(SQLNSTextView, NSRect)] = []
        func collect(_ view: NSView) {
            guard !view.isHidden else { return }
            if let field = view as? SQLNSTextView {
                if field.isEditable && field.window === window && !field.bounds.isEmpty {
                    fields.append((field, field.convert(field.bounds, to: window.contentView)))
                }
            } else {
                view.subviews.forEach { collect($0) }
            }
        }
        collect(panel)
        let flipped = window.contentView?.isFlipped == true
        fields.sort { a, b in
            if a.1.minY == b.1.minY { return a.1.minX < b.1.minX }
            return flipped ? a.1.minY < b.1.minY : a.1.minY > b.1.minY
        }
        guard let index = fields.firstIndex(where: { $0.0 === self }), index > 0 else { return }
        let previous = fields[index - 1].0
        if window.makeFirstResponder(previous), let control = previous.enclosingScrollView {
            control.scrollToVisible(control.bounds)
        }
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        onAppearanceChange?()
    }

    override func becomeFirstResponder() -> Bool {
        let became = super.becomeFirstResponder()
        if became { onFocusChange?(true) }
        return became
    }

    override func resignFirstResponder() -> Bool {
        let resigned = super.resignFirstResponder()
        if resigned { onFocusChange?(false) }
        return resigned
    }

    override func draw(_ dirtyRect: NSRect) {
        super.draw(dirtyRect)
        guard string.isEmpty, !placeholder.isEmpty else { return }
        let origin = NSPoint(x: textContainerOrigin.x + (textContainer?.lineFragmentPadding ?? 0),
                             y: textContainerOrigin.y)
        (placeholder as NSString).draw(at: origin, withAttributes: [
            .font: font ?? SQLTextView.font,
            .foregroundColor: NSColor.placeholderTextColor,
        ])
    }
}

// MARK: - The popover

@MainActor
@Observable
private final class CompletionModel {
    var candidates: [SQLCompletion.Candidate] = []
    var selected = 0

    func move(by delta: Int) {
        guard !candidates.isEmpty else { return }
        selected = (selected + delta + candidates.count) % candidates.count
    }
}

/// The candidates, columns first with their types; the selected one
/// highlighted and kept in view. A click inserts. Keys stay with the field.
private struct CompletionList: View {
    let model: CompletionModel
    let pick: (Int) -> Void

    private static let rowHeight: CGFloat = 20
    private static let visibleRows = 8

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(model.candidates.enumerated()), id: \.offset) { index, candidate in
                        row(candidate, selected: index == model.selected)
                            .id(index)
                            .contentShape(Rectangle())
                            .onTapGesture { pick(index) }
                            .accessibilityAction { pick(index) }
                    }
                }
                .padding(4)
            }
            .frame(width: 280,
                   height: CGFloat(min(model.candidates.count, Self.visibleRows)) * Self.rowHeight + 8)
            .onChange(of: model.selected) { _, index in proxy.scrollTo(index) }
        }
        .accessibilityLabel("Completions")
    }

    private func row(_ candidate: SQLCompletion.Candidate, selected: Bool) -> some View {
        HStack(spacing: 6) {
            Image(systemName: candidate.kind == .helper ? "function" : "tablecells")
                .frame(width: 14)
                .foregroundStyle(selected ? .white : .secondary)
            Text(candidate.name)
                .font(.system(.body, design: .monospaced))
                .lineLimit(1)
            Spacer(minLength: 8)
            if let detail = candidate.detail {
                Text(detail)
                    .font(.caption)
                    .foregroundStyle(selected ? .white.opacity(0.85) : .secondary)
                    .lineLimit(1)
            }
        }
        .foregroundStyle(selected ? .white : .primary)
        .padding(.horizontal, 6)
        .frame(height: Self.rowHeight)
        .background(selected ? Color.accentColor : .clear, in: RoundedRectangle(cornerRadius: 4))
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(candidate.spokenDescription)
        .accessibilityAddTraits(selected ? [.isSelected, .isButton] : .isButton)
    }
}

/// AppKit may replace the scroll view's backing layer *after* the text
/// view's appearance callback. Repair the newly installed layer before
/// drawing, without moving first responder or touching the field editor.
private final class ExpressionScrollView: NSScrollView {
    var restoreBorder: (() -> Void)?

    override func viewWillDraw() {
        super.viewWillDraw()
        if let layer, layer.borderWidth == 0 { restoreBorder?() }
    }
}
