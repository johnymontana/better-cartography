// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Observation

/// Text/gesture lifetime only. The injected engine callbacks own parameter,
/// graph and permission validation, preview tokens, Commands and Undo.
@MainActor
@Observable
final class TerrainEditDraft {
    private(set) var isDirty = false
    private(set) var text: [String: String] = [:]
    private(set) var errors: [String: String] = [:]
    var focusRequest: String?
    private(set) var focusSerial: UInt64 = 0
    // Stable throughout one edit, retired only when that draft ends. Native
    // text editors can deliver buffered text/focus callbacks after Escape.
    private(set) var fieldRevision: UInt64 = 0
    // Cancellation/reload must also discard AppKit's buffered text. Acceptance
    // keeps native control identity so Tab/Return do not destroy current focus.
    private(set) var nativeFieldRevision: UInt64 = 0
    @ObservationIgnored private var previewTask: Task<Void, Never>?
    @ObservationIgnored private var generation: UInt64 = 0
    @ObservationIgnored private var editRevision: UInt64 = 0
    @ObservationIgnored private var rejectedFocus: (revision: UInt64, key: String)?
    @ObservationIgnored private let delay: Duration
    @ObservationIgnored private let register: () -> Void
    @ObservationIgnored private let validateCandidate: () throws -> Void
    @ObservationIgnored private let preview: () throws -> Void
    @ObservationIgnored private let commit: () throws -> Void
    @ObservationIgnored private let cancel: () -> Void

    init(delay: Duration = .milliseconds(120), register: @escaping () -> Void,
         validate: @escaping () throws -> Void, preview: @escaping () throws -> Void,
         commit: @escaping () throws -> Void, cancel: @escaping () -> Void) {
        self.delay = delay
        self.register = register
        self.validateCandidate = validate
        self.preview = preview
        self.commit = commit
        self.cancel = cancel
    }

    func fieldCallbacks() -> TerrainDraftFieldCallbacks {
        TerrainDraftFieldCallbacks(draft: self, revision: fieldRevision, nativeRevision: nativeFieldRevision)
    }

    func numberText(_ id: String, value: Double) -> String { text[id] ?? String(value) }
    func stringText(_ id: String, value: String) -> String { text[id] ?? value }

    func string(_ id: String, text value: String, apply: (String) throws -> Void) {
        activate()
        text[id] = value
        change(id, apply: { try apply(value) })
    }

    /// Register before parsing, including the very first invalid keystroke.
    /// A synchronous Save must see the draft before SwiftUI's next update.
    func number(_ id: String, title: String, text value: String,
                apply: (Double) throws -> Void) {
        activate()
        text[id] = value
        guard let number = Double(value.trimmingCharacters(in: .whitespacesAndNewlines)), number.isFinite else {
            errors[id] = "\(title): enter a finite number."
            stopPreview()
            return
        }
        change(id, apply: { try apply(number) })
    }

    func change(_ id: String, apply: () throws -> Void) {
        activate()
        do {
            try apply()
            errors[id] = nil
            errors["pipeline"] = nil
            schedulePreview()
        } catch {
            errors[id] = TerrainEditorError.message(error)
            stopPreview()
        }
    }

    /// Slider/dial/table gestures use the same lifetime as text. No commit is
    /// made until pointer release, keyboard acceptance or document preflight.
    func begin() { activate() }

    func validate() throws {
        stopPreview()
        if let key = errors.keys.sorted().first {
            requestRejectedFocus(key)
            throw TerrainDraftError.message(errors[key] ?? "Correct the terrain draft.")
        }
        do { try validateCandidate() }
        catch {
            errors["pipeline"] = TerrainEditorError.message(error)
            requestRejectedFocus("pipeline")
            throw TerrainEditorError.presentable(error)
        }
    }

    /// An inherited document error sheet can take focus after validation has
    /// already focused the tool. Repeat only that rejected draft's request once
    /// the sheet closes, without validating, previewing or accepting anything.
    @discardableResult
    func restoreRejectedFocusAfterSheet() -> Bool {
        guard let rejectedFocus else { return false }
        self.rejectedFocus = nil
        guard isDirty, rejectedFocus.revision == editRevision,
              errors[rejectedFocus.key] != nil else { return false }
        focusRequest = rejectedFocus.key
        focusSerial &+= 1
        return true
    }

    private func requestRejectedFocus(_ key: String) {
        focusRequest = key
        focusSerial &+= 1
        rejectedFocus = (editRevision, key)
    }

    func accept() throws {
        guard isDirty else { return }
        try validate()
        // No await: the engine commit and the owner's Undo registration are
        // one MainActor callback. Errors retain both registration and text.
        do { try commit() }
        catch { throw TerrainEditorError.presentable(error) }
        clear(resetNativeFields: false)
    }

    func discard() {
        // Retire native field callbacks before restoring the engine/UI. That
        // restoration can itself trigger focus or observation callbacks.
        clear()
        cancel()
    }

    func clear(resetNativeFields: Bool = true) {
        fieldRevision &+= 1
        if resetNativeFields { nativeFieldRevision &+= 1 }
        stopPreview()
        isDirty = false
        text.removeAll()
        errors.removeAll()
        focusRequest = nil
        rejectedFocus = nil
    }

    func waitForPreview() async { await previewTask?.value }

    private func activate() {
        editRevision &+= 1
        rejectedFocus = nil
        isDirty = true
        register()
    }

    private func stopPreview() {
        generation &+= 1
        previewTask?.cancel()
        previewTask = nil
    }

    private func schedulePreview() {
        stopPreview()
        guard errors.isEmpty else { return }
        let expected = generation
        let delay = delay
        previewTask = Task { [weak self] in
            do { try await Task.sleep(for: delay) } catch { return }
            guard let self, self.generation == expected, self.isDirty else { return }
            do { try self.validateCandidate(); try self.preview() }
            catch { self.errors["pipeline"] = TerrainEditorError.message(error) }
        }
    }
}

/// Capture when constructing a native field, not when its callback fires. An
/// obsolete field may still deliver its buffered value or focus-loss action;
/// neither may re-register a discarded draft or accept a newer one.
@MainActor
struct TerrainDraftFieldCallbacks {
    fileprivate weak var draft: TerrainEditDraft?
    let revision: UInt64
    let nativeRevision: UInt64

    func perform(_ action: () throws -> Void) rethrows {
        guard let draft, draft.fieldRevision == revision else { return }
        try action()
    }
}

enum TerrainDraftError: LocalizedError {
    case message(String)
    var errorDescription: String? { if case let .message(message) = self { message } else { nil } }
}
