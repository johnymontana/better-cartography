// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

/// Model-written arguments → normalisation → the real engine's `invoke` (#502): ids,
/// unknown fields, ranges, formats, missing targets, non-finite numbers, availability
/// and stale revisions, each reported at the pointer the model wrote.
struct SchemaRoundTripTests {
    struct Fixture {
        let engine: Engine
        let layer: LayerSummary
        let directory: TemporaryDirectory
        let catalog: ToolCatalog
        let turn: TurnContext

        init() throws {
            (engine, layer, directory) = try BridgeFixtures.engineWithSquare()
            (catalog, turn) = try BridgeFixtures.catalog(invoker: engine, operationIDs: [
                "agent.history.export", "capability.registry.describe", "capability.registry.run",
                "document.revision.check", "host.document.save", "layer.lock.set", "layer.tree.list",
                "terrain.retouch.apply",
            ])
        }

        func call(_ name: String, _ json: String) throws -> OutcomeRepresentation {
            try #require(catalog.tool(named: name), "\(name)").invoke(argumentsJSON: json)
        }

        /// Through `Tool.call`, the way a session calls it: arguments as generated content.
        func generated(_ name: String, _ json: String) async throws -> OutcomeRepresentation {
            try await #require(catalog.tool(named: name)).call(arguments: try GeneratedContent(json: json))
        }
    }

    static func problems(_ outcome: Outcome) -> [String] {
        guard case .validationError(let problems) = outcome else { return ["not a validation error: \(outcome.tag)"] }
        return problems.map { "\($0.path) \($0.code)" }
    }

    @Test func theLayerListCarriesIdsAndParentIds() async throws {
        let f = try Fixture()
        let listed = try await f.generated("layer_tree_list", "{}")
        guard case .success(let revision, let result, _) = listed.outcome else {
            Issue.record("expected success, got \(listed.text)")
            return
        }
        #expect(revision == 1)
        let rows = try #require(result.arrayValue)
        #expect(rows.count == 1)
        #expect(rows[0]["id"] == .string(f.layer.id))
        #expect(rows[0]["parent_id"] == .null)
        #expect(rows[0]["name"] == .string(f.layer.name))
        // The model reads the id inside the untrusted result fence.
        #expect(listed.text.contains("outcome: success\noperation: layer.tree.list\nrevision: 1"))
        #expect(listed.text.contains(#""id":"\#(f.layer.id)""#))
        #expect(listed.text.contains(#""parent_id":null"#))
        #expect(listed.text.contains("<untrusted origin=\"layer.tree.list result\">"))
        // Inspections are sent with no expected revision but every call has a key.
        #expect(f.turn.lastKnownRevision == 1)
        #expect(f.turn.calls.map(\.operationID) == ["layer.tree.list"])
        #expect(OperationKey(string: f.turn.calls[0].key) == OperationKey(runID: f.turn.runID, index: 1))
    }

    @Test func groupedLayersReportTheirParent() throws {
        let f = try Fixture()
        let group = try f.engine.groupLayers(ids: [f.layer.id], name: "Group")
        let listed = try f.call("layer_tree_list", "{}")
        guard case .success(_, let result, _) = listed.outcome, let rows = result.arrayValue else {
            Issue.record("expected success, got \(listed.text)")
            return
        }
        #expect(rows.map { $0["id"] } == [.string(group.id), .string(f.layer.id)])
        #expect(rows[1]["parent_id"] == .string(group.id))
        #expect(rows[0]["parent_id"] == .null)
    }

