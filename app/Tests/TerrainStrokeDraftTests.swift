// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing

@MainActor
struct TerrainStrokeDraftTests {
    @Test func readyPrefixWhilePointerDownCannotPassDocumentPreflight() throws {
        let registry = PendingTerrainEdits()
        let pending = PendingTerrainEdit()
        let draft = TerrainStrokeDraft()
        var commands = 0
        draft.begin()
        pending.set(in: registry, validate: { try draft.validate() }, commit: {
            commands += 1
            draft.clear()
        }, discard: { draft.clear() })
        let first = draft.preparing()
        #expect(draft.completed(first))
        #expect(throws: (any Error).self) { try registry.flush() }
        #expect(registry.hasPendingEdits && commands == 0)

        draft.changed()
        draft.released()
        let last = draft.preparing()
        #expect(!draft.completed(first))
        #expect(throws: (any Error).self) { try registry.flush() }
        #expect(draft.completed(last))
        try registry.flush()
        try registry.flush()
        #expect(commands == 1 && !registry.hasPendingEdits)
    }

    @Test func finalStrokeAcceptsOnlyItsOwnDraftWhileAnotherEditorKeepsTyping() throws {
        let registry = PendingTerrainEdits()
        let strokePending = PendingTerrainEdit()
        let otherPending = PendingTerrainEdit()
        let draft = TerrainStrokeDraft()
        var commands: [String] = []
        var otherValidations = 0
        draft.begin()
        strokePending.set(in: registry, validate: { try draft.validate() }, commit: {
            commands.append("stroke")
            draft.clear()
        }, discard: { draft.clear() })
        draft.released()
        let final = draft.preparing()
        // A different editor starts a valid but unsubmitted draft while the
        // final prefix is on its worker. Stroke completion is not a Save action.
        otherPending.set(in: registry, validate: { otherValidations += 1 }, commit: {
            commands.append("other editor")
        }, discard: {})
        #expect(throws: (any Error).self) { try strokePending.acceptCurrent() }
        #expect(commands.isEmpty && strokePending.isPending && otherPending.isPending)
        #expect(otherValidations == 0)
        #expect(draft.completed(final))
        try strokePending.acceptCurrent()
        try strokePending.acceptCurrent()
        #expect(commands == ["stroke"])
        #expect(!strokePending.isPending && otherPending.isPending && registry.hasPendingEdits)
        #expect(otherValidations == 0, "Completing A must not validate, focus or accept B")
        try registry.flush() // The next explicit Save still accepts all owners.
        #expect(commands == ["stroke", "other editor"])
        #expect(otherValidations == 1 && !registry.hasPendingEdits)
    }

    @Test func failedFinalPreparationRetainsCorrectableStrokeAndCancelDropsLateResult() throws {
        let registry = PendingTerrainEdits()
        let pending = PendingTerrainEdit()
        let draft = TerrainStrokeDraft()
        var discarded = 0
        draft.begin()
        pending.set(in: registry, validate: { try draft.validate() }, commit: {
            Issue.record("Failed stroke must not be accepted")
        }, discard: { discarded += 1; draft.clear() })
        draft.released()
        let final = draft.preparing()
        draft.failed(final)
        #expect(throws: (any Error).self) { try registry.flush() }
        #expect(registry.hasPendingEdits && !draft.isPreparing)
        registry.cancelAll()
        #expect(discarded == 1 && !draft.isPending)
        #expect(!draft.completed(final))
        draft.begin()
        let newer = draft.preparing()
        draft.failed(final)
        #expect(draft.isPreparing, "An obsolete failure cannot end the new stroke")
        #expect(draft.completed(newer))
    }

