// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import CryptoKit

/// The presentation of a native result is a separate fact from its execution.
/// A refused presentation never replaces or downgrades the native outcome.
/// Whole values are admitted after fence escaping; no partial JSON is evidence.
public struct ResultDelivery: Sendable, Equatable {
    public enum Status: String, Sendable { case complete, refused, notApplicable = "not_applicable" }
    public static let resultLimit = 8192
    public let status: Status
    public let nativeBytes: Int
    public let presentedJSON: String?

    public init(outcome: Outcome) {
        if case .success(_, let result, _) = outcome { self.init(result: result) }
        else { self.init(result: .null) }
    }

    public init(result: JSONValue) {
        guard result != .null else {
            status = .notApplicable; nativeBytes = 0; presentedJSON = nil
            return
        }
        let json = result.jsonText
        nativeBytes = json.utf8.count
        // Defusing closing tags adds bytes, while remaining valid JSON with the
        // same decoded values. Count that exact representation against the cap.
        let escaped = Untrusted<String>.defuse(json)
        if escaped.utf8.count <= Self.resultLimit {
            status = .complete
            presentedJSON = escaped
        } else {
            status = .refused
            presentedJSON = JSONValue.object([
                "delivery": .string("refused"),
                "reason": .string("presentation_limit"),
                "native_result_bytes": .integer(Int64(nativeBytes)),
                "limit_bytes": .integer(Int64(Self.resultLimit)),
                "remedy": .string("Native execution succeeded, but its result was not delivered. For reads, request fewer rows, columns or objects. Do not repeat a completed action, answer from an omitted result or use it as a regeneration witness."),
            ]).jsonText
        }
    }

    /// Bounded presentation evidence; raw results stay in their original receipt.
    public var jsonValue: JSONValue {
        var fields = metadata.objectValue ?? [:]
        fields["presented_json"] = presentedJSON.map(JSONValue.string) ?? .null
        return .object(fields)
    }

    /// Conversation events retain a small complete receipt, even when quoting
    /// the admitted JSON again would exceed the separate event payload budget.
    public var metadata: JSONValue {
        .object([
            "status": .string(status.rawValue),
            "native_result_bytes": .integer(Int64(nativeBytes)),
            "limit_bytes": .integer(Int64(Self.resultLimit)),
            "presented_bytes": .integer(Int64(presentedJSON?.utf8.count ?? 0)),
            "presented_sha256": presentedJSON.map { .string(SHA256.hash(data: Data($0.utf8))
                .map { String(format: "%02x", $0) }.joined()) } ?? .null,
        ])
    }
}