    @Test func integralFloatsAreIntegersAndRangesAreChecked() throws {
        let f = try Fixture()
        #expect(try f.call("document_revision_check", #"{"expected_revision": 1.0}"#).outcome.tag == "success")
        #expect(Self.problems(try f.call("document_revision_check", #"{"expected_revision": -1}"#).outcome)
            == ["/expected_revision range"])
        #expect(Self.problems(try f.call("document_revision_check", #"{"expected_revision": 1.5}"#).outcome)
            == ["/expected_revision type"])
        #expect(Self.problems(try f.call("document_revision_check", #"{"expected_revision": "1"}"#).outcome)
            == ["/expected_revision type"])
    }

    @Test func unknownFieldsArePreservedAsErrors() throws {
        let f = try Fixture()
        let outcome = try f.call("layer_tree_list", #"{"bogus": true}"#)
        #expect(Self.problems(outcome.outcome) == ["/bogus unknown_field"])
        #expect(outcome.text.contains("error: /bogus unknown_field"))
    }

    @Test func optionalNullsAreAbsenceButJunkIdsReachTheEngine() throws {
        let f = try Fixture()
        // The #41 failure: a model writes null (or "") for an absent id.
        #expect(try f.call("document_revision_check", #"{"expected_revision": null, "layer_id": null}"#).outcome.tag
            == "success")
        #expect(Self.problems(try f.call("document_revision_check", #"{"layer_id": ""}"#).outcome) == ["/layer_id format"])
        #expect(Self.problems(try f.call("document_revision_check", #"{"layer_id": "Rivers"}"#).outcome)
            == ["/layer_id format"])
        let unknown = "0b6f1c3e-6f4e-4c55-9d43-2a1c7b1f8e10"
        #expect(Self.problems(try f.call("document_revision_check", #"{"layer_id": "\#(unknown)"}"#).outcome)
            == ["/layer_id missing_target"])
        // A required argument's null is not dropped: the engine says what is wrong.
        #expect(Self.problems(try f.call("capability_registry_describe", #"{"id": null}"#).outcome) == ["/id type"])
        // The real id works.
        #expect(try f.call("document_revision_check", #"{"layer_id": "\#(f.layer.id)"}"#).outcome.tag == "success")
    }

    @Test func nonFiniteNumbersAreInvalidJSON() throws {
        let f = try Fixture()
        // At the invoker: the engine answers text that is not JSON with invalid_json at "".
        for text in [#"{"expected_revision": 1e400}"#, #"{"expected_revision": NaN}"#, #"{"expected_revision": Infinity}"#] {
            let outcome = Outcome.decode(try f.engine.invoke(operationID: "document.revision.check", argumentsJSON: text,
                                                             expectedRevision: nil, idempotencyKey: nil))
            #expect(Self.problems(outcome) == [" invalid_json"], "\(text)")
            // Through the tool: normalisation cannot parse it either and sends it unchanged.
            let viaTool = try f.call("document_revision_check", text)
            #expect(viaTool.outcome == outcome, "\(text)")
            #expect(viaTool.text.contains(#"error: "" invalid_json"#))
        }
        // GeneratedContent refuses such text before any tool runs.
        #expect(throws: (any Error).self) { try GeneratedContent(json: #"{"expected_revision": NaN}"#) }
    }

    @Test func jsonTextArgumentsAreParsedBackOrRefusedLocally() throws {
        let f = try Fixture()
        let run = try #require(f.catalog.tool(named: "capability_registry_run"))
        #expect(run.bridged.jsonTextProperties == ["arguments"])
        let listed = run.invoke(argumentsJSON: #"{"id": "layer.tree.list", "arguments": "{}"}"#)
        #expect(listed.outcome.tag == "success", "\(listed.text)")
        let bad = run.invoke(argumentsJSON: #"{"id": "layer.tree.list", "arguments": "{not json"}"#)
        #expect(Self.problems(bad.outcome) == ["/arguments invalid_json"])
        let nonFinite = run.invoke(argumentsJSON: #"{"id": "layer.tree.list", "arguments": "{\"x\": 1e400}"}"#)
        #expect(Self.problems(nonFinite.outcome) == ["/arguments invalid_json"])
        // Inner problems keep the inner pointer.
        let inner = run.invoke(argumentsJSON: #"{"id": "layer.tree.list", "arguments": "{\"bogus\": 1}"}"#)
        #expect(Self.problems(inner.outcome) == ["/bogus unknown_field"])
    }

    @Test func unavailableRowsSayWhoOwesThem() throws {
        let f = try Fixture()
        let opening = try f.call("agent_history_export", "{}")
        #expect(opening.outcome == .unavailable(state: "pending-adapter", owner: "#404", milestone: nil))
        #expect(opening.text == "outcome: unavailable\noperation: agent.history.export\nstate: pending-adapter\nowner: #404\noperation_key: \(OperationKey(runID: f.turn.runID, index: 1))")
        let retouch = try f.call("terrain_retouch_apply", "{}")
        guard case .unavailable(let state, _, let milestone) = retouch.outcome else {
            Issue.record("expected unavailable, got \(retouch.text)")
            return
        }
        #expect(state == "unavailable")
        #expect(milestone?.hasPrefix("M3.5") == true)
        #expect(retouch.text.contains("milestone: M3.5"))
        let host = try f.call("host_document_save", "{}")
        #expect(host.outcome.tag == "unavailable")
        #expect(host.text.contains("state: host-only"))
    }

    @Test func actionsCarryTheLastKnownRevisionAndGoStale() throws {
        let f = try Fixture()
        let run = try #require(f.catalog.tool(named: "capability_registry_run"))
        let first = run.invoke(argumentsJSON: #"{"id": "layer.tree.list", "arguments": "{}"}"#)
        #expect(first.outcome.revision == 1)
        // Someone else commits between the two calls.
        try f.engine.setLayerVisibility(id: f.layer.id, visible: false)
        #expect(f.engine.revision() == 2)
        let second = run.invoke(argumentsJSON: #"{"id": "layer.tree.list", "arguments": "{}"}"#)
        #expect(second.outcome == .staleRevision(expected: 1, actual: 2))
        #expect(second.text == "outcome: stale_revision\noperation: capability.registry.run\nexpected: 1\nactual: 2\noperation_key: \(OperationKey(runID: f.turn.runID, index: 2))")
        // A stale call does not move the agent's revision; reading again does.
        #expect(f.turn.lastKnownRevision == 1)
        _ = try f.call("layer_tree_list", "{}")
        #expect(f.turn.lastKnownRevision == 2)
        #expect(run.invoke(argumentsJSON: #"{"id": "layer.tree.list", "arguments": "{}"}"#).outcome.tag == "success")
        // Every call took the next key of the run.
        #expect(f.turn.calls.map(\.key) == (1...4).map { OperationKey(runID: f.turn.runID, index: $0).description })
    }

    /// #322's policy on main stages a protection change: the real engine's
    /// `needs_approval`, with the approval id the model must not invent.
    @Test func aStagedCallCarriesItsApprovalId() throws {
        let f = try Fixture()
        let staged = try f.call("layer_lock_set", #"{"layer_id": "\#(f.layer.id)", "locked": true}"#)
        guard case .needsApproval(let approvalID, let effect, let scope) = staged.outcome else {
            Issue.record("expected needs_approval, got \(staged.text)")
            return
        }
        #expect(scope == "layer.lock.set")
        #expect(!effect.isEmpty)
        #expect(approvalID.count == 64)
        #expect(staged.text.contains("approval_id: \(approvalID)"))
        #expect(f.engine.listLayers().first?.locked == false, "nothing ran")
        // The action was sent at the revision the agent had read.
        #expect(f.turn.lastKnownRevision == 1)
    }

    @Test func keysAndRevisionsReachTheInvoker() throws {
        let invoker = ScriptedInvoker(revision: 7)
        let run = UUID()
        let (catalog, turn) = try BridgeFixtures.catalog(invoker: invoker, run: run,
                                                          operationIDs: ["layer.opacity.set", "layer.tree.list"])
        // A scripted action first (which moves no revision), then an inspection.
        _ = try #require(catalog.tool(named: "layer_opacity_set")).invoke(argumentsJSON: #"{"layer_id": "x", "opacity": 0.5}"#)
        _ = try #require(catalog.tool(named: "layer_tree_list")).invoke(argumentsJSON: "{}")
        let calls = invoker.calls
        #expect(calls.map(\.operationID) == ["layer.opacity.set", "layer.tree.list"])
        #expect(calls[0].expectedRevision == 7)
        #expect(calls[1].expectedRevision == nil)
        #expect(calls.map(\.idempotencyKey) == ["op:\(run.uuidString.lowercased()):1", "op:\(run.uuidString.lowercased()):2"])
        #expect(turn.calls.count == 2)
    }
}
