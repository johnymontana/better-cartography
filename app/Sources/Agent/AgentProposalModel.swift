// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import Observation

struct AgentProposalRecord: Decodable, Sendable, Equatable {
    struct Step: Decodable, Sendable, Equatable {
        let operation: String
        let path: String
        let before: JSONValue
        let after: JSONValue?
        let layerID: String?
        enum CodingKeys: String, CodingKey { case operation, path, before, after; case layerID = "layer_id" }
    }
    let operationID: String
    let title: String
    let rationale: String
    let documentID: String
    let baseRevision: UInt64
    let state: String
    let steps: [Step]
    enum CodingKeys: String, CodingKey {
        case title, rationale, state, steps
        case operationID = "operation_id", documentID = "document_id", baseRevision = "base_revision"
    }
}

/// Document-bound engine receipt and comparison presentation. Visibility grants no authority.
@MainActor @Observable
final class AgentProposalModel {
    private weak var document: MapDocument?
    private(set) var record: AgentProposalRecord?
    private(set) var beforeImage: NSImage?
    private(set) var afterImage: NSImage?
    private(set) var isBusy = false
    private(set) var message: String?
    var isCardVisible = false
    var showingAfter = true
    private var incarnation: String?
    private var request = UUID()
    private var task: Task<Void, Never>?

    init(document: MapDocument) { self.document = document }
    var hasProposal: Bool { record?.state == "previewing" }
    var image: NSImage? { showingAfter ? afterImage : beforeImage }
    func refreshBinding() {
        guard let document, let record else { return }
        let lifecycle = document.engine.documentLifecycleControl()
        if lifecycle.isClosed() || lifecycle.documentId() != record.documentID || lifecycle.incarnationId() != incarnation { invalidate() }
    }
    func showCard() { refreshBinding(); if hasProposal { isCardVisible = true } }
    func hideCard() { isCardVisible = false }
    func invalidate() {
        request = UUID(); task?.cancel(); task = nil
        record = nil; beforeImage = nil; afterImage = nil; isCardVisible = false; isBusy = false
    }
    func accept(_ completion: AgentToolCompletion, expectedIncarnation: String? = nil) {
        guard case .success(_, let result, _) = completion.outcome,
              let document, let next = try? JSONDecoder().decode(AgentProposalRecord.self, from: Data(result.jsonText.utf8)) else { return }
        let lifecycle = document.engine.documentLifecycleControl()
        guard !lifecycle.isClosed(), lifecycle.documentId() == next.documentID,
              expectedIncarnation == nil || expectedIncarnation == lifecycle.incarnationId() else { return }
        if completion.operationID == "agent.proposal.cancel" {
            // Only the actual discarded receipt for this pending slot clears
            // comparison. Terminal Applied retries and other proposals do not.
            guard next.state == "discarded", next.operationID == record?.operationID,
                  next.documentID == record?.documentID, lifecycle.incarnationId() == incarnation else { return }
            invalidate()
            return
        }
        guard completion.operationID == "agent.proposal.begin", next.state == "previewing" else { return }
        record = next; incarnation = lifecycle.incarnationId(); showingAfter = true; isCardVisible = true; message = nil
        loadPreview()
    }
    private func isCurrent(_ token: UUID, _ id: String) -> Bool {
        guard let document, request == token, record?.operationID == id else { return false }
        let lifecycle = document.engine.documentLifecycleControl()
        return !lifecycle.isClosed() && lifecycle.documentId() == record?.documentID && lifecycle.incarnationId() == incarnation
    }
    private func loadPreview() {
        guard let document, let record else { return }
        let size = document.state.canvasSize
        let factor = min(1, 1024 / max(size.width, size.height))
        guard let args = try? JSONSerialization.data(withJSONObject: ["operation_id": record.operationID,
            "width": max(1, Int(size.width * factor)), "height": max(1, Int(size.height * factor))]) else { return }
        let engine = document.engine; let id = record.operationID
        let control: AgentRunControl
        do {
            control = try engine.beginAgentRunScoped(documentId: record.documentID,
                allowedOperationIds: ["agent.proposal.preview"], refuseConstrainedMutations: false)
        } catch { message = error.localizedDescription; return }
        request = UUID(); let token = request; isBusy = true
        guard isCurrent(token, id) else { control.stop(); invalidate(); return }
        task = Task { [weak self] in
            defer { control.stop() }
            do {
                let text = try await Task.detached { try engine.invokeAgentControlled(control: control, operationId: "agent.proposal.preview", argumentsJson: String(decoding: args, as: UTF8.self), expectedRevision: nil, idempotencyKey: nil) }.value
                guard let self, isCurrent(token, id) else { return }
                defer { isBusy = false }
                let outcome = Outcome.decode(text)
                guard case .success(_, let payload, _) = outcome,
                      let before = payload["before_png_base64"]?.stringValue.flatMap({ Data(base64Encoded: $0) }),
                      let after = payload["after_png_base64"]?.stringValue.flatMap({ Data(base64Encoded: $0) }),
                      let beforeImage = NSImage(data: before), let afterImage = NSImage(data: after) else {
                    message = Self.description(outcome); return
                }
                self.beforeImage = beforeImage; self.afterImage = afterImage
            } catch { if let self, isCurrent(token, id) { isBusy = false; message = error.localizedDescription } }
        }
    }
    func apply() async {
        guard !isBusy, let document, let record, beforeImage != nil, afterImage != nil else { return }
        let token = request; let id = record.operationID
        guard isCurrent(token, id) else { invalidate(); return }
        let lifecycle = document.engine.documentLifecycleControl()
        do {
            // Draft acceptance may advance the base: the engine then refuses Apply.
            try document.flushPendingDocumentEdits()
            guard isCurrent(token, id) else { invalidate(); return }
            let admission = try document.beginNativeEngineEdit(expectedHistory: lifecycle)
            defer { admission.finish() }
            guard isCurrent(token, id) else { invalidate(); return }
            isBusy = true; defer { isBusy = false }
            let engine = document.engine
            try engine.setTerrainWritable(writable: !document.isLocked)
            let text = try await Task.detached { try engine.applyProposal(admission: admission, operationId: id) }.value
            guard isCurrent(token, id) else { return }
            document.consumeNativeHistory()
            let outcome = Outcome.decode(text)
            if case .success = outcome { invalidate() }
            else if case .unchanged = outcome { invalidate() }
            else { message = Self.description(outcome) }
        } catch { message = error.localizedDescription }
    }
    func discard() async {
        guard !isBusy, let document, let record else { return }
        let token = request; let id = record.operationID; let engine = document.engine
        guard isCurrent(token, id) else { invalidate(); return }
        isBusy = true; defer { isBusy = false }
        do {
            let control = try engine.beginAgentRunScoped(documentId: record.documentID,
                allowedOperationIds: ["agent.proposal.cancel"], refuseConstrainedMutations: false)
            defer { control.stop() }
            guard isCurrent(token, id) else { invalidate(); return }
            let args = try JSONEncoder().encode(["operation_id": id])
            let text = try await Task.detached { try engine.invokeAgentControlled(control: control, operationId: "agent.proposal.cancel", argumentsJson: String(decoding: args, as: UTF8.self), expectedRevision: nil, idempotencyKey: nil) }.value
            guard isCurrent(token, id) else { return }
            let outcome = Outcome.decode(text)
            if case .success = outcome { invalidate() } else { message = Self.description(outcome) }
        } catch { message = error.localizedDescription }
    }
    private static func description(_ outcome: Outcome) -> String {
        switch outcome {
        case .staleRevision: "The map changed. Discard this proposal and ask for a fresh preview."
        case .denied(let code, _, let diagnostic): diagnostic ?? code
        case .failed(let message): message
        case .validationError(let errors): errors.map(\.message).joined(separator: "; ")
        case .cancelled: "Preview stopped. Discard it and ask again."
        default: "Preview unavailable. Inspect the map and discard this proposal."
        }
    }
}

