// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels

/// The target model's context window and the share kept free for its answer.
public struct ContextBudget: Sendable {
    public var contextTokens: Int
    public var reservedOutputTokens: Int

    public init(contextTokens: Int, reservedOutputTokens: Int) {
        self.contextTokens = contextTokens
        self.reservedOutputTokens = reservedOutputTokens
    }

    /// Tokens the handed-off transcript may use.
    public var promptTokens: Int { max(0, contextTokens - reservedOutputTokens) }
}

/// How many tokens a transcript takes, and how that was counted.
public struct TokenEstimate: Sendable, Equatable {
    public var tokens: Int
    public var method: Method

    public enum Method: String, Sendable {
        /// The target model's own tokenizer.
        case tokenizer
        /// The system provider's public complete-transcript counting API.
        case provider
        /// Public provider counts for transcript plus separate output schema;
        /// component framing is not a proven complete-input measurement.
        case providerComponents
        /// Installed MLX tokenizer/chat template through the pinned text/tool
        /// adapter. Conversion fidelity is tested separately; not a hardware gate.
        case modelTemplate
        /// Fragmented text-tokenizer counts with estimated framing/media, not a
        /// measured complete model input.
        case tokenizerEstimate
        /// Characters / 4 (the system model's tokenizer is not public).
        case approximate
    }

    public init(tokens: Int, method: Method) {
        self.tokens = tokens
        self.method = method
    }
}

/// A transcript prepared for another provider. Apply it by starting the target's
/// session with `transcript: plan.transcript` (a `GenerationRequest` with it).
public struct HandoffPlan: Sendable {
    public var transcript: Transcript
    /// Reasoning entries and compacted turns, in transcript order.
    public var droppedEntryIDs: [String]
    /// Image attachment segments replaced by a text placeholder.
    public var replacedAttachmentIDs: [String]
    public var estimate: TokenEstimate

    public init(transcript: Transcript, droppedEntryIDs: [String], replacedAttachmentIDs: [String], estimate: TokenEstimate) {
        self.transcript = transcript
        self.droppedEntryIDs = droppedEntryIDs
        self.replacedAttachmentIDs = replacedAttachmentIDs
        self.estimate = estimate
    }
}

/// Switching models at a quiescent boundary (#41): the conversation's canonical
/// record carries over, nothing is re-executed.
///
/// - Refuses while a generation is in flight (`.generationInFlight`): finish or
///   cancel first.
/// - Drops every reasoning entry (hidden chain of thought never crosses models).
/// - Keeps instructions, prompts, tool calls, tool outputs and responses verbatim,
///   so committed tool outcomes and their call ids survive and no tool runs again.
/// - Replaces image attachments with a text placeholder when the target lacks vision.
/// - Compacts by removing the oldest whole turns (a prompt up to the next prompt), so
///   a tool call is never separated from its output; instructions, the latest turn and
///   every turn holding a pinned entry are always kept. When even those exceed the
///   budget it throws `.contextExceeded`.
///
/// Constraints the user confirmed (a CRS, a scale, "keep the labels") are not
/// recognised here: this layer cannot tell a constraint from any other text. Keeping
/// them is the caller's job, in one of two ways: pass the ids of the entries that
/// state them as `pinnedEntryIDs`, so their turns are never compacted away; or carry
/// them forward from `HandoffPlan.droppedEntryIDs`, which lists exactly what left the
/// transcript (the conversation store and change-set records, #324 and #44, hold the
/// confirmed constraints and restate them in the new session's instructions).
public enum ConversationHandoff {
    /// Tokens counted for an image when the tokenizer cannot see it.
    static let imageTokens = 256

    /// - Parameter pinnedEntryIDs: entries whose turns compaction must keep (confirmed
    ///   constraints, for instance). Pinned instructions are always kept anyway; a
    ///   pinned reasoning entry is still dropped.
    public static func prepare(transcript: Transcript, from: any AgentModelProvider, to: any AgentModelProvider,
                               budget: ContextBudget, inFlight: GenerationHandle?,
                               pinnedEntryIDs: Set<String> = []) throws(ProviderError) -> HandoffPlan {
        if let inFlight, !inFlight.isFinished { throw .generationInFlight }
        let counter = (to as? any TokenCountingProvider)?.tokenCounter()
        return try prepare(transcript: transcript, targetName: to.identity.reference.repo,
                           targetHasVision: (to as? any DeclaresCapabilities)?.declared.vision ?? (to.role == .vision),
                           budget: budget, counter: counter, pinnedEntryIDs: pinnedEntryIDs)
    }