    @Test func nativeRefusalAfterReadyKeepsDraftAndNeverRegistersUndo() throws {
        let registry = PendingTerrainEdits()
        let pending = PendingTerrainEdit()
        let draft = TerrainStrokeDraft()
        var locked = false
        var commands = 0
        draft.begin()
        draft.released()
        #expect(draft.completed(draft.preparing()))
        pending.set(in: registry, validate: {
            try draft.validate()
            if locked { throw TerrainDraftError.message("The layer is locked.") }
        }, commit: { commands += 1 }, discard: { draft.clear() })
        locked = true
        #expect(throws: (any Error).self) { try registry.flush() }
        #expect(commands == 0 && registry.hasPendingEdits)
        registry.cancelAll()
        #expect(!draft.isPending)
    }

    @Test func brushNumericDraftRegistersBeforeParsingAndUsesSharedBounds() throws {
        let engine = Engine()
        let registry = PendingTerrainEdits()
        let pending = PendingTerrainEdit()
        var radius = 100.0
        var accepted = 0
        var draft: TerrainEditDraft?
        draft = TerrainEditDraft(register: {
            pending.set(in: registry, validate: { try draft?.validate() },
                        commit: { try draft?.accept() }, discard: { draft?.discard() })
        }, validate: {
            try engine.validateTerrainBrush(radiusM: radius, hardness: 0.5, strength: 0.25)
        }, preview: {}, commit: { accepted += 1 }, cancel: {})
        let editor = try #require(draft)
        editor.number("radius", title: "Radius", text: "-") { radius = $0 }
        #expect(registry.hasPendingEdits)
        #expect(throws: (any Error).self) { try registry.flush() }
        #expect(editor.numberText("radius", value: radius) == "-")
        editor.number("radius", title: "Radius", text: "0") { radius = $0 }
        #expect(throws: (any Error).self) { try registry.flush() }
        editor.number("radius", title: "Radius", text: "30") { radius = $0 }
        try registry.flush()
        #expect(accepted == 1 && !registry.hasPendingEdits)
        editor.clear()
        draft = nil
    }