struct AgentProposalDisplayChange: Identifiable {
    let id: String
    let label: String
    let before: String
    let after: String
}
extension AgentProposalRecord {
    /// Presentation of actual JSON differences; no proposed values are inferred.
    var displayChanges: [AgentProposalDisplayChange] {
        var rows: [AgentProposalDisplayChange] = []
        func walk(_ before: JSONValue, _ after: JSONValue, path: String, depth: Int) {
            guard before != after, rows.count < 64 else { return }
            if depth < 12, case .object(let a) = before, case .object(let b) = after {
                for key in Set(a.keys).union(b.keys).sorted() {
                    walk(a[key] ?? .null, b[key] ?? .null, path: path + "/" + key, depth: depth + 1)
                }
            } else if depth < 12, case .array(let a) = before, case .array(let b) = after, a.count == b.count {
                for index in a.indices { walk(a[index], b[index], path: path + "/\(index + 1)", depth: depth + 1) }
            } else {
                func value(_ v: JSONValue) -> String { v.stringValue ?? v.jsonText }
                let label = path.split(separator: "/").filter { !["constant", "value"].contains(String($0)) }
                    .joined(separator: " · ").replacingOccurrences(of: "_", with: " ").capitalized
                rows.append(.init(id: "\(rows.count):\(path)", label: label, before: value(before), after: value(after)))
            }
        }
        for step in steps { walk(step.before, step.after ?? step.before, path: step.path, depth: 0) }
        if rows.count == 64 { rows.append(.init(id: "more", label: "Change detail", before: "64 values shown", after: "Additional values may change")) }
        if rows.isEmpty { rows.append(.init(id: "unchanged", label: "Map values", before: "Current", after: "Unchanged")) }
        return rows
    }
}
