// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// Exact structured engine output with the actual result's durable provenance.
/// Nothing in this record is an approval, a live lease or fresh user authority.
public struct EngineConstraintFact: Codable, Sendable, Equatable {
    public var constraintID: String
    public var conversationID: UUID
    public var record: JSONValue
    public var operationKey: OperationKey
    public var resultEventID: Int64
    public var removed: Bool
    public var recordedAt: Date
}

struct ConstraintFactPreparation: Sendable {
    let records: [JSONValue]
    let retiredIDs: [String]
    var needsHostPublication: Bool { !records.isEmpty || !retiredIDs.isEmpty }
    func hostJSON(conversationID: UUID) -> String {
        JSONValue.object(["conversation_id": .string(conversationID.key),
                          "records": .array(records), "retired_ids": .array(retiredIDs.map(JSONValue.string))]).jsonText
    }
}

extension ConversationStore {
    /// Keep the exact typed fact and its actual result event in one transaction.
    /// A failed fact write leaves the existing prepared effect unresolved.
    func recordToolOutcome(_ event: ConversationEvent, argumentsJSON: String, outcome: Outcome)
        throws(ConversationStoreError) {
        try transaction { (db) throws(ConversationStoreError) in
            guard event.kind == .toolResult, let key = event.operationKey,
                  event.runID == key.runID, let operation = event.capabilityID else {
                throw .notFound("originating tool result")
            }
            try Self.requireConversation(event.conversationID, on: db)
            let resultEventID = try insert(event, on: db)
            try recordEngineConstraintResult(operationID: operation, argumentsJSON: argumentsJSON, outcome: outcome,
                key: key, conversationID: event.conversationID, resultEventID: resultEventID, on: db)
        }
    }

    /// Called only with an actual successful engine result, before the monitor
    /// reports that effect as durably recorded. Never reconstruct from prose.
    func recordEngineConstraintResult(operationID: String, argumentsJSON: String, outcome: Outcome,
                                      key: OperationKey, conversationID: UUID, resultEventID: Int64, on db: SQLiteConnection)
        throws(ConversationStoreError) {
        var operation = operationID, args = (try? JSONValue.parse(argumentsJSON)) ?? .null
        for _ in 0..<4 where operation == "capability.registry.run" {
            guard let nested = args["id"]?.stringValue else { return }
            operation = nested
            args = args["arguments"] ?? .object([:])
        }
        guard ["agent.constraint.add", "agent.constraint.set", "agent.constraint.remove"].contains(operation),
              case .success(_, let result, _) = outcome else { return }
            // An actual result must match the exact originating invocation,
            // including its original hash when stored arguments were redacted.
            guard let call = try db.query("""
                SELECT payload_json FROM events WHERE conversation_id = ? AND run_id = ? AND operation_key = ?
                AND capability_id = ? AND kind = 'tool.call' LIMIT 1
                """, [.text(conversationID.key), .text(key.runID.key), .text(key.description), .text(operationID)]).first,
                  let payload = ConversationCoding.decode(BoundedJSON.self, call.string("payload_json")),
                  payload.sha256 == BoundedJSON.sha256(Data(argumentsJSON.utf8)) else {
                throw .notFound("exact originating constraint invocation")
            }
            guard try Self.conversation(ofRun: key.runID, on: db) == conversationID,
                  try db.query("SELECT seq FROM events WHERE seq = ? AND run_id = ? AND kind = 'tool.result'",
                               [.integer(resultEventID), .text(key.runID.key)]).count == 1 else {
                throw .notFound("originating constraint result")
            }
            if operation == "agent.constraint.remove" {
                guard result == .bool(true), let id = args["id"]?.stringValue else {
                    throw .notFound("actual constraint removal result")
                }
                try db.run("""
                    UPDATE engine_constraint_facts SET active = 0, removed = 1, operation_key = ?, event_seq = ?, recorded_at = ?
                    WHERE document_id = ? AND constraint_id = ?
                    """, [.text(key.description), .integer(resultEventID), .date(clock()), .text(documentID), .text(id)])
                return
            }
            guard let id = result["id"]?.stringValue, !id.isEmpty,
                  result["scope"]?["document_id"] == .string(documentID),
                  let active = result["active"]?.boolValue,
                  result["provenance"]?.objectValue != nil,
                  result["lifetime"]?["kind"]?.stringValue != nil else {
                throw .notFound("complete document-bound engine constraint result")
            }
            // Altering a typed fact would misstate what the engine established;
            // retaining credentials would violate the history privacy contract.
            // Refuse this transaction and leave the actual in-memory fact intact.
            let exactRecord = result.jsonText
            guard DiagnosticsRedactor.redactCredentials(exactRecord) == exactRecord else {
                throw .credentialFactPersistenceRefused
            }
            // Keep every original field/value, including scope, region CRS,
            // lifetime and source event. Only explicit exports redact this JSON.
            try db.run("""
                INSERT INTO engine_constraint_facts (document_id, constraint_id, conversation_id, record_json, active, removed,
                    operation_key, event_seq, recorded_at) VALUES (?, ?, ?, ?, ?, 0, ?, ?, ?)
                ON CONFLICT(document_id, constraint_id) DO UPDATE SET conversation_id = excluded.conversation_id,
                    record_json = excluded.record_json, active = excluded.active, removed = 0,
                    operation_key = excluded.operation_key, event_seq = excluded.event_seq, recorded_at = excluded.recorded_at
                """, [.text(documentID), .text(id), .text(conversationID.key), .text(exactRecord), .integer(active ? 1 : 0),
                      .text(key.description), .integer(resultEventID), .date(clock())])
    }

