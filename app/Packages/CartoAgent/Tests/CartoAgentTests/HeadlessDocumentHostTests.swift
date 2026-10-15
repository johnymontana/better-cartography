// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

@Suite struct HeadlessDocumentHostTests {
    @Test func actualEngineInspectionsAndEditsMatchTheNativeRunBinding() throws {
        let native = Engine(), headless = Engine()
        let nativeBinding = try native.beginRun(documentID: native.documentId(), capabilityScope: .full)
        let headlessBinding = try HeadlessDocumentHost(engine: headless).beginRun(documentID: headless.documentId(), capabilityScope: .full)
        let arguments = #"{"crs":"EPSG:4326"}"#
        let a = Outcome.decode(try nativeBinding.invoke(operationID: "projection.crs.set", argumentsJSON: arguments,
            expectedRevision: 0, idempotencyKey: "native-equivalence"))
        let b = Outcome.decode(try headlessBinding.invoke(operationID: "projection.crs.set", argumentsJSON: arguments,
            expectedRevision: 0, idempotencyKey: "headless-equivalence"))
        #expect(a == b)
        #expect(a.tag == "success")
        #expect(native.revision() == headless.revision())
        for engine in [native, headless] {
            let outcome = Outcome.decode(try engine.invoke(operationId: "projection.crs.get", argumentsJson: "{}",
                expectedRevision: nil, idempotencyKey: nil))
            #expect(outcome.tag == "success")
            #expect(engine.canUndo())
        }
        let aState = try JSONValue.parse(native.projectJson())
        let bState = try JSONValue.parse(headless.projectJson())
        #expect(aState["crs"] == bState["crs"])
    }

    @Test func scriptCannotTurnAnOSOnlyRequestIntoNativeConsent() throws {
        let engine = Engine(), directory = try TemporaryDirectory()
        let binding = try HeadlessDocumentHost(engine: engine).beginRun(documentID: engine.documentId(), capabilityScope: .full)
        var request: [String: JSONValue] = ["operation_id":.string("host.file.pick_import"),
            "arguments":.object([:]), "expected_revision":.integer(0), "idempotency_key":.string("headless-picker")]
        var result = Outcome.decode(try binding.invokeAuthorized(requestJSON: JSONValue.object(request).jsonText))
        if case .needsApproval(let id, _, _) = result {
            try binding.approve(approvalID: id)
            request["approval_id"] = .string(id)
            result = Outcome.decode(try binding.invokeAuthorized(requestJSON: JSONValue.object(request).jsonText))
        }
        guard case .needsInput(let field, _) = result else { Issue.record("Expected an explicit native interaction requirement: \(result.tag)"); return }
        #expect(field == "needs_user_interaction")
        #expect(engine.revision() == 0 && !engine.canUndo())
        #expect(try FileManager.default.contentsOfDirectory(atPath: directory.url.path).isEmpty)
        binding.stopCommitAdmission()
        let stopped = Outcome.decode(try binding.invoke(operationID: "projection.crs.set",
            argumentsJSON: #"{"crs":"EPSG:4326"}"#, expectedRevision: 0, idempotencyKey: "stopped-edit"))
        #expect(stopped.tag != "success")
        #expect(engine.revision() == 0)
    }

    @Test func previewScopeCannotAcquireFullOrNativeAuthorityThroughWrappers() throws {
        let engine = Engine()
        let binding = try HeadlessDocumentHost(engine: engine).beginRun(documentID: engine.documentId(), capabilityScope: .interactivePreview)
        for (operation, arguments) in [
            ("projection.crs.set", #"{"crs":"EPSG:4326"}"#),
            ("capability.registry.run", #"{"id":"host.file.pick_import","arguments":{}}"#),
        ] {
            let result = Outcome.decode(try binding.invoke(operationID: operation, argumentsJSON: arguments,
                expectedRevision: 0, idempotencyKey: UUID().uuidString))
            #expect(result.tag == "unavailable")
        }
        #expect(engine.revision() == 0 && !engine.canUndo())
    }
}
