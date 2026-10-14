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

    /// The summary, then what kind of call it is and whether it can run now.
    static func description(of row: CapabilityRow) -> String {
        var text = row.summary
        text += " [\(row.kind), \(row.effect)"
        if !row.prerequisites.isEmpty { text += "; needs \(row.prerequisites.joined(separator: ", "))" }
        text += "]"
        if !row.isImplemented {
            text += " Not callable in this build: \(row.availabilityText); a call reports unavailable."
        }
        return text
    }

    public func call(arguments: GeneratedContent) async throws -> OutcomeRepresentation {
        invoke(argumentsJSON: arguments.jsonString)
    }

    /// Normalises model-written arguments and invokes the row. Synchronous: the engine
    /// call blocks the calling thread, never the main actor's caller (a tool call runs
    /// off it).
    public func invoke(argumentsJSON: String) -> OutcomeRepresentation {
        let key = turn.nextKey(operationID: row.id)
        let outcome: Outcome
        switch ArgumentNormalizer.normalize(argumentsJSON, bridged: bridged) {
        case .invalid(let problems):
            outcome = .validationError(problems)
        case .arguments(let json):
            let expected = row.kind == "inspect" ? nil : turn.lastKnownRevision
            do {
                outcome = Outcome.decode(try invoker.invoke(operationID: row.id, argumentsJSON: json,
                                                            expectedRevision: expected, idempotencyKey: key))
            } catch {
                outcome = .failed(message: String(describing: error))
            }
        }
        turn.observe(outcome)
        return OutcomeRepresentation(operationID: row.id, toolName: name, outcome: outcome)
    }
}