    public func engineConstraintFacts() throws(ConversationStoreError) -> [EngineConstraintFact] {
        try withConnection { (db) throws(ConversationStoreError) in try engineConstraintFacts(on: db) }
    }

    private func engineConstraintFacts(on db: SQLiteConnection) throws(ConversationStoreError) -> [EngineConstraintFact] {
        try db.query("SELECT * FROM engine_constraint_facts ORDER BY recorded_at, rowid").map { row throws(ConversationStoreError) in
            guard let id = row.string("constraint_id"), let conversation = row.uuid("conversation_id"),
                  let json = row.string("record_json"), let value = try? JSONValue.parse(json),
                  value["id"] == .string(id), let scopeDocument = row.string("document_id"),
                  value["scope"]?["document_id"] == .string(scopeDocument),
                  let key = row.string("operation_key").flatMap(OperationKey.init(string:)),
                  let event = row.int("event_seq"), let at = row.date("recorded_at") else {
                throw .corrupt(path: fileURL.path)
            }
            return EngineConstraintFact(constraintID: id, conversationID: conversation, record: value,
                operationKey: key, resultEventID: event, removed: row.int("removed") == 1, recordedAt: at)
        }
    }

    /// The trusted host selects a conversation before model work. Switching to
    /// another conversation ends only its conversation-lifetime facts, after the
    /// previous real owner settled; document lifetime is never replayed after open.
    func prepareConstraintFacts(conversationID: UUID) throws(ConversationStoreError) -> ConstraintFactPreparation {
        try transaction { (db) throws(ConversationStoreError) in
            try Self.requireConversation(conversationID, on: db)
            let facts = try engineConstraintFacts(on: db)
            var retired: [String] = [], records: [JSONValue] = []
            for fact in facts where !fact.removed && fact.record["active"] == .bool(true) {
                guard fact.record["scope"]?["document_id"] == .string(documentID) else { continue }
                switch fact.record["lifetime"]?["kind"]?.stringValue {
                case "until_revoked": records.append(fact.record)
                case "conversation" where fact.conversationID == conversationID: records.append(fact.record)
                case "conversation":
                    guard !hasActivityOwner(conversationID: fact.conversationID) else { throw .protectedHistory }
                    retired.append(fact.constraintID)
                case "document": break
                default: throw .corrupt(path: fileURL.path)
                }
            }
            return ConstraintFactPreparation(records: records, retiredIDs: retired)
        }
    }

    /// Store lifetime settlement only after the actual current engine accepted
    /// it. Preparation, Stop acknowledgement and model prose cannot retire facts.
    func acknowledgeConstraintRestoration(_ outcome: Outcome, conversationID: UUID)
        throws(ConversationStoreError) -> String {
        guard case .success(_, let result, _) = outcome,
              result["conversation_id"] == .string(conversationID.key),
              let current = result["constraints"]?.arrayValue,
              let retired = result["retired_ids"]?.arrayValue,
              let expired = result["expired_ids"]?.arrayValue else { throw .publicationRefused }
        try transaction { (db) throws(ConversationStoreError) in
            for id in retired {
                guard let id = id.stringValue else { throw .corrupt(path: fileURL.path) }
                try db.run("""
                    UPDATE engine_constraint_facts SET active = 0, removed = 1
                    WHERE document_id = ? AND constraint_id = ?
                    AND json_extract(record_json, '$.lifetime.kind') = 'conversation'
                    """, [.text(documentID), .text(id)])
            }
            for id in expired {
                guard let id = id.stringValue else { throw .corrupt(path: fileURL.path) }
                try db.run("UPDATE engine_constraint_facts SET active = 0, removed = 1 WHERE document_id = ? AND constraint_id = ?",
                           [.text(documentID), .text(id)])
            }
        }
        return JSONValue.array(current).jsonText
    }

    func hasDurableConstraint(_ conversationID: UUID? = nil, on db: SQLiteConnection) throws(ConversationStoreError) -> Bool {
        for fact in try engineConstraintFacts(on: db) where !fact.removed && fact.record["active"] == .bool(true)
            && fact.record["scope"]?["document_id"] == .string(documentID)
            && fact.record["lifetime"]?["kind"] == .string("until_revoked") {
            guard let conversationID else { return true }
            if fact.conversationID == conversationID { return true }
            // A later set can be recorded in another conversation without
            // changing the original source event. Keep that source evidence too.
            if case .integer(let eventID)? = fact.record["provenance"]?["event_id"],
               try !db.query("SELECT 1 FROM events WHERE seq = ? AND conversation_id = ? LIMIT 1",
                             [.integer(eventID), .text(conversationID.key)]).isEmpty { return true }
        }
        return false
    }
}
