// Better Cartography — proprietary, see app/LICENSE.
import CryptoKit
import Foundation
import FoundationModels

// The records of the local conversation store (#324). Every type is Sendable and
// Codable; JSON uses snake_case keys, sorted, with ISO 8601 dates
// (`ConversationCoding`). Hidden reasoning is never one of them.

/// One tool call of one run: the provenance key every effect, approval and job of
/// that call shares. `description` ("op:<run uuid>:<index>") is the string #43 passes
/// as `InvokeRequest.idempotency_key` and #497 uses as a job's idempotency key.
public struct OperationKey: Hashable, Codable, Sendable, CustomStringConvertible {
    public let runID: UUID
    /// 1-based ordinal of the tool call within the run.
    public let index: Int

    public init(runID: UUID, index: Int) {
        self.runID = runID
        self.index = index
    }

    public var description: String { "op:\(runID.uuidString.lowercased()):\(index)" }

    /// Parses `description`.
    public init?(string: String) {
        let parts = string.split(separator: ":")
        guard parts.count == 3, parts[0] == "op", let run = UUID(uuidString: String(parts[1])),
              let index = Int(parts[2]), index >= 1 else { return nil }
        self.init(runID: run, index: index)
    }
}

public enum EffectStatus: String, Codable, Sendable { case prepared, committed, failed, unknown }
public enum RunState: String, Codable, Sendable { case running, completed, failed, cancelled, interrupted }
public enum ApprovalState: String, Codable, Sendable { case pending, granted, denied, expired }

/// What an event records. The raw values are the stored and exported spellings.
public enum EventKind: String, Codable, Sendable, CaseIterable {
    case userPrompt = "user.prompt", agentRationale = "agent.rationale", agentResponse = "agent.response",
         toolCall = "tool.call", toolResult = "tool.result",
         effectPrepared = "effect.prepared", effectCommitted = "effect.committed", effectFailed = "effect.failed",
         effectUnknown = "effect.unknown",
         approvalRequested = "approval.requested", approvalGranted = "approval.granted",
         approvalDenied = "approval.denied", approvalExpired = "approval.expired",
         constraintSet = "constraint.set", constraintRetired = "constraint.retired", goalSet = "goal.set",
         questionOpened = "question.opened", questionAnswered = "question.answered",
         questionDismissed = "question.dismissed",
         runStarted = "run.started", runEnded = "run.ended", runInterrupted = "run.interrupted",
         modelSwitched = "model.switched", contextCompacted = "context.compacted",
         attachmentAdded = "attachment.added", attachmentEvicted = "attachment.evicted",
         historyImported = "history.imported", retentionPruned = "retention.pruned", sessionOpened = "session.opened"

    /// Kinds whose `text` is user-visible conversation content (never in diagnostics).
    var carriesContent: Bool {
        switch self {
        case .userPrompt, .agentRationale, .agentResponse, .constraintSet, .goalSet, .questionOpened,
             .questionAnswered: true
        default: false
        }
    }
}

/// JSON kept with a hard size bound. Tool arguments are bounded at 8 KiB and tool
/// results at 16 KiB; beyond that only a UTF-8-safe prefix is kept (then `json` is not
/// valid JSON and `truncated` is true). `bytes` and `sha256` describe the original, so
/// an audit can still bind to it without storing an entire dataset.
public struct BoundedJSON: Codable, Sendable, Equatable {
    public var json: String
    public var truncated: Bool
    public var bytes: Int
    public var sha256: String

    public static let argumentLimit = 8 * 1024
    public static let resultLimit = 16 * 1024

    public init(json: String, truncated: Bool, bytes: Int, sha256: String) {
        self.json = json
        self.truncated = truncated
        self.bytes = bytes
        self.sha256 = sha256
    }

    public static func bounded(_ value: Data, limit: Int) -> BoundedJSON {
        let digest = Self.sha256(value)
        guard value.count > limit else {
            return BoundedJSON(json: String(decoding: value, as: UTF8.self), truncated: false,
                               bytes: value.count, sha256: digest)
        }
        return BoundedJSON(json: utf8Prefix(value, limit: limit), truncated: true, bytes: value.count, sha256: digest)
    }

    public static func bounded(_ json: String, limit: Int) -> BoundedJSON { bounded(Data(json.utf8), limit: limit) }

    static func sha256(_ data: Data) -> String {
        SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
    }

    /// The longest prefix of at most `limit` bytes that ends on a character boundary.
    static func utf8Prefix(_ data: Data, limit: Int) -> String {
        var end = min(limit, data.count)
        // Back off continuation bytes (10xxxxxx) so a scalar is never split.
        while end > 0, end < data.count, data[data.startIndex + end] & 0xC0 == 0x80 { end -= 1 }
        return String(decoding: data.prefix(end), as: UTF8.self)
    }
}

