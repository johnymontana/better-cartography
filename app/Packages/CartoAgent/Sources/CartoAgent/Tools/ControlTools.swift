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
    public let description = "List capability names, summaries, availability and effects. Filter by domain/state/words; inspect describes arguments."

    @Generable
    public struct Arguments {
        @Guide(description: "Domain, e.g. layer/style/terrain; omit=all")
        public var domain: String?
        @Guide(description: "implemented/pending-adapter/host-only/unavailable; omit=all")
        public var state: String?
        @Guide(description: "Name/summary words; omit=all")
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
    public let description = "Describe a tool's schema; reads registry metadata, never map facts."

    @Generable
    public struct Arguments {
        @Guide(description: "Exact tool name, e.g. layer_tree_list")
        public var tool_name: String
    }

    let invoker: any CapabilityInvoker
    let manifest: CapabilityManifest
    let turn: TurnContext
    private let ranking: PhaseRanking?
    private let controls: ControlState?
    private let domainWindow: DomainToolWindow
    private let eligibility: DomainToolEligibility

    init(invoker: any CapabilityInvoker, manifest: CapabilityManifest, turn: TurnContext,
         ranking: PhaseRanking? = nil, controls: ControlState? = nil, domainWindow: DomainToolWindow = .two) {
        self.invoker = invoker
        self.manifest = manifest
        self.turn = turn
        self.ranking = ranking
        self.controls = controls
        self.domainWindow = domainWindow
        self.eligibility = .inspections
    }

    private init(_ original: Self, presentation: GoalPlanPresentation) {
        invoker = original.invoker; manifest = original.manifest; turn = original.turn
        ranking = original.ranking; controls = original.controls; domainWindow = original.domainWindow
        eligibility = presentation.domainEligibility
    }

    func presenting(_ presentation: GoalPlanPresentation) -> Self { Self(self, presentation: presentation) }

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
            id == "capability.registry.describe"
                ? "SCHEMA ONLY: registry metadata read; no map facts read."
                : "SCHEMA ONLY: described tool NOT invoked; no map facts read.",
            "tool: \(row.toolName)",
            "operation: \(row.id)",
            "kind: \(row.kind)",
            "effect: \(row.effect)",
            "availability: \(row.availabilityText)",
            "prerequisites: \(row.prerequisites.isEmpty ? "none" : row.prerequisites.joined(separator: ", "))",
            "undoable: \(row.undoable)",
        ]
        if row.arguments.isEmpty {
            lines.append("arguments: {}")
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
            if !eligibility.includes(row), row.isImplemented || row.availability.state == "host-only" {
                lines.append("Runner prerequisite: submit the complete goal_plan through switch_phase before effects become callable. This schema inspection does not admit a plan or change the tool window.")
            } else if row.isImplemented || row.availability.state == "host-only", !active.names.contains(row.toolName), let ranking, let controls {
                // An inspected row must be reachable, including one crowded out of
                // its own phase's five domain slots. Carry the original goal and
                // pin the exact inspected operation; do not treat discovery as an
                // invocation or infer permission from a natural-language phase hint.
                let phase = ranking.candidates(for: active.phase).contains(where: { $0.id == row.id })
                    ? active.phase : ToolPhase.phase(forDomain: row.domain)
                var request = active.request
                request.requestedOperationIDs = [row.id]
                let names = ControlToolName.all + ranking.domainTools(for: phase, request: request,
                    limit: domainWindow.rawValue, eligibility: eligibility).map(\.name)
                if names.contains(row.toolName) {
                    controls.record(PhaseSwitch(phase: phase, reason: "Present the inspected tool \(row.toolName)",
                                                request: request, toolNames: names))
                    lines.append("Next turn presents the inspected tool; phase \(phase.rawValue); tools: " + names.joined(separator: ", "))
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
    private let fullParameters: GenerationSchema
    private let presentation: GoalPlanPresentation
    public let description = """
        Change windows for missing tools. Observations need current reads, not a plan. Submit goal_plan before effects; it freezes, never grants permission.
        """

    @Generable
    public struct Input {
        @Guide(description: "Next tool phase",
               .anyOf(ToolPhase.allCases.map(\.rawValue)))
        public var phase: String
        @Guide(description: "Needed tools/work")
        public var reason: String
        @Guide(description: "Complete plan before effects; immutable on admission; <=8 steps/checks,12KiB")
        public var goal_plan: GoalPlanInput?
    }

    @Generable
    struct PhaseInput {
        @Guide(description: "Next tool phase", .anyOf(ToolPhase.allCases.map(\.rawValue)))
        var phase: String
        @Guide(description: "Needed tools/work")
        var reason: String
    }

    /// Preserve actual property presence independently of the presented schema.
    /// @Generable may ignore unknown fields, so the frozen control must not infer
    /// absence merely because phase-only decoding omitted goal_plan.
    public struct Arguments: Generable {
        public let phase: String
        public let reason: String
        let rawPlan: GeneratedContent?
        private let original: GeneratedContent
        public static var generationSchema: GenerationSchema { Input.generationSchema }
        public init(_ content: GeneratedContent) throws {
            phase = try content.value(String.self, forProperty: "phase")
            reason = try content.value(String.self, forProperty: "reason")
            if case .structure(let properties, _) = content.kind { rawPlan = properties["goal_plan"] }
            else { rawPlan = nil }
            original = content
        }
        public var generatedContent: GeneratedContent { original }
    }

    let ranking: PhaseRanking
    let state: ControlState
    let turn: TurnContext
    private let domainWindow: DomainToolWindow

    init(ranking: PhaseRanking, state: ControlState, turn: TurnContext, domainWindow: DomainToolWindow = .two) throws {
        self.ranking = ranking; self.state = state; self.turn = turn
        self.domainWindow = domainWindow
        let full = try GoalControlSchema.includingLiteralNull(in: Arguments.generationSchema)
        fullParameters = full; parameters = full; presentation = .needsPlan
    }

    private init(_ original: Self, presentation: GoalPlanPresentation) {
        ranking = original.ranking; state = original.state; turn = original.turn
        domainWindow = original.domainWindow
        fullParameters = original.fullParameters
        self.presentation = presentation
        parameters = presentation == .needsPlan ? fullParameters : PhaseInput.generationSchema
    }

    func presenting(_ presentation: GoalPlanPresentation) -> Self { Self(self, presentation: presentation) }

    public func call(arguments: Arguments) async throws -> String {
        if presentation != .needsPlan, arguments.rawPlan != nil {
            // Even explicit null or an invalid object is still supplied. Do not
            // decode/ignore it under the smaller schema or alter the frozen plan.
            return switchPhase(to: arguments.phase, reason: arguments.reason, goalPlanJSON: "supplied", includeKey: true)
        }
        let plan = try arguments.rawPlan.flatMap { raw -> String? in
            // Before admission, retain the old optional transport behavior:
            // explicit null is no plan. The frozen presence guard above must
            // run first, even for null, and no other literal is coerced.
            if case .null = raw.kind { return nil }
            _ = try GoalPlanInput(raw)
            return raw.jsonString
        }
        return switchPhase(to: arguments.phase, reason: arguments.reason, goalPlanJSON: plan, includeKey: true)
    }

    public func switchPhase(to raw: String, reason: String, goalPlanJSON: String? = nil, includeKey: Bool = false) -> String {
        let key = turn.nextKey(operationID: name)
        return (includeKey ? "operation_key: \(key)\n" : "") + { () -> String in
        if presentation != .needsPlan, goalPlanJSON != nil {
            return "outcome: validation_error\n" + JSONValue.object(["code": .string("goal_plan.frozen"),
                "message": .string("This goal's admitted plan is immutable. switch_phase now accepts only phase and reason. No plan or phase was changed.")]).jsonText
        }
        guard let phase = ToolPhase(rawValue: raw.trimmingCharacters(in: .whitespaces).lowercased()) else {
            return "Unknown phase \(raw). Phases: \(ToolPhase.allCases.map(\.rawValue).joined(separator: ", "))."
        }
        let named = ranking.explicitlyNamedOperationIDs(for: phase, text: reason)
        let eligibility = presentation.domainEligibility
        let needsPlan = named.contains { id in
            ranking.catalog.manifest.row(id: id).map { !eligibility.includes($0) } ?? false
        }
        let prerequisite = needsPlan ? "\nEffects become callable only after the complete goal_plan is admitted through switch_phase." : ""
        if goalPlanJSON == nil, let active = state.activeTools, active.phase == phase {
            let missing = named.contains { id in
                guard let row = ranking.catalog.manifest.row(id: id), eligibility.includes(row) else { return false }
                return !active.names.contains(row.toolName)
            }
            if !missing {
                return "Already active; no transition was made. Current tools: " + active.names.sorted().joined(separator: ", ") + prerequisite
            }
        }
        // Ranked once: the answer and the next turn's tools come from the same request
        // (`ToolBridge.generationTools(for:)`, #564).
        let request = RoutingRequest(text: reason)
        // A submitted plan does not alter this SDK window. These next-window
        // names are conditional: classifyAfterTurn must first admit the plan.
        let nextEligibility: DomainToolEligibility = goalPlanJSON == nil ? eligibility : .all
        let names = ControlToolName.all + ranking.domainTools(for: phase, request: request,
            limit: domainWindow.rawValue, eligibility: nextEligibility).map(\.name)
        state.record(PhaseSwitch(phase: phase, reason: reason, request: request, toolNames: names))
        if let goalPlanJSON { state.proposePlan(goalPlanJSON) }
        if goalPlanJSON != nil {
            return "The model-authored goal plan is submitted for runner validation; it is not yet admitted or permission. If admitted, the next turn uses phase \(phase.rawValue); tools: " + names.joined(separator: ", ")
        }
        return (needsPlan ? "Effects become callable only after the complete goal_plan is admitted through switch_phase.\n" : "")
            + "phase \(phase.rawValue) is active from the next turn; tools: " + names.joined(separator: ", ")
            }()
    }
}

/// Records a question for the user; the run loop (#329) asks it.
public struct AskUserTool: Tool, Sendable {
    public let name = ControlToolName.askUser
    public let description = "Ask for an actual missing/ambiguous fact; inspect available facts first. End and wait."

    @Generable
    public struct Arguments {
        @Guide(description: "Question in user's language")
        public var question: String
        @Guide(description: "Missing argument, if any")
        public var field: String?
        @Guide(description: "Choices, if useful")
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
    public let description = "End with actual outcomes. After current reads, observations need no plan or witnesses. Planned done needs every step's witness. blocked/refused names unfinished work. A read cannot prove an edit."

    @Generable
    public struct Arguments {
        @Guide(description: "What was done, or why not")
        public var summary: String
        @Guide(description: "done, blocked or refused", .anyOf(CompletionKind.allCases.map(\.rawValue)))
        public var outcome: String
        @Guide(description: "Planned work only: every step with current-run keys; answer omits key", .maximumCount(8))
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
