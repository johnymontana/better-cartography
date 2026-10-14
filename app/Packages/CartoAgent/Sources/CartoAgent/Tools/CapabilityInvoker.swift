// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation

/// What the tool bridge needs from the engine (#502): the manifest, one row's argument
/// schema, the one typed entry `invoke`, and the current revision. `Engine` is the
/// production conformance; tests script the outcomes the engine cannot produce yet.
public protocol CapabilityInvoker: Sendable {
    /// `schemas/capabilities.json` as text.
    func capabilitiesJSON() -> String
    /// `{"capability": row, "argument_schema": schema}`; throws for an unknown id.
    func describeCapability(id: String) throws -> String
    /// The outcome JSON, tagged by `outcome`. Bad arguments, even text that is not JSON,
    /// are a `validation_error` outcome, not a throw.
    func invoke(operationID: String, argumentsJSON: String, expectedRevision: UInt64?, idempotencyKey: String?) throws -> String
    func currentRevision() -> UInt64
}

extension Engine: CapabilityInvoker {
    public func capabilitiesJSON() -> String { capabilitiesJson() }

    // `describeCapability(id:)` is the generated binding itself.

    public func invoke(operationID: String, argumentsJSON: String, expectedRevision: UInt64?, idempotencyKey: String?) throws -> String {
        try invokeAgent(operationId: operationID, argumentsJson: argumentsJSON, expectedRevision: expectedRevision,
                   idempotencyKey: idempotencyKey)
    }

    public func currentRevision() -> UInt64 { revision() }
}
