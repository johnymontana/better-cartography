// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels

// The five control tools (#502, ADR 0012): present in every phase, never routed away.
// They are not operations, so they are written by hand; discovery and inspection still
// read the Rust registry through `capability.registry.list` and `.describe`.

/// The control tools' names, in the order every phase presents them.
public enum ControlToolName {
    public static let discover = "discover_capabilities"
    public static let inspect = "inspect"
    public static let switchPhase = "switch_phase"
    public static let askUser = "ask_user"
    public static let finish = "finish"
    public static let all = [discover, inspect, switchPhase, askUser, finish]
}

/// Lists manifest rows as tool lines: `tool_name — summary [state, effect, kind]`.
public struct DiscoverCapabilitiesTool: Tool, Sendable {
    public let name = ControlToolName.discover
    public let description = """
        List the map tools this app has, optionally of one domain (document, layer, view, projection, data, \
        table, asset, tile, style, label, terrain, render, export, job, capability, host, model, agent), one \
        availability state (implemented, pending-adapter, host-only, unavailable) or matching words. Each line \
        is a tool name, what it does and whether it can run now. Use inspect for a tool's arguments.
        """

    @Generable
    public struct Arguments {
        @Guide(description: "A manifest domain such as layer, style or terrain; omit for every domain")
        public var domain: String?
        @Guide(description: "implemented, pending-adapter, host-only or unavailable; omit for every state")
        public var state: String?
        @Guide(description: "Words the tool's name or summary must contain; omit to list all")
        public var query: String?
    }

    public static let lineLimit = 40

    let invoker: any CapabilityInvoker
    let turn: TurnContext

    /// Runs in the run's action slot, like every engine call of the run (#564).
    public func call(arguments: Arguments) async throws -> String {
        let (domain, state, query) = (arguments.domain, arguments.state, arguments.query)
        let tool = self
        return await turn.withActionSlot { _ in tool.unslottedList(domain: domain, state: state, query: query, includeKey: true) }
    }

    /// `call`, blocking: takes the run's action slot, so no other call of the run runs an
    /// engine operation meanwhile (#564). Must not be called from inside a slot.
    public func list(domain: String?, state: String?, query: String?) -> String {
        turn.withActionSlotSync { _ in unslottedList(domain: domain, state: state, query: query) }
    }

    /// The body; the caller holds the action slot.
    func unslottedList(domain: String?, state: String?, query: String?, includeKey: Bool = false) -> String {
        let key = turn.nextKey(operationID: name)
        return (includeKey ? "operation_key: \(key)\n" : "") + { () -> String in
        var args: [String: JSONValue] = [:]
        if let domain = domain?.trimmingCharacters(in: .whitespaces).lowercased(), !domain.isEmpty {
            args["domain"] = .string(domain)
        }
        let outcome: Outcome
        do {
            outcome = Outcome.decode(try invoker.invoke(operationID: "capability.registry.list",
                                                        argumentsJSON: JSONValue.object(args).jsonText,
                                                        expectedRevision: nil, idempotencyKey: key))
        } catch {
            outcome = .failed(message: String(describing: error))
        }
        guard case .success(_, let result, _) = outcome else {
            return OutcomeRepresentation(operationID: "capability.registry.list", toolName: name, outcome: outcome).text
        }
        guard let manifest = try? CapabilityManifest(json: result.jsonText) else {
            return "outcome: failed\nmessage: the capability list could not be read"
        }
        var rows = manifest.rows
        if let state = state?.trimmingCharacters(in: .whitespaces).lowercased(), !state.isEmpty {
            rows = rows.filter { $0.availability.state == state }
        }
        let words = (query ?? "").lowercased().split { !$0.isLetter && !$0.isNumber }.map(String.init).filter { $0.count > 1 }
        if !words.isEmpty {
            let haystack = { (row: CapabilityRow) in "\(row.id) \(row.toolName) \(row.summary)".lowercased() }
            let all = rows.filter { row in words.allSatisfy { haystack(row).contains($0) } }
            if all.isEmpty {
                let scored = rows.map { row in (row, words.filter { haystack(row).contains($0) }.count) }
                rows = scored.filter { $0.1 > 0 }.sorted { $0.1 > $1.1 }.map(\.0)
            } else {
                rows = all
            }
        }
        guard !rows.isEmpty else {
            return "No tool matches. Domains: \(Self.domainList). Call \(name) with fewer filters."
        }
        var lines = rows.prefix(Self.lineLimit).map { row in
            "\(row.toolName) — \(Self.shorten(row.summary)) [\(row.availabilityText), \(row.effect), \(row.kind)]"
        }
        if rows.count > Self.lineLimit {
            lines.append("… \(rows.count - Self.lineLimit) more; narrow with domain, state or query.")
        }
        return lines.joined(separator: "\n")
            }()
    }

