// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels

/// A Foundation Models tool built at runtime from one manifest row (#502): its name is
/// the row id with dots replaced by underscores, its parameters the row's argument schema
/// through `SchemaBridge`, and a call is `invoke` of that row. Rows that are not
/// implemented are tools too, so a call answers `unavailable` with the owner or milestone
/// instead of the model guessing the feature does not exist.
public struct ManifestTool: Tool, Sendable {
    public typealias Arguments = GeneratedContent
    public typealias Output = OutcomeRepresentation

    public let row: CapabilityRow
    public let name: String
    public let description: String
    public let parameters: GenerationSchema
    public let bridged: BridgedSchema
    let invoker: any CapabilityInvoker
    let turn: TurnContext

    public init(row: CapabilityRow, bridged: BridgedSchema, invoker: any CapabilityInvoker, turn: TurnContext) {
        self.row = row
        self.name = row.toolName
        self.description = Self.description(of: row)
        self.parameters = bridged.schema
        self.bridged = bridged
        self.invoker = invoker
        self.turn = turn
    }

    private init(copying tool: Self, description: String) {
        self.row = tool.row
        self.name = tool.name
        self.description = description
        self.parameters = tool.parameters
        self.bridged = tool.bridged
        self.invoker = tool.invoker
        self.turn = tool.turn
    }

    /// An immutable description for this outer generation, not admission or
    /// permission. The monitor still resolves the actual inner row and arguments.
    func presenting(_ presentation: GoalPlanPresentation) -> Self {
        var prefix = ""
        if presentation == .needsPlan {
            if row.id == "capability.registry.run" {
                prefix = "Runner prerequisite: inner effects require goal_plan admitted via switch_phase; inner reads do not. "
            } else if row.kind != "inspect" {
                prefix = "Runner prerequisite: admit goal_plan via switch_phase before this effect. "
            }
        }
        return Self(copying: self, description: prefix + Self.description(of: row))
    }

    /// The summary, then what kind of call it is and whether it can run now.
    static func description(of row: CapabilityRow) -> String {
        var text = row.summary
        text += " [\(row.kind), \(row.effect)"
        if !row.prerequisites.isEmpty { text += "; needs \(row.prerequisites.joined(separator: ", "))" }
        text += "]"
        if row.availability.state == "host-only" {
            text += " Requires the native app host and its actual user/file decision; the standalone engine reports unavailable."
        } else if !row.isImplemented {
            text += " Not callable in this build: \(row.availabilityText); a call reports unavailable."
        }
        return text
    }

    /// Runs in the run's action slot (`TurnContext.withActionSlot`): on its serial GCD
    /// engine queue, off Swift's cooperative pool, one engine call at a time (#564).
    public func call(arguments: GeneratedContent) async throws -> OutcomeRepresentation {
        let json = arguments.jsonString
        let tool = self
        return await turn.withActionSlot { expected in
            tool.run(argumentsJSON: json, expectedRevision: tool.row.kind == "inspect" ? nil : expected)
        }
    }

    /// Normalises model-written arguments and invokes the row, blocking the caller until
    /// the run's action slot is free and the engine answered. Must not be called from
    /// inside a slot.
    public func invoke(argumentsJSON: String) -> OutcomeRepresentation {
        turn.withActionSlotSync { expected in
            run(argumentsJSON: argumentsJSON, expectedRevision: row.kind == "inspect" ? nil : expected)
        }
    }

    /// One call inside the slot: the next key, normalisation, `invoke`, `observe`.
    func run(argumentsJSON: String, expectedRevision: UInt64?) -> OutcomeRepresentation {
        let key = turn.nextKey(operationID: row.id)
        let observer = invoker as? any ToolInvocationObserver
        var normalizedJSON = argumentsJSON
        let outcome: Outcome
        if let refusal = observer?.beforeNormalization(operationID: row.id, key: key) {
            outcome = refusal
        } else { switch ArgumentNormalizer.normalize(argumentsJSON, bridged: bridged) {
        case .invalid(let problems):
            outcome = .validationError(problems)
        case .arguments(let json):
            normalizedJSON = json
            if let refusal = observer?.beforeInvocation(operationID: row.id, argumentsJSON: json,
                                                        expectedRevision: expectedRevision, key: key) {
                outcome = refusal
            } else {
                do {
                    outcome = Outcome.decode(try invoker.invoke(operationID: row.id, argumentsJSON: json,
                                                                expectedRevision: expectedRevision, idempotencyKey: key))
                } catch {
                    outcome = .failed(message: String(describing: error))
                }
            }
        }
        }
        turn.observe(outcome)
        observer?.resolved(operationID: row.id, argumentsJSON: normalizedJSON,
                           expectedRevision: expectedRevision, key: key, outcome: outcome)
        return OutcomeRepresentation(operationID: row.id, toolName: name, outcome: outcome, operationKey: key)
    }
}
