// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// One problem with a call's arguments, as `carto-session::invoke::ValidationProblem`
/// reports it: a JSON pointer, a stable code and jsonschema's message.
public struct ValidationProblem: Decodable, Sendable, Equatable {
    public let path: String
    /// `unknown_field`, `missing_required`, `type`, `range`, `enum`, `format`, `nonfinite`,
    /// `invalid_json`, `unknown_operation`, `missing_target`, `not_dispatchable`, `engine`,
    /// or `unavailable` for a well-formed value that asks for what is not implemented yet
    /// (a stroke aligned inside or outside, #894), its message naming the owning issue. That is a problem
    /// code, not the `unavailable` outcome. `linked` (#853) refuses removing a map frame a
    /// scale bar is still linked to; its message names the bars and the choices (`linked`:
    /// `"remove"` or `{"retarget": "<frame id>"}`).
    public let code: String
    public let message: String

    public init(path: String, code: String, message: String) {
        self.path = path
        self.code = code
        self.message = message
    }
}

/// How an `invoke` ended (ADR 0012 "Structured outcome enum"), decoded from the JSON the
/// engine tags by `outcome`. Extra keys are ignored, so fields later issues add to a
/// variant (#322's approval parameters) never break decoding.
public enum Outcome: Decodable, Sendable, Equatable {
    case success(revision: UInt64, result: JSONValue, summary: String)
    case unchanged(revision: UInt64)
    case validationError([ValidationProblem])
    case staleRevision(expected: UInt64, actual: UInt64)
    case denied(reasonCode: String, scope: String, diagnostic: String? = nil)
    case needsInput(field: String, question: String)
    case needsApproval(approvalID: String, effect: String, scope: String)
    case unavailable(state: String, owner: String?, milestone: String?)
    case cancelled(jobID: String?)
    case jobStarted(jobID: String, kind: String)
    case jobProgress(jobID: String, stage: String, done: UInt64, total: UInt64?)
    case failed(message: String)

