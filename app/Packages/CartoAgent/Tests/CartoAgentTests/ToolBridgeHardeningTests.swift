// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Dispatch
import Foundation
import FoundationModels
import Synchronization
import Testing
@testable import CartoAgent

/// Wraps an invoker and records, per `invoke`, whether it ran inside an action slot and
/// how many invokes were in flight; `holdFirst` blocks the first invoke until `release()`.
final class SlotProbeInvoker: CapabilityInvoker {
    let inner: any CapabilityInvoker
    private let holdFirst: Bool
    private let gate = DispatchSemaphore(value: 0)
    let firstEntered = DispatchSemaphore(value: 0)
    private let state = Mutex((entered: 0, inFlight: 0, maximumInFlight: 0, onQueue: [Bool]()))

    init(_ inner: any CapabilityInvoker, holdFirst: Bool = false) {
        self.inner = inner
        self.holdFirst = holdFirst
    }

    func capabilitiesJSON() -> String { inner.capabilitiesJSON() }
    func describeCapability(id: String) throws -> String { try inner.describeCapability(id: id) }
    func currentRevision() -> UInt64 { inner.currentRevision() }

    func invoke(operationID: String, argumentsJSON: String, expectedRevision: UInt64?, idempotencyKey: String?) throws -> String {
        let onQueue = TurnContext.isOnEngineQueue
        let index = state.withLock { state in
            state.entered += 1
            state.inFlight += 1
            state.maximumInFlight = max(state.maximumInFlight, state.inFlight)
            state.onQueue.append(onQueue)
            return state.entered
        }
        defer { state.withLock { $0.inFlight -= 1 } }
        if holdFirst, index == 1 {
            firstEntered.signal()
            gate.wait()
        }
        return try inner.invoke(operationID: operationID, argumentsJSON: argumentsJSON,
                                expectedRevision: expectedRevision, idempotencyKey: idempotencyKey)
    }

    func release() { gate.signal() }

    var entered: Int { state.withLock { $0.entered } }
    var maximumInFlight: Int { state.withLock { $0.maximumInFlight } }
    var onQueue: [Bool] { state.withLock { $0.onQueue } }
}

/// #564: concurrent calls of one turn, revision monotonicity and the engine queue.
struct ToolBridgeHardeningTests {
    static let layerID = "6f1d2c3b-4a59-4e6f-8a7b-9c0d1e2f3a4b"

    static func success(_ revision: UInt64) -> String {
        #"{"outcome": "success", "revision": \#(revision), "result": true, "summary": "visibility set"}"#
    }

    /// Two same-turn edits through `Tool.call` both commit: the second is sent at the
    /// revision the first committed. `layer.visibility.set` is pending-adapter (#326) on
    /// main, so only the scripted invoker can make it commit; nothing here is engine
    /// evidence of the edit itself.
    @Test func twoConcurrentEditsBothCommit() async throws {
        let invoker = ScriptedInvoker(outcomes: ["layer.visibility.set": [Self.success(8), Self.success(9)]], revision: 7)
        let (catalog, turn) = try BridgeFixtures.catalog(invoker: invoker)
        let tool = try #require(catalog.tool(named: "layer_visibility_set"))
        let arguments = try GeneratedContent(json: #"{"layer_id": "\#(Self.layerID)", "visible": false}"#)
        async let first = tool.call(arguments: arguments)
        async let second = tool.call(arguments: arguments)
        let outcomes = try await [first, second].map(\.outcome.tag)
        #expect(outcomes == ["success", "success"])
        let calls = invoker.calls.filter { $0.operationID == "layer.visibility.set" }
        #expect(calls.map(\.expectedRevision) == [7, 8])
        #expect(turn.lastKnownRevision == 9)
        #expect(Set(calls.compactMap(\.idempotencyKey)).count == 2)
    }

    /// While one call is in the engine, another call of the run waits for the slot.
    @Test func aSecondCallWaitsForTheFirst() async throws {
        let scripted = ScriptedInvoker(outcomes: ["layer.visibility.set": [Self.success(8), Self.success(9)]], revision: 7)
        let probe = SlotProbeInvoker(scripted, holdFirst: true)
        let (catalog, turn) = try BridgeFixtures.catalog(invoker: probe)
        let tool = try #require(catalog.tool(named: "layer_visibility_set"))
        let arguments = try GeneratedContent(json: #"{"layer_id": "\#(Self.layerID)", "visible": true}"#)
        let first = Task { try await tool.call(arguments: arguments) }
        // Wait off the cooperative pool until the first call holds the slot.
        await withCheckedContinuation { continuation in
            DispatchQueue.global().async {
                probe.firstEntered.wait()
                continuation.resume()
            }
        }
        let second = Task { try await tool.call(arguments: arguments) }
        try await Task.sleep(for: .milliseconds(200))
        #expect(probe.entered == 1, "the second call entered the engine while the first held the slot")
        probe.release()
        let outcomes = try await [first.value, second.value].map(\.outcome)
        #expect(outcomes == [.success(revision: 8, result: .bool(true), summary: "visibility set"),
                             .success(revision: 9, result: .bool(true), summary: "visibility set")])
        #expect(probe.maximumInFlight == 1)
        #expect(scripted.calls.map(\.expectedRevision) == [7, 8])
        #expect(turn.lastKnownRevision == 9)
    }