/// One entry of a conversation's append-only log.
public struct ConversationEvent: Codable, Sendable, Identifiable, Equatable {
    /// `events.seq`, monotonic per store; assigned by the store.
    public var id: Int64
    public var conversationID: UUID
    public var runID: UUID?
    /// Assigned by the store.
    public var at: Date
    public var kind: EventKind
    public var operationKey: OperationKey?
    /// Manifest id, e.g. "layer.opacity.set".
    public var capabilityID: String?
    /// Engine revision the event refers to.
    public var revision: UInt64?
    /// User-visible text: prompt, rationale, response, question, constraint.
    public var text: String?
    /// Tool arguments/results/outcome JSON; never reasoning.
    public var payload: BoundedJSON?
    public var model: ModelIdentity?
    public var attachmentID: UUID?

    /// Events about the store itself (session.opened, history.imported,
    /// retention.pruned) belong to no conversation: they carry this id.
    public static let storeScope = UUID(uuid: (0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0))

    public init(id: Int64 = 0, conversationID: UUID, runID: UUID? = nil, at: Date = Date(), kind: EventKind,
                operationKey: OperationKey? = nil, capabilityID: String? = nil, revision: UInt64? = nil,
                text: String? = nil, payload: BoundedJSON? = nil, model: ModelIdentity? = nil,
                attachmentID: UUID? = nil) {
        self.id = id
        self.conversationID = conversationID
        self.runID = runID
        self.at = at
        self.kind = kind
        self.operationKey = operationKey
        self.capabilityID = capabilityID
        self.revision = revision
        self.text = text
        self.payload = payload
        self.model = model
        self.attachmentID = attachmentID
    }
}

/// The state of one operation's external effect.
public struct EffectRecord: Codable, Sendable, Equatable {
    public var key: OperationKey
    public var runID: UUID
    public var capabilityID: String
    public var status: EffectStatus
    public var jobID: String?
    public var revisionBefore: UInt64?
    public var revisionAfter: UInt64?
    public var changeLabel: String?
    /// `EffectFlag` values: "abandoned", "notInDocument", "requiresInspection", "imported",
    /// "inDocument".
    public var flags: Set<String>
    public var updatedAt: Date
    /// The document session (`sessions.id`) that committed it; nil when it was
    /// committed through a handle that recorded no session.
    public var sessionID: UUID? = nil
}

/// Flags reconciliation sets on an effect.
public enum EffectFlag {
    /// Prepared, never started, and the process ended: it is never retried.
    public static let abandoned = "abandoned"
    /// Committed, but no save recorded by the session that committed it includes
    /// it: that session ended without saving it (or its save was never recorded).
    /// Set together with `unknown` status and `requiresInspection`.
    public static let notInDocument = "notInDocument"
    /// Committed and proven to be in the document: the session that committed it
    /// recorded a save that includes it, and every recorded save since leads to
    /// the revision the document was reopened at.
    public static let inDocument = "inDocument"
    /// The outcome is unknown: someone must look before anything is redone.
    public static let requiresInspection = "requiresInspection"
    /// Copied from the original map by `importHistory`: its revisions and jobs belong
    /// to the original's timeline, so this store's reconciliation leaves it alone.
    public static let imported = "imported"
}

public struct ApprovalRecord: Codable, Sendable, Equatable {
    public var id: UUID
    public var runID: UUID
    public var key: OperationKey
    public var capabilityID: String
    /// ADR 0012 effect class.
    public var effect: String
    /// sha256(operation id, canonical args, target ids, expected revision).
    public var bindingSHA256: String
    public var state: ApprovalState
    public var createdAt: Date
    public var resolvedAt: Date?
    public var expiryReason: String?

    public init(id: UUID = UUID(), runID: UUID, key: OperationKey, capabilityID: String, effect: String,
                bindingSHA256: String, state: ApprovalState = .pending, createdAt: Date = Date(),
                resolvedAt: Date? = nil, expiryReason: String? = nil) {
        self.id = id
        self.runID = runID
        self.key = key
        self.capabilityID = capabilityID
        self.effect = effect
        self.bindingSHA256 = bindingSHA256
        self.state = state
        self.createdAt = createdAt
        self.resolvedAt = resolvedAt
        self.expiryReason = expiryReason
    }

    /// The binding hash: sha256 over the operation id, the canonical (sorted-key)
    /// arguments, the sorted target ids and the expected revision, newline-separated.
    public static func binding(operationID: String, canonicalArguments: String, targetIDs: [String],
                               expectedRevision: UInt64?) -> String {
        let text = [operationID, canonicalArguments, targetIDs.sorted().joined(separator: ","),
                    expectedRevision.map(String.init) ?? "-"].joined(separator: "\n")
        return BoundedJSON.sha256(Data(text.utf8))
    }
}

public struct ConstraintRecord: Codable, Sendable, Equatable {
    public var id: UUID
    public var conversationID: UUID
    public var text: String
    public var active: Bool
    public var sourceEventID: Int64
    public var retiredByEventID: Int64?
}

public struct QuestionRecord: Codable, Sendable, Equatable {
    public var id: UUID
    public var conversationID: UUID
    public var text: String
    /// open | answered | dismissed
    public var state: String
    public var sourceEventID: Int64
    public var answerEventID: Int64?
}