    /// The pure part, with the target's traits spelled out.
    static func prepare(transcript: Transcript, targetName: String, targetHasVision: Bool, budget: ContextBudget,
                        counter: (@Sendable (String) -> Int)?,
                        pinnedEntryIDs: Set<String> = []) throws(ProviderError) -> HandoffPlan {
        var dropped: [String] = []
        var replaced: [String] = []
        var entries: [Transcript.Entry] = []
        for entry in transcript {
            if case .reasoning = entry {
                dropped.append(entry.id)
                continue
            }
            entries.append(targetHasVision ? entry : withoutAttachments(entry, model: targetName, replaced: &replaced))
        }

        let count: (String) -> Int = counter ?? { ($0.count + 3) / 4 }
        let method: TokenEstimate.Method = counter == nil ? .approximate : .tokenizer
        func tokens(_ entries: [Transcript.Entry]) throws(ProviderError) -> Int {
            var total = 0
            for entry in entries { total += try estimate(entry, count: count) }
            return total
        }

        // Instructions lead; every later prompt starts a turn.
        let leading = entries.prefix { if case .instructions = $0 { true } else { false } }
        var turns: [[Transcript.Entry]] = []
        for entry in entries.dropFirst(leading.count) {
            if case .prompt = entry { turns.append([entry]) } else if turns.isEmpty { turns.append([entry]) } else { turns[turns.count - 1].append(entry) }
        }
        var total = try tokens(Array(leading))
        for turn in turns { total += try tokens(turn) }
        var kept = turns.map { _ in true }
        for index in turns.indices.dropLast() where total > budget.promptTokens {
            guard !turns[index].contains(where: { pinnedEntryIDs.contains($0.id) }) else { continue }
            kept[index] = false
            dropped += turns[index].map(\.id)
            total -= try tokens(turns[index])
        }
        guard total <= budget.promptTokens else { throw .contextExceeded }
        turns = turns.indices.filter { kept[$0] }.map { turns[$0] }

        let droppedSet = Set(dropped)
        let droppedIDs = transcript.map(\.id).filter { droppedSet.contains($0) }
        return HandoffPlan(transcript: Transcript(entries: Array(leading) + turns.flatMap { $0 }),
                           droppedEntryIDs: droppedIDs, replacedAttachmentIDs: replaced,
                           estimate: TokenEstimate(tokens: total, method: method))
    }

    /// The entry with each image attachment replaced by a placeholder text segment
    /// (same segment id).
    static func withoutAttachments(_ entry: Transcript.Entry, model: String, replaced: inout [String]) -> Transcript.Entry {
        func strip(_ segments: [Transcript.Segment]) -> [Transcript.Segment] {
            segments.map { segment in
                guard case .attachment(let attachment) = segment else { return segment }
                replaced.append(attachment.id)
                return .text(Transcript.TextSegment(id: attachment.id, content: "[image omitted: not supported by \(model)]"))
            }
        }
        switch entry {
        case .instructions(var value):
            value.segments = strip(value.segments)
            return .instructions(value)
        case .prompt(var value):
            value.segments = strip(value.segments)
            return .prompt(value)
        case .toolOutput(var value):
            value.segments = strip(value.segments)
            return .toolOutput(value)
        case .response(var value):
            value.segments = strip(value.segments)
            return .response(value)
        default:
            return entry
        }
    }

    /// Tokens of one entry: its text, tool names and arguments, structured content
    /// as JSON, and a fixed allowance per image.
    static func estimate(_ entry: Transcript.Entry, count: (String) -> Int) throws(ProviderError) -> Int {
        var tokens = 0
        for segment in entry.segments {
            switch segment {
            case .text(let text): tokens += count(text.content)
            case .structure(let structure): tokens += count(structure.content.jsonString)
            case .attachment: tokens += imageTokens
            @unknown default: break
            }
        }
        switch entry {
        case .instructions(let instructions):
            for tool in instructions.toolDefinitions {
                let schema: String
                do { schema = String(decoding: try JSONEncoder().encode(tool.parameters), as: UTF8.self) }
                catch { throw .generationFailed("The live tool schema could not be counted.") }
                tokens += count(tool.name + " " + tool.description + " " + schema)
            }
        case .toolCalls(let calls):
            for call in calls { tokens += count(call.toolName + " " + call.arguments.jsonString) }
        default:
            break
        }
        return tokens
    }

    /// Whether two transcripts carry the same conversation: `==`, or the same canonical
    /// JSON. `Transcript`'s `Codable` round trip gives generated content (tool-call
    /// arguments, structured responses) a fresh `GenerationID` (macOS 27.0 SDK), so a
    /// stored and reloaded transcript (#324) is equivalent but not `==`. Entry, call and
    /// segment ids, tool names, arguments and text must all match.
    public static func equivalent(_ lhs: Transcript, _ rhs: Transcript) -> Bool {
        if lhs == rhs { return true }
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        guard let left = try? encoder.encode(lhs), let right = try? encoder.encode(rhs) else { return false }
        return left == right
    }
}
