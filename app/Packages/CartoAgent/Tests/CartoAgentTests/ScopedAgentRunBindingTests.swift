// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Testing
@testable import CartoAgent

@Suite("Originating preview binding", .serialized)
struct ScopedAgentRunBindingTests {
    @Test func directAndApprovedCallsCannotBorrowHiddenCapabilities() throws {
        let host = RunnerHost()
        let underlying = try host.beginRun(documentID: host.documentID(), capabilityScope: .interactivePreview)
        defer { underlying.stopCommitAdmission() }
        let binding = ScopedAgentRunBinding(underlying, documentID: host.documentID(), scope: .interactivePreview)
        for id in ["capability.registry.run", "agent.changeset.commit", "document.history.undo", "layer.style.set"] {
            let refusal = try binding.invokeForDocument(documentID: host.documentID(), operationID: id,
                argumentsJSON: "{}", expectedRevision: nil, idempotencyKey: "hidden")
            #expect(Outcome.decode(refusal) == AgentCapabilityScope.interactivePreview.refusal(for: id))
            let request = JSONValue.object(["operation_id":.string(id), "arguments":.object([:]),
                "approval_id":.string("unrelated"), "idempotency_key":.string("original-key")])
            #expect(Outcome.decode(try binding.invokeAuthorizedForDocument(documentID: host.documentID(),requestJSON:request.jsonText))
                == AgentCapabilityScope.interactivePreview.refusal(for:id))
        }
        #expect(host.calls.isEmpty)
        #expect(host.granted.isEmpty)
    }

    @Test func actualDiscoveryNeverReturnsExcludedMetadataOrBindings() throws {
        let host = RunnerHost()
        let underlying = try host.beginRun(documentID: host.documentID(), capabilityScope: .interactivePreview)
        defer { underlying.stopCommitAdmission() }
        let binding = ScopedAgentRunBinding(underlying, documentID: host.documentID(), scope: .interactivePreview)
        let raw = try binding.invoke(operationID:"capability.registry.list",argumentsJSON:"{}",
            expectedRevision:nil,idempotencyKey:"discovery")
        guard case .success(_,let result,_) = Outcome.decode(raw) else { Issue.record("Actual scoped registry success");return }
        let operations = try #require(result["operations"]?.arrayValue)
        #expect(Set(operations.compactMap { $0["id"]?.stringValue }) == AgentCapabilityScope.interactivePreview.allowedOperationIDs)
        let before = host.calls.count
        let described = try binding.invoke(operationID:"capability.registry.describe",argumentsJSON:#"{"id":"layer.style.set"}"#,
            expectedRevision:nil,idempotencyKey:"hidden-description")
        #expect(Outcome.decode(described) == AgentCapabilityScope.interactivePreview.refusal(for:"layer.style.set"))
        #expect(host.calls.count == before,"Do not read the excluded engine binding")
    }

    @Test func privateHostContextReceiptDoesNotEnableNormalModelInvocation() throws {
        let host = RunnerHost()
        let document = host.documentID()
        let underlying = try host.beginRun(documentID: document,capabilityScope:.interactivePreview)
        defer { underlying.stopCommitAdmission() }
        let binding = ScopedAgentRunBinding(underlying,documentID:document,scope:.interactivePreview)
        let arguments = JSONValue.object(["context":.object([
            "document_id":.string(document),"revision":.integer(0),
            "selected_layer_ids":.array([]),"selected_feature_ids":.array([]),"selected_label_ids":.array([]),
            "view_extent":.object(["min_x":.integer(0),"min_y":.integer(0),"max_x":.integer(1),"max_y":.integer(1)]),
            "canvas_size":.array([.integer(800),.integer(600)]),
        ])])
        var request:[String:JSONValue] = ["operation_id":.string("host.context.set"),"arguments":arguments,
            "expected_revision":.integer(0),"idempotency_key":.string("private-context")]
        let receipt = try JSONValue.parse(binding.authorizeHostContextRequest(requestJSON:JSONValue.object(request).jsonText))
        #expect(Outcome.decode(try binding.invoke(operationID:"host.context.set",argumentsJSON:arguments.jsonText,
            expectedRevision:0,idempotencyKey:"private-context")) == AgentCapabilityScope.interactivePreview.refusal(for:"host.context.set"))
        request["approval_id"] = try #require(receipt["approval_id"])
        let actual = Outcome.decode(try binding.invokeAuthorizedForDocument(documentID:document,requestJSON:JSONValue.object(request).jsonText))
        #expect(actual.tag == "unchanged" || actual.tag == "success")
        #expect(Outcome.decode(try binding.invokeAuthorizedForDocument(documentID:document,requestJSON:JSONValue.object(request).jsonText))
            == AgentCapabilityScope.interactivePreview.refusal(for:"host.context.set"))
    }
}