    static let domainList = Set(ToolPhase.allCases.flatMap(\.domains)).sorted().joined(separator: ", ")

    static func shorten(_ s: String, limit: Int = 140) -> String {
        guard s.count > limit else { return s }
        return String(s.prefix(limit - 1)) + "…"
    }
}

/// One tool's arguments (name, type, unit, required, doc), availability, effect and
/// prerequisites, from `capability.registry.describe`.
public struct InspectTool: Tool, Sendable {
    public let name = ControlToolName.inspect
    public let description = "Describe one tool: its arguments with types, units and whether each is required, whether it can run now, its effect and prerequisites."

    @Generable
    public struct Arguments {
        @Guide(description: "The tool name exactly as discover_capabilities lists it, e.g. layer_tree_list")
        public var tool_name: String
    }

    let invoker: any CapabilityInvoker
    let manifest: CapabilityManifest
    let turn: TurnContext
    private let ranking: PhaseRanking?
    private let controls: ControlState?

    init(invoker: any CapabilityInvoker, manifest: CapabilityManifest, turn: TurnContext,
         ranking: PhaseRanking? = nil, controls: ControlState? = nil) {
        self.invoker = invoker
        self.manifest = manifest
        self.turn = turn
        self.ranking = ranking
        self.controls = controls
    }

    /// Runs in the run's action slot, like every engine call of the run (#564).
    public func call(arguments: Arguments) async throws -> String {
        let toolName = arguments.tool_name
        let tool = self
        return await turn.withActionSlot { _ in tool.unslottedInspect(toolName: toolName, includeKey: true) }
    }

    /// `call`, blocking: takes the run's action slot, so no other call of the run runs an
    /// engine operation meanwhile (#564). Must not be called from inside a slot.
    public func inspect(toolName: String) -> String {
        turn.withActionSlotSync { _ in unslottedInspect(toolName: toolName) }
    }