    enum CodingKeys: String, CodingKey {
        case outcome, revision, result, summary, errors, expected, actual, field, question, effect, scope, state,
             owner, milestone, kind, stage, done, total, message, diagnostic
        case reasonCode = "reason_code", approvalID = "approval_id", jobID = "job_id"
    }

    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let tag = try c.decode(String.self, forKey: .outcome)
        switch tag {
        case "success":
            self = .success(revision: try c.decode(UInt64.self, forKey: .revision),
                            result: try c.decodeIfPresent(JSONValue.self, forKey: .result) ?? .null,
                            summary: try c.decodeIfPresent(String.self, forKey: .summary) ?? "")
        case "unchanged":
            self = .unchanged(revision: try c.decode(UInt64.self, forKey: .revision))
        case "validation_error":
            self = .validationError(try c.decodeIfPresent([ValidationProblem].self, forKey: .errors) ?? [])
        case "stale_revision":
            self = .staleRevision(expected: try c.decode(UInt64.self, forKey: .expected),
                                  actual: try c.decode(UInt64.self, forKey: .actual))
        case "denied":
            self = .denied(reasonCode: try c.decode(String.self, forKey: .reasonCode),
                           scope: try c.decodeIfPresent(String.self, forKey: .scope) ?? "",
                           diagnostic: try c.decodeIfPresent(String.self, forKey: .diagnostic))
        case "needs_input":
            self = .needsInput(field: try c.decode(String.self, forKey: .field),
                               question: try c.decode(String.self, forKey: .question))
        case "needs_approval":
            self = .needsApproval(approvalID: try c.decode(String.self, forKey: .approvalID),
                                  effect: try c.decodeIfPresent(String.self, forKey: .effect) ?? "",
                                  scope: try c.decodeIfPresent(String.self, forKey: .scope) ?? "")
        case "unavailable":
            self = .unavailable(state: try c.decode(String.self, forKey: .state),
                                owner: try c.decodeIfPresent(String.self, forKey: .owner),
                                milestone: try c.decodeIfPresent(String.self, forKey: .milestone))
        case "cancelled":
            self = .cancelled(jobID: try c.decodeIfPresent(String.self, forKey: .jobID))
        case "job_started":
            self = .jobStarted(jobID: try c.decode(String.self, forKey: .jobID),
                               kind: try c.decodeIfPresent(String.self, forKey: .kind) ?? "")
        case "job_progress":
            self = .jobProgress(jobID: try c.decode(String.self, forKey: .jobID),
                                stage: try c.decodeIfPresent(String.self, forKey: .stage) ?? "",
                                done: try c.decodeIfPresent(UInt64.self, forKey: .done) ?? 0,
                                total: try c.decodeIfPresent(UInt64.self, forKey: .total))
        case "failed":
            self = .failed(message: try c.decodeIfPresent(String.self, forKey: .message) ?? "")
        default:
            throw DecodingError.dataCorruptedError(forKey: .outcome, in: c,
                                                   debugDescription: "unknown outcome \(tag)")
        }
    }

    /// Decodes outcome JSON. Text that is not an outcome is a `failed` outcome naming
    /// why, so a model never sees a raw decoding error as success.
    public static func decode(_ json: String) -> Outcome {
        do {
            return try JSONDecoder().decode(Outcome.self, from: Data(json.utf8))
        } catch {
            return .failed(message: "the engine returned an outcome this runtime cannot read: \(error)")
        }
    }

    /// The engine's `outcome` tag.
    public var tag: String {
        switch self {
        case .success: "success"
        case .unchanged: "unchanged"
        case .validationError: "validation_error"
        case .staleRevision: "stale_revision"
        case .denied: "denied"
        case .needsInput: "needs_input"
        case .needsApproval: "needs_approval"
        case .unavailable: "unavailable"
        case .cancelled: "cancelled"
        case .jobStarted: "job_started"
        case .jobProgress: "job_progress"
        case .failed: "failed"
        }
    }

    /// The project revision the outcome reports, for `success` and `unchanged`.
    public var revision: UInt64? {
        switch self {
        case .success(let revision, _, _), .unchanged(let revision): revision
        default: nil
        }
    }

    /// The same wire vocabulary for bounded conversation evidence. This serializes
    /// already-verified answers; it does not determine or validate an engine outcome.
    public var jsonText: String {
        var value: [String: String] = ["outcome": JSONValue.string(tag).jsonText]
        func text(_ name: String, _ text: String?) { if let text { value[name] = JSONValue.string(text).jsonText } }
        // UInt64 revision and progress values must not round through Double.
        func number(_ name: String, _ number: UInt64?) { if let number { value[name] = String(number) } }
        switch self {
        case .success(let revision, let result, let summary):
            number("revision", revision); value["result"] = result.jsonText; text("summary", summary)
        case .unchanged(let revision): number("revision", revision)
        case .validationError(let problems):
            value["errors"] = JSONValue.array(problems.map { .object(["path": .string($0.path), "code": .string($0.code),
                                                                       "message": .string($0.message)]) }).jsonText
        case .staleRevision(let expected, let actual): number("expected", expected); number("actual", actual)
        case .denied(let reason, let scope, let diagnostic): text("reason_code", reason); text("scope", scope); if let diagnostic { text("diagnostic", diagnostic) }
        case .needsInput(let field, let question): text("field", field); text("question", question)
        case .needsApproval(let id, let effect, let scope): text("approval_id", id); text("effect", effect); text("scope", scope)
        case .unavailable(let state, let owner, let milestone):
            text("state", state); text("owner", owner); text("milestone", milestone)
        case .cancelled(let id): text("job_id", id)
        case .jobStarted(let id, let kind): text("job_id", id); text("kind", kind)
        case .jobProgress(let id, let stage, let done, let total):
            text("job_id", id); text("stage", stage); number("done", done); number("total", total)
        case .failed(let message): text("message", message)
        }
        return "{" + value.keys.sorted().map { JSONValue.string($0).jsonText + ":" + (value[$0] ?? "null") }
            .joined(separator: ",") + "}"
    }
}
