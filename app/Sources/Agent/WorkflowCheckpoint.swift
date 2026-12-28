// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import CartoEngine
import Foundation

/// Fingerprints of the verified layers, independent of session-local layer
/// counters. Nothing from imported labels, file paths or credentials needs
/// to be stored in the checkpoint.
struct WorkflowInputs: Codable, Equatable, Sendable {
    let documentID: String
    let revision: UInt64
    let area: String
    let sources: String
    let design: String

    static func read(_ engine: Engine, layers: [String]) throws -> Self {
        try decode(JSONValue.parse(engine.projectJson()), layers: layers)
    }

    static func decode(_ project: JSONValue, layers: [String]) throws -> Self {
        guard let documentID = project["document_id"]?.stringValue,
              case .integer(let number)? = project["revision"], number >= 0,
              let crs = project["crs"], let view = project["view"],
              let roots = project["layers"]?.arrayValue, !layers.isEmpty,
              Set(layers).count == layers.count, layers.count <= 64 else { throw AgentMapBrief.BriefError.changed }
        var pending = roots
        var selected: [String: JSONValue] = [:]
        let ids = Set(layers)
        while let layer = pending.popLast() {
            guard let id = layer["id"]?.stringValue else { throw AgentMapBrief.BriefError.changed }
            if ids.contains(id) { selected[id] = layer }
            if let children = layer["children"]?.arrayValue { pending += children }
        }
        let ordered = layers.compactMap { selected[$0] }
        guard ordered.count == layers.count else { throw AgentMapBrief.BriefError.changed }
        func digest(_ value: JSONValue) -> String { BoundedJSON.bounded(value.jsonText, limit: 0).sha256 }
        let keys = ["id", "kind", "source", "provenance", "derived_result"]
        let sources = ordered.map { layer in JSONValue.array(keys.map { layer[$0] ?? .null }) }
        return Self(documentID: documentID, revision: UInt64(number), area: digest(.array([crs, view])),
                    sources: digest(.array(sources)), design: digest(.array(ordered)))
    }
}

/// A bounded local history event, deleted with the conversation. The pending
/// operation key identifies evidence only. No destination or grant is saved.
struct WorkflowCheckpoint: Sendable, Codable, Equatable {
    let version: Int
    let review: MapWorkflowReview
    let scope: String
    let inputs: WorkflowInputs?

    func record(in store: ConversationStore) throws {
        let data = try JSONEncoder().encode(self)
        guard data.count <= BoundedJSON.argumentLimit else { throw AgentMapBrief.BriefError.changed }
        let event = ConversationEvent(conversationID: review.origin.conversationID, kind: .workflowCheckpoint,
            revision: review.revision, payload: .bounded(data, limit: BoundedJSON.argumentLimit))
        try store.recordCheckpoint(event, originalEventID: review.origin.originalEventID)
    }

    static func load(store: ConversationStore, documentID: String, conversation: UUID) -> Self? {
        guard let event = store.workflowCheckpoint(conversationID: conversation),
              let payload = event.payload, !payload.truncated, payload.bytes <= BoundedJSON.argumentLimit,
              let saved = try? JSONDecoder().decode(Self.self, from: Data(payload.json.utf8)), saved.version == 1,
              saved.review.origin.documentID == documentID, saved.review.origin.conversationID == conversation,
              saved.review.revision == event.revision, saved.review.origin.originalEventID > 0 else { return nil }
        let id = saved.review.origin.originalEventID
        guard let source = store.events(conversationID: conversation, after: id - 1, limit: 1).first,
              source.id == id, source.kind == .userPrompt else { return nil }
        return saved
    }
}

/// A non-creating, off-main view of one native document's history.
struct WorkflowHost: Sendable {
    let engine: Engine
    let session: DocumentConversationSession
    let packagePath: String?

    func store(for review: MapWorkflowReview) throws -> ConversationStore {
        let info = engine.documentInfo()
        guard info.documentId == review.origin.documentID,
              let store = try session.store(documentID: info.documentId, parentDocumentID: info.parentDocumentId,
                  currentRevision: info.revision, packagePath: packagePath) else { throw AgentRunnerError.wrongDocument }
        return store
    }

    func save(_ review: MapWorkflowReview, scope: String, dismiss: Bool) throws {
        let store = try store(for: review)
        if dismiss {
            try store.recordCheckpoint(.init(conversationID: review.origin.conversationID, kind: .workflowCheckpoint),
                                       originalEventID: review.origin.originalEventID)
            return
        }
        let prior = WorkflowCheckpoint.load(store: store, documentID: review.origin.documentID,
                                            conversation: review.origin.conversationID)
        let previous = prior?.review.id == review.id ? prior?.inputs : nil
        let verified: WorkflowInputs?
        if review.layers.isEmpty || previous?.revision == review.revision {
            verified = previous
        } else if let snapshot = try? WorkflowInputs.read(engine, layers: review.layers),
                  snapshot.revision == review.revision, snapshot.documentID == review.origin.documentID {
            verified = snapshot
        } else { verified = previous }
        try WorkflowCheckpoint(version: 1, review: review, scope: scope, inputs: verified).record(in: store)
    }

    func check(_ review: MapWorkflowReview, incarnation: UUID, hasLiveProposal: Bool) throws -> MapWorkflowReview {
        let store = try store(for: review)
        guard let saved = WorkflowCheckpoint.load(store: store, documentID: review.origin.documentID,
                    conversation: review.origin.conversationID), saved.review == review,
              !engine.documentLifecycleControl().isClosed(),
              UUID(uuidString: engine.documentLifecycleControl().incarnationId()) == incarnation else {
            throw AgentRunnerError.wrongDocument
        }
        var next = review
        if next.phase == .exporting {
            let job = next.exportJobID.flatMap { engine.jobRecord(jobId: $0) }
            if let job { next.settleExport(job) }
            else { next.settledBeforeReopen(next.exportKey.flatMap { store.effect($0) }) }
            if next.phase == .exporting { next.unknownExport() }
            return next
        }
        if next.phase == .adding, let id = next.acquisitionJobID {
            guard let job = engine.jobRecord(jobId: id) else {
                next.block("The Add outcome is unknown. Check Catalog and History before starting again.")
                return next
            }
            next.acquired(job, engine: engine)
            if next.phase == .adding { next.block("The Add job is still pending. Check Catalog before continuing.") }
            if next.phase == .dataReady {
                let current = try WorkflowInputs.read(engine, layers: next.layers)
                next.revalidate(previous: current, current: current, incarnation: incarnation, hasLiveProposal: false)
            }
            return next
        }
        guard try !store.documentHasUnresolvedEffects() else { next.unknownExport(); return next }
        if next.layers.isEmpty { return next }
        let current = try WorkflowInputs.read(engine, layers: next.layers)
        next.revalidate(previous: saved.inputs, current: current, incarnation: incarnation,
                        hasLiveProposal: hasLiveProposal)
        return next
    }
}
