// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// The user's scripted side of a run. This type grants no model authority;
/// domain schemas, document context and manual commands remain engine-owned.
public enum HeadlessTurn: Sendable, Equatable {
    case prompt(String)
    case hostContext(JSONValue)
    case manual(operationID: String, arguments: JSONValue)
    case approval(scope: String, approve: Bool, argumentsSubset: JSONValue)

    public static func decode(_ value: JSONValue) throws -> Self {
        guard let fields = value.objectValue else { throw HeadlessProtocolError.invalidTurn }
        switch fields["turn"]?.stringValue {
        case "prompt":
            guard Set(fields.keys) == ["turn", "text"], let text = fields["text"]?.stringValue,
                  !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
                throw HeadlessProtocolError.invalidTurn
            }
            return .prompt(text)
        case "host_context":
            guard Set(fields.keys) == ["turn", "context"], let context = fields["context"],
                  context.objectValue != nil else { throw HeadlessProtocolError.invalidTurn }
            return .hostContext(context)
        case "manual":
            guard Set(fields.keys) == ["turn", "operation_id", "arguments"],
                  let id = fields["operation_id"]?.stringValue, !id.isEmpty, id.utf8.count <= 256,
                  let arguments = fields["arguments"], arguments.objectValue != nil else {
                throw HeadlessProtocolError.invalidTurn
            }
            return .manual(operationID: id, arguments: arguments)
        case "approval":
            guard Set(fields.keys).isSubset(of: ["turn", "scope", "answer", "arguments_subset"]),
                  let scope = fields["scope"]?.stringValue, !scope.isEmpty, scope.utf8.count <= 256,
                  let answer = fields["answer"]?.stringValue, ["approve", "deny"].contains(answer) else {
                throw HeadlessProtocolError.invalidTurn
            }
            let subset = fields["arguments_subset"] ?? .null
            guard subset == .null || subset.objectValue != nil else { throw HeadlessProtocolError.invalidTurn }
            return .approval(scope: scope, approve: answer == "approve", argumentsSubset: subset)
        default: throw HeadlessProtocolError.invalidTurn
        }
    }

    /// Match the actual pending call, never an arbitrary approval from history.
    public static func matches(scope: String, argumentsSubset: JSONValue,
                               operationID: String, arguments: JSONValue) -> Bool {
        guard scope == operationID else { return false }
        if argumentsSubset == .null { return true }
        guard let subset = argumentsSubset.objectValue, let actual = arguments.objectValue else { return false }
        return subset.allSatisfy { actual[$0.key] == $0.value }
    }

    /// A registry wrapper keeps its original operation key and arguments for
    /// replay, while Rust stages approval for the inner row. Match the actual
    /// engine scope and inner data; this does not mint or rewrite a grant.
    static func matches(scope: String, argumentsSubset: JSONValue,
                        pending: AgentToolCompletion) -> Bool {
        guard case .needsApproval(_, _, let engineScope) = pending.outcome,
              engineScope == scope else { return false }
        if pending.operationID != "capability.registry.run" {
            return matches(scope: scope, argumentsSubset: argumentsSubset,
                           operationID: pending.operationID, arguments: pending.arguments)
        }
        guard let wrapper = pending.arguments.objectValue,
              Set(wrapper.keys).isSubset(of: ["id", "arguments", "expected_revision"]),
              let innerID = wrapper["id"]?.stringValue,
              innerID != "capability.registry.run",
              let innerArguments = wrapper["arguments"], innerArguments.objectValue != nil else { return false }
        return matches(scope: scope, argumentsSubset: argumentsSubset,
                       operationID: innerID, arguments: innerArguments)
    }
}

/// Task-wide IPC bounds. The CLI owns the total wall deadline; the runtime also
/// carries the remaining tool budget across each explicit prompt/run boundary.
public struct HeadlessBudgets: Sendable, Equatable {
    public let wallSeconds: UInt32
    public let toolCalls: UInt32
    public let repairs: UInt32?

    public static func decode(_ value: JSONValue) throws -> Self {
        guard let fields = value.objectValue,
              Set(fields.keys).isSubset(of: ["wall_seconds", "tool_calls", "repairs"]),
              let wall = positive(fields["wall_seconds"]), let calls = positive(fields["tool_calls"]) else {
            throw HeadlessProtocolError.invalidStart
        }
        let repairs: UInt32?
        if let value = fields["repairs"], value != .null {
            guard case .integer(let number) = value, let bounded = UInt32(exactly: number) else {
                throw HeadlessProtocolError.invalidStart
            }
            repairs = bounded
        } else { repairs = nil }
        return Self(wallSeconds: wall, toolCalls: calls, repairs: repairs)
    }

    private static func positive(_ value: JSONValue?) -> UInt32? {
        guard case .integer(let number) = value, number > 0 else { return nil }
        return UInt32(exactly: number)
    }
}