    @Test func cancelledBrushFieldCannotReviveOptionsOrFlushAnotherEditorsNewDraft() throws {
        let engine = Engine()
        let registry = PendingTerrainEdits()
        let configurationPending = PendingTerrainEdit()
        let otherPending = PendingTerrainEdit()
        var radius = 100.0
        var savedRadius = radius
        var accepted: [String] = []
        var draft: TerrainEditDraft?
        draft = TerrainEditDraft(register: {
            configurationPending.set(in: registry, validate: { try draft?.validate() },
                commit: { try draft?.accept() }, discard: { draft?.discard() })
        }, validate: {
            try engine.validateTerrainBrush(radiusM: radius, hardness: 0.5, strength: 0.25)
        }, preview: {}, commit: {
            savedRadius = radius
            accepted.append("brush options")
        }, cancel: { radius = savedRadius })
        let editor = try #require(draft)
        let oldField = editor.fieldCallbacks()
        // Match the brush adapter's captured setter and global preflight. A
        // late native blur must not flush another owner's newer registration.
        let oldText: (String) -> Void = { text in
            oldField.perform { editor.number("radius", title: "Radius", text: text) { radius = $0 } }
        }
        oldText("-")
        #expect(throws: (any Error).self) { try registry.flush() }
        configurationPending.cancel()
        #expect(!registry.hasPendingEdits && radius == 100)
        let currentField = editor.fieldCallbacks()
        #expect(currentField.nativeRevision != oldField.nativeRevision)

        otherPending.set(in: registry, validate: {}, commit: { accepted.append("other editor") }, discard: {})
        oldText("-")
        try oldField.perform { try registry.flush() }
        #expect(!configurationPending.isPending && otherPending.isPending)
        #expect(editor.errors.isEmpty && accepted.isEmpty)

        currentField.perform { editor.number("radius", title: "Radius", text: "30") { radius = $0 } }
        try oldField.perform { try registry.flush() }
        #expect(configurationPending.isPending && otherPending.isPending && accepted.isEmpty)
        try currentField.perform { try registry.flush() } // A fresh explicit Done accepts both owners.
        #expect(accepted == ["other editor", "brush options"] && savedRadius == 30)
        #expect(!registry.hasPendingEdits)
        #expect(editor.fieldCallbacks().nativeRevision == currentField.nativeRevision,
                "Successful acceptance preserves the native field for Tab/Return")
        oldText("-")
        #expect(!registry.hasPendingEdits && editor.errors.isEmpty)
        editor.clear()
        draft = nil
    }

    @Test func documentCloseCancelsFinalWorkerWithoutAcceptingItsLatePrefix() async {
        let requests = DocumentRequests()
        let request = MetadataRequest()
        let registry = PendingTerrainEdits()
        let pending = PendingTerrainEdit()
        let draft = TerrainStrokeDraft()
        let gate = BrushWorkerGate()
        var commands = 0
        var cancellations = 0
        draft.begin()
        pending.set(in: registry, validate: { try draft.validate() }, commit: { commands += 1 }, discard: {
            cancellations += 1
            draft.clear()
        })
        draft.released()
        let revision = draft.preparing()
        #expect(requests.register(request))
        let task = request.start(cancelPreparation: { gate.release() }, prepare: {
            try gate.prepare()
        }, apply: { _ in
            if draft.completed(revision) { try registry.flush() }
        }, failure: { _ in Issue.record("Closed document must discard preparation errors") })
        await gate.waitUntilStarted()
        // This is the same ordering used by document close: draft discard,
        // native cancellation, then destruction of the engine authoring state.
        registry.cancelAll()
        requests.close()
        await task.value
        #expect(cancellations == 1 && commands == 0)
        #expect(!draft.isPending && !request.isLoading)
        #expect(!draft.completed(revision))
        #expect(!requests.register(MetadataRequest()))
    }

    @Test func viewportCoordinatesUseShownAspectAndTopLeftWithoutBackingScale() throws {
        let extent = ViewExtent(minX: 100, minY: 200, maxX: 200, maxY: 300)
        let mapping = try #require(TerrainBrushViewport(extent: extent, size: CGSize(width: 200, height: 100)))
        // A square stored extent is expanded horizontally to match this canvas.
        let topLeft = try #require(mapping.mapPoint(.zero))
        let center = try #require(mapping.mapPoint(CGPoint(x: 100, y: 50)))
        let bottomRight = try #require(mapping.mapPoint(CGPoint(x: 200, y: 100)))
        #expect(topLeft.x == 50 && topLeft.y == 300)
        #expect(center.x == 150 && center.y == 250)
        #expect(bottomRight.x == 250 && bottomRight.y == 200)
        // Doubling native point coordinates and the view size describes the
        // same world address. A Retina backingScaleFactor is never an input.
        let doubled = try #require(TerrainBrushViewport(extent: extent, size: CGSize(width: 400, height: 200)))
        let same = try #require(doubled.mapPoint(CGPoint(x: 200, y: 100)))
        #expect(same.x == center.x && same.y == center.y)
        #expect(TerrainBrushViewport(extent: extent, size: .zero) == nil)
        #expect(mapping.mapPoint(CGPoint(x: Double.nan, y: 0)) == nil)
    }
}

private final class BrushWorkerGate: @unchecked Sendable {
    private let started = AsyncStream<Void>.makeStream()
    private let condition = NSCondition()
    private var released = false

    func prepare() throws -> Int {
        condition.lock()
        defer { condition.unlock() }
        started.continuation.yield(())
        started.continuation.finish()
        let deadline = Date(timeIntervalSinceNow: 3)
        while !released {
            guard condition.wait(until: deadline) else { throw BrushWorkerTimeout.expired }
        }
        return 1
    }
    func release() {
        condition.lock()
        released = true
        condition.broadcast()
        condition.unlock()
    }
    func waitUntilStarted() async {
        for await _ in started.stream { return }
    }
}
private enum BrushWorkerTimeout: Error { case expired }
