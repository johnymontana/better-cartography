// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Synchronization

/// The per-run state every tool call of the bridge shares (#502): the revision the agent
/// last saw and the next idempotency key. #329 creates one per agent run and calls
/// `ToolBridge.beginTurn()` before each turn.
///
/// - Every tool call, manifest or control, takes the next key, `OperationKey(runID:index:)`
///   with a 1-based index, so a key's index is the call's ordinal in the run (#324) and
///   the engine sees it as `idempotency_key` on every `invoke` (#535).
/// - `action` and `job` rows are sent with `expectedRevision = lastKnownRevision`;
///   `inspect` rows with none. `lastKnownRevision` follows every `success` and
///   `unchanged` outcome, never a `stale_revision`: after a stale call the agent must read
///   again (an inspection reports the current revision) before it can act.
public final class TurnContext: Sendable {
    public let runID: UUID
    private let state: Mutex<State>

    struct State {
        var lastKnownRevision: UInt64
        var index = 0
        var calls: [(key: String, operationID: String)] = []
    }

    public init(runID: UUID, startingRevision: UInt64) {
        self.runID = runID
        state = Mutex(State(lastKnownRevision: startingRevision))
    }

    public var lastKnownRevision: UInt64 { state.withLock { $0.lastKnownRevision } }

    /// The next key of the run. `operationID` (an operation id, or a control tool's name)
    /// is recorded in `calls` with it.
    public func nextKey(operationID: String? = nil) -> String {
        state.withLock { state in
            state.index += 1
            let key = OperationKey(runID: runID, index: state.index).description
            if let operationID { state.calls.append((key, operationID)) }
            return key
        }
    }

    /// Every keyed call so far, in order.
    public var calls: [(key: String, operationID: String)] { state.withLock { $0.calls } }

    /// Records the revision a `success` or `unchanged` outcome reported.
    public func observe(_ outcome: Outcome) {
        guard let revision = outcome.revision else { return }
        state.withLock { $0.lastKnownRevision = revision }
    }

    /// The revision the next turn's context was read at (`ToolBridge.beginTurn()`).
    public func resync(to revision: UInt64) {
        state.withLock { $0.lastKnownRevision = revision }
    }
}