    /// The body; the caller holds the action slot.
    func unslottedInspect(toolName: String, includeKey: Bool = false) -> String {
        let key = turn.nextKey(operationID: name)
        return (includeKey ? "operation_key: \(key)\n" : "") + { () -> String in
        let trimmed = toolName.trimmingCharacters(in: .whitespacesAndNewlines)
        if ControlToolName.all.contains(trimmed) {
            return "\(trimmed) is a control tool; its arguments are in its own description."
        }
        guard let id = manifest.operationID(forTool: trimmed) ?? manifest.row(id: trimmed)?.id else {
            return "No tool is named \(trimmed). Call \(ControlToolName.discover) to list tool names."
        }
        let outcome: Outcome
        do {
            outcome = Outcome.decode(try invoker.invoke(operationID: "capability.registry.describe",
                                                        argumentsJSON: JSONValue.object(["id": .string(id)]).jsonText,
                                                        expectedRevision: nil, idempotencyKey: key))
        } catch {
            outcome = .failed(message: String(describing: error))
        }
        guard case .success(_, let result, _) = outcome,
              let rowJSON = result["capability"],
              let row = try? JSONDecoder().decode(CapabilityRow.self, from: Data(rowJSON.jsonText.utf8)) else {
            return OutcomeRepresentation(operationID: "capability.registry.describe", toolName: name, outcome: outcome).text
        }
        let properties = result["argument_schema"]?["properties"]?.objectValue ?? [:]
        var lines = [
            "tool: \(row.toolName)",
            "operation: \(row.id)",
            "summary: \(row.summary)",
            "kind: \(row.kind)",
            "effect: \(row.effect)",
            "availability: \(row.availabilityText)",
            "prerequisites: \(row.prerequisites.isEmpty ? "none" : row.prerequisites.joined(separator: ", "))",
            "undoable: \(row.undoable)",
        ]
        if row.arguments.isEmpty {
            lines.append("arguments: none")
        } else {
            lines.append("arguments:")
            for argument in row.arguments {
                var text = "- \(argument.name): \(argument.type)"
                if argument.unit != "none" { text += ", unit \(argument.unit)" }
                text += argument.required ? ", required" : ", optional"
                if let values = properties[argument.name]?["enum"]?.arrayValue?.compactMap(\.stringValue), !values.isEmpty {
                    text += ", one of \(values.joined(separator: " | "))"
                }
                if !argument.doc.isEmpty { text += " — \(argument.doc)" }
                lines.append(text)
            }
        }
        if let active = controls?.activeTools {
            lines.append("callable_in_current_turn: \(active.names.contains(row.toolName))")
            if row.isImplemented || row.availability.state == "host-only", !active.names.contains(row.toolName), let ranking, let controls {
                // An inspected row must be reachable, including one crowded out of
                // its own phase's five domain slots. Carry the original goal and
                // pin the exact inspected operation; do not treat discovery as an
                // invocation or infer permission from a natural-language phase hint.
                let phase = ranking.candidates(for: active.phase).contains(where: { $0.id == row.id })
                    ? active.phase : ToolPhase.phase(forDomain: row.domain)
                var request = active.request
                request.requestedOperationIDs = [row.id]
                let names = ControlToolName.all + ranking.domainTools(for: phase, request: request).map(\.name)
                if names.contains(row.toolName) {
                    controls.record(PhaseSwitch(phase: phase, reason: "Present the inspected tool \(row.toolName)",
                                                request: request, toolNames: names))
                    lines.append("Next turn presents the inspected tool; phase \(phase.rawValue); tools: " + names.joined(separator: ", "))
                    lines.append("Continue the whole user goal from verified results. This transition has made no map change.")
                }
            }
        }
        return lines.joined(separator: "\n")
            }()
    }
}

/// Chooses the phase the next turn presents.
public struct SwitchPhaseTool: Tool, Sendable {
    public let name = ControlToolName.switchPhase
    public let parameters: GenerationSchema
    public let description = """
        Switch to another set of tools from the next turn: document_data (layers, data, view, projection), \
        style_labels (styles, labels), terrain, output (render, export, jobs) or control (tools, models, app). \
        Before the first effect, submit a structured goal_plan for every requested part. A plan never grants permission.
        """

    @Generable
    public struct Arguments {
        @Guide(description: "document_data, style_labels, terrain, output or control",
               .anyOf(ToolPhase.allCases.map(\.rawValue)))
        public var phase: String
        @Guide(description: "What the next turn needs these tools for")
        public var reason: String
        @Guide(description: "Optional structured version-1 goal plan; submit before effects, immutable after admission. Inspections may read unknown facts without expected checks; project edits require fresh final verification. At most 8 steps, 8 checks, 12 KiB.")
        public var goal_plan: GoalPlanInput?
    }

    let ranking: PhaseRanking
    let state: ControlState
    let turn: TurnContext

    init(ranking: PhaseRanking, state: ControlState, turn: TurnContext) throws {
        self.ranking = ranking; self.state = state; self.turn = turn
        parameters = try GoalControlSchema.includingLiteralNull(in: Arguments.generationSchema)
    }

    public func call(arguments: Arguments) async throws -> String {
        switchPhase(to: arguments.phase, reason: arguments.reason, goalPlanJSON: arguments.goal_plan?.generatedContent.jsonString, includeKey: true)
    }

