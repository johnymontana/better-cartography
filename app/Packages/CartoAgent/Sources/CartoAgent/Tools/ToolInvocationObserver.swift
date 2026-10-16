// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// Trusted host-side runner admission and evidence. Model arguments never select an
/// observer, grant a scope or change its state. Called on the turn's engine queue.
public protocol ToolInvocationObserver: Sendable {
    /// Local repair/cancellation admission before normalization can itself fail.
    func beforeNormalization(operationID: String, key: String) -> Outcome?
    /// Called after argument normalization, immediately before invoking the engine.
    /// A refusal prevents that invocation; the Rust policy still owns authorization.
    func beforeInvocation(operationID: String, argumentsJSON: String,
                          expectedRevision: UInt64?, key: String) -> Outcome?
    /// Includes local normalization failures as well as actual engine answers.
    func resolved(operationID: String, argumentsJSON: String,
                  expectedRevision: UInt64?, key: String, outcome: Outcome)
    /// The actual whole-value representation prepared by ManifestTool. Native
    /// execution and transformed discovery-control text are separate contracts.
    func preparedPresentation(_ representation: OutcomeRepresentation)
}

public extension ToolInvocationObserver {
    func preparedPresentation(_ representation: OutcomeRepresentation) {}
}