    /// An inspection that reports an older revision after an action never moves the
    /// revision back; `resync(to:)` is the explicit set between turns and still can.
    @Test func theRevisionNeverDecreasesButResyncSets() async throws {
        let invoker = ScriptedInvoker(outcomes: [
            "layer.visibility.set": [Self.success(9)],
            "layer.tree.list": [#"{"outcome": "success", "revision": 5, "result": []}"#],
        ], revision: 7)
        let (catalog, turn) = try BridgeFixtures.catalog(invoker: invoker)
        let edit = try #require(catalog.tool(named: "layer_visibility_set"))
        let list = try #require(catalog.tool(named: "layer_tree_list"))
        #expect(edit.invoke(argumentsJSON: #"{"layer_id": "\#(Self.layerID)", "visible": true}"#).outcome.revision == 9)
        #expect(turn.lastKnownRevision == 9)
        #expect(list.invoke(argumentsJSON: "{}").outcome.revision == 5)
        #expect(turn.lastKnownRevision == 9)
        turn.observe(.unchanged(revision: 4))
        #expect(turn.lastKnownRevision == 9)
        turn.observe(.staleRevision(expected: 9, actual: 12))
        #expect(turn.lastKnownRevision == 9)
        turn.resync(to: 3)
        #expect(turn.lastKnownRevision == 3)
        // The inspection was sent without a revision, the edit with the slot's.
        #expect(invoker.calls.map(\.expectedRevision) == [7, nil])
    }

    /// Through a real `LanguageModelSession` driven by the fake model, every engine call
    /// (manifest tool, discovery, inspection) runs on the run's engine queue, not on the
    /// cooperative pool.
    @Test func sessionToolCallsRunOnTheEngineQueue() async throws {
        let (engine, _, directory) = try BridgeFixtures.engineWithSquare()
        _ = directory
        let probe = SlotProbeInvoker(engine)
        let bridge = try ToolBridge(invoker: probe, runID: UUID())
        #expect(!TurnContext.isOnEngineQueue)
        let result = try await FakeProviderRoutingTests.run([
            ("layer_tree_list", "{}"),
            ("discover_capabilities", #"{"domain": "layer"}"#),
            ("inspect", #"{"tool_name": "layer_tree_list"}"#),
        ], bridge: bridge, phase: .documentData, text: "which layers are there?")
        #expect(FakeProviderRoutingTests.outputs(result).map(\.tool) == ["layer_tree_list", "discover_capabilities", "inspect"])
        #expect(probe.onQueue == [true, true, true])
        #expect(bridge.turn.lastKnownRevision == 1)
    }

    /// The real engine: two concurrent `capability_registry_run` calls wrapping
    /// `layer.tree.list` both succeed at revision 1 (no edit: a real two-commit run waits
    /// for #326's visibility adapter).
    @Test func twoConcurrentRegistryRunsSucceedOnTheRealEngine() async throws {
        let (engine, _, directory) = try BridgeFixtures.engineWithSquare()
        _ = directory
        let (catalog, turn) = try BridgeFixtures.catalog(invoker: engine)
        let run = try #require(catalog.tool(named: "capability_registry_run"))
        let arguments = try GeneratedContent(json: #"{"id": "layer.tree.list", "arguments": "{}"}"#)
        async let first = run.call(arguments: arguments)
        async let second = run.call(arguments: arguments)
        let outcomes = try await [first, second].map(\.outcome)
        for outcome in outcomes {
            #expect(outcome.tag == "success", "\(outcome)")
            #expect(outcome.revision == 1)
        }
        #expect(turn.lastKnownRevision == 1)
        #expect(turn.calls.map(\.operationID) == ["capability.registry.run", "capability.registry.run"])
    }

    /// The synchronous entry still works from any thread outside a slot.
    @Test func theSynchronousEntryRunsInTheSlotToo() throws {
        let probe = SlotProbeInvoker(ScriptedInvoker(revision: 0))
        let (catalog, _) = try BridgeFixtures.catalog(invoker: probe)
        let list = try #require(catalog.tool(named: "layer_tree_list"))
        #expect(list.invoke(argumentsJSON: "{}").outcome.tag == "success")
        #expect(probe.onQueue == [true])
    }

    /// The public synchronous discovery and inspection entries take the slot as well, so
    /// a caller outside `Tool.call` cannot run an engine operation beside a slotted one.
    @Test func synchronousDiscoveryAndInspectionRunInTheSlot() throws {
        let (engine, _, directory) = try BridgeFixtures.engineWithSquare()
        _ = directory
        let probe = SlotProbeInvoker(engine)
        let bridge = try ToolBridge(invoker: probe, runID: UUID())
        let discover = try #require(bridge.router.controlTools.compactMap { $0 as? DiscoverCapabilitiesTool }.first)
        let inspect = try #require(bridge.router.controlTools.compactMap { $0 as? InspectTool }.first)
        #expect(discover.list(domain: "layer", state: nil, query: nil).contains("layer_tree_list"))
        _ = inspect.inspect(toolName: "layer_tree_list")
        #expect(probe.entered == 2)
        #expect(probe.onQueue == [true, true])
        #expect(!TurnContext.isOnEngineQueue)
    }
}