    public func switchPhase(to raw: String, reason: String, goalPlanJSON: String? = nil, includeKey: Bool = false) -> String {
        let key = turn.nextKey(operationID: name)
        return (includeKey ? "operation_key: \(key)\n" : "") + { () -> String in
        guard let phase = ToolPhase(rawValue: raw.trimmingCharacters(in: .whitespaces).lowercased()) else {
            return "Unknown phase \(raw). Phases: \(ToolPhase.allCases.map(\.rawValue).joined(separator: ", "))."
        }
        // Ranked once: the answer and the next turn's tools come from the same request
        // (`ToolBridge.generationTools(for:)`, #564).
        let request = RoutingRequest(text: reason)
        let names = ControlToolName.all + ranking.domainTools(for: phase, request: request).map(\.name)
        state.record(PhaseSwitch(phase: phase, reason: reason, request: request, toolNames: names))
        if let goalPlanJSON { state.proposePlan(goalPlanJSON) }
        return "phase \(phase.rawValue) is active from the next turn; tools: " + names.joined(separator: ", ")
            + (goalPlanJSON == nil ? "" : "\nThe model-authored goal plan is submitted for runner validation; it is not yet admitted or permission.")
            }()
    }
}

/// Records a question for the user; the run loop (#329) asks it.
public struct AskUserTool: Tool, Sendable {
    public let name = ControlToolName.askUser
    public let description = "Ask the user one question when the request is ambiguous or a value is missing (which layer, which colour). End the turn after asking."

    @Generable
    public struct Arguments {
        @Guide(description: "The question, in the user's language")
        public var question: String
        @Guide(description: "The argument the answer fills, e.g. layer_id")
        public var field: String?
        @Guide(description: "Choices to offer, if there are a few")
        public var options: [String]?
    }

    let state: ControlState
    let turn: TurnContext

    public func call(arguments: Arguments) async throws -> String {
        ask(PendingQuestion(question: arguments.question, field: arguments.field, options: arguments.options ?? []), includeKey: true)
    }

    public func ask(_ question: PendingQuestion, includeKey: Bool = false) -> String {
        let key = turn.nextKey(operationID: name)
        return (includeKey ? "operation_key: \(key)\n" : "") + { () -> String in
        state.record(question)
        return "The user will be asked: \(question.question) End this turn now and wait for the answer."
            }()
    }
}

/// Ends the run with a summary.
public struct FinishTool: Tool, Sendable {
    public let name = ControlToolName.finish
    public let description = "End the request: done requires witnesses for every admitted goal-plan step, blocked names missing/unavailable work, refused explains refusal. Summarise only actual outcomes. Answers remain model-authored; a read cannot witness an edit."

    @Generable
    public struct Arguments {
        @Guide(description: "What was done, or why not")
        public var summary: String
        @Guide(description: "done, blocked or refused", .anyOf(CompletionKind.allCases.map(\.rawValue)))
        public var outcome: String
        @Guide(description: "For done: structured witnesses using actual current-run keys. Answer steps omit operation_key. Final verification follows its effect and is current; inspection can precede plan admission within this actual user goal.", .maximumCount(8))
        public var witnesses: [GoalWitnessInput]?
    }

    let state: ControlState
    let turn: TurnContext

    public func call(arguments: Arguments) async throws -> String {
        let witnessesJSON = try arguments.witnesses.map { values in
            try JSONValue.array(values.map { try JSONValue.parse($0.generatedContent.jsonString) }).jsonText
        }
        return finish(summary: arguments.summary, outcome: arguments.outcome, witnessesJSON: witnessesJSON, includeKey: true)
    }

    public func finish(summary: String, outcome raw: String, witnessesJSON: String? = nil, includeKey: Bool = false) -> String {
        let key = turn.nextKey(operationID: name)
        return (includeKey ? "operation_key: \(key)\n" : "") + { () -> String in
        guard let kind = CompletionKind(rawValue: raw.trimmingCharacters(in: .whitespaces).lowercased()) else {
            return "Unknown outcome \(raw). Use done, blocked or refused."
        }
        state.record(Completion(summary: summary, outcome: kind, witnessesJSON: witnessesJSON))
        return "Recorded: \(kind.rawValue)."
            }()
    }
}