public struct AttachmentRecord: Codable, Sendable, Equatable {
    public var id: UUID
    public var eventID: Int64
    /// thumbnail | result
    public var kind: String
    public var mime: String
    public var bytes: Int
    public var revision: UInt64?
    public var evicted: Bool
}

public struct RunRecord: Codable, Sendable {
    public var id: UUID
    public var conversationID: UUID
    public var state: RunState
    public var startedAt: Date
    public var endedAt: Date?
    public var model: ModelIdentity
    public var goal: String?
    public var baseRevision: UInt64
    public var finalRevision: UInt64?
    /// FoundationModels' transcript with reasoning entries removed and images replaced
    /// by placeholders (thumbnails are attachments, with their own bounds).
    public var transcript: Transcript?
}

public struct ConversationSummary: Codable, Sendable, Identifiable, Equatable {
    public var id: UUID
    public var title: String
    public var createdAt: Date
    public var updatedAt: Date
    public var runCount: Int
    public var eventCount: Int
    /// Approximate bytes of this conversation's rows (text, payloads, attachments).
    public var bytes: Int64
    public var currentGoal: String?
    public var openQuestions: Int
    public var activeConstraints: Int
}

public enum ConversationStoreError: Error, Sendable, Equatable {
    /// The file was written by a newer schema; it is left untouched.
    case incompatibleSchema(found: Int, expected: Int)
    /// Not a database, failed its integrity check, or another document's file.
    case corrupt(path: String)
    case io(code: Int32, operation: String)
    case notFound(String)
    /// A value is larger than the bound it must fit (bytes).
    case overBudget(limit: Int)
    /// A live run, pending approval or unsettled effect still needs this history.
    case protectedHistory
    /// Unreadable history cannot prove that all bound facts were revoked.
    case protectedStateUnknown
    /// Exact durable facts would retain credentials; neither store nor alter them.
    case credentialFactPersistenceRefused
    case protectedExportDestination
    case publicationRefused
}

extension ConversationStoreError: LocalizedError {
    public var errorDescription: String? {
        switch self {
        case .incompatibleSchema(let found, let expected):
            "The conversation history was written by a newer version of Better Cartography (schema \(found), this version reads \(expected))."
        case .corrupt:
            "The conversation history file is damaged."
        case .io(let code, let operation):
            "The conversation history couldn’t be read or written (\(operation), SQLite code \(code))."
        case .notFound(let what):
            "\(what) was not found in the conversation history."
        case .overBudget(let limit):
            "The item is larger than the \(limit)-byte limit of the conversation history."
        case .protectedHistory:
            "This history has an active constraint, active or pending run, approval or unsettled effect. Revoke its constraints and finish or inspect its work before removing its evidence."
        case .protectedStateUnknown:
            "This history cannot be cleared because its active constraint state is unreadable. Its files remain intact for recovery; absence of readable facts does not mean those facts were revoked."
        case .credentialFactPersistenceRefused:
            "The actual constraint completed, but its exact durable facts contain credentials and were not stored. The active in-memory constraint is unchanged; inspect and revise it before continuing."
        case .protectedExportDestination:
            "Choose an export destination outside the private conversation history directory."
        case .publicationRefused:
            "The history operation was stopped or its document changed before publication."
        }
    }
}

/// What reopening a store found and changed. Nothing in it was re-executed.
public struct ReconciliationReport: Codable, Sendable, Equatable {
    public var interruptedRuns: [UUID] = []
    public var expiredApprovals: [UUID] = []
    public var committed: [OperationKey] = []
    public var failed: [OperationKey] = []
    public var unknown: [OperationKey] = []
    public var abandoned: [OperationKey] = []
    public var notInDocument: [OperationKey] = []
    /// Committed effects proven to be in the reopened document.
    public var inDocument: [OperationKey] = []

    public init() {}

    public var isEmpty: Bool { self == ReconciliationReport() }
}

/// The JSON conventions of every stored and exported record.
enum ConversationCoding {
    static func encoder(pretty: Bool = false) -> JSONEncoder {
        let encoder = JSONEncoder()
        encoder.keyEncodingStrategy = .convertToSnakeCase
        encoder.outputFormatting = pretty ? [.sortedKeys, .prettyPrinted, .withoutEscapingSlashes]
            : [.sortedKeys, .withoutEscapingSlashes]
        encoder.dateEncodingStrategy = .iso8601
        return encoder
    }

    static func decoder() -> JSONDecoder {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        decoder.dateDecodingStrategy = .iso8601
        return decoder
    }

    static func string<T: Encodable>(_ value: T) -> String? {
        (try? encoder().encode(value)).map { String(decoding: $0, as: UTF8.self) }
    }

    static func decode<T: Decodable>(_ type: T.Type, _ json: String?) -> T? {
        guard let json else { return nil }
        return try? decoder().decode(type, from: Data(json.utf8))
    }
}
