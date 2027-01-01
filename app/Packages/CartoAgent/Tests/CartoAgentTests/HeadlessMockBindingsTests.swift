// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

@Suite struct HeadlessMockBindingsTests {
    private func source(_ directory: TemporaryDirectory) throws -> URL {
        let url = directory.url.appending(path: "point.geojson")
        try Data(#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[0,0]}}]}"#.utf8).write(to: url)
        return url
    }

    @Test func aliasesFollowActualIDsAcrossRenameAndDiscoverActualImports() async throws {
        let directory = try TemporaryDirectory()
        let engine = Engine()
        let path = try source(directory)
        let layer = try engine.importVector(path: path.path, name: "Original")
        let bindings = HeadlessMockBindings(engine: engine)
        _ = try engine.invoke(operationId: "layer.name.set", argumentsJson: JSONValue.object([
            "layer_id": .string(layer.id), "name": .string("Renamed")]).jsonText,
            expectedRevision: engine.revision(), idempotencyKey: nil)
        let added = try engine.importVector(path: path.path, name: "Added")
        let result = try JSONValue.parse(await bindings.resolve(#"{"old":"$layer:Original","new":"$layer:Added","doc":"$document","literal":"prefix $layer:Original","encoded":"{\"id\":\"$layer:Original\"}"}"#))
        #expect(result["old"] == .string(layer.id))
        #expect(result["new"] == .string(added.id))
        #expect(result["doc"] == .string(engine.documentId()))
        #expect(result["literal"] == .string("prefix $layer:Original"))
        #expect(result["encoded"] == .string(#"{"id":"$layer:Original"}"#))
        #expect(engine.listLayers().map(\.name) == ["Renamed", "Added"])
    }

    @Test func scriptIDsResolveOnlyNamesInIdentityFieldsAndRejectAmbiguity() async throws {
        let engine = Engine()
        let directory = try TemporaryDirectory()
        let bindings = HeadlessMockBindings(engine: engine, output: directory.url)
        func add(_ operation: String, _ arguments: String) throws {
            let args = try HeadlessMockBindings.scriptArguments(JSONValue.parse(arguments), engine: engine, output: directory.url)
            let result = try engine.invoke(operationId: operation, argumentsJson: args.jsonText,
                                           expectedRevision: engine.revision(), idempotencyKey: nil)
            #expect(try JSONValue.parse(result)["outcome"] == .string("success"))
        }
        try add("page.tree.add", #"{"name":"Front","size":"A4"}"#)
        let rect = #"{"page_id":"$page:Front","name":"Band","size_pt":[24,24],"at_pt":[0,0]}"#
        try add("art.rect.add", rect)
        let result = try JSONValue.parse(await bindings.resolve(#"{"page_id":"$page:Front","art_id":"$art:Band","content":"$art:Band","path":"$output:sheet.pdf"}"#))
        let record = try #require(JSONValue.parse(engine.artList(pageId: nil)).arrayValue?.first)
        #expect(result["page_id"] == record["page_id"])
        #expect(result["art_id"] == record["node"]?["id"])
        #expect(result["content"] == .string("$art:Band"))
        let nested = try JSONValue.parse(await bindings.resolve(#"""
        {"alternative_steps":[{"operation":"art.node.set","arguments":{"art_id":"$art:Band","name":"$art:Band"}}],
         "record":{"kind":"pin_artwork","value":["$art:Band"]}}
        """#))
        let row = nested["alternative_steps"]?.arrayValue?.first?["arguments"]
        #expect(row?["art_id"] == record["node"]?["id"])
        #expect(row?["name"] == .string("$art:Band"))
        #expect(nested["record"]?["value"]?.arrayValue?.first == row?["art_id"])
        #expect(result["path"] == .string(directory.url.appendingPathComponent("sheet.pdf").path))
        try add("art.rect.add", rect)
        for bad in [#"{"art_id":"$art:Band"}"#, #"{"page_id":"$page:Missing"}"#,
                    #"{"path":"$output:../other.pdf"}"#, #"{"plan":"$plan"}"#] {
            await #expect(throws: HeadlessMockBindings.BindingError.self) { try await bindings.resolve(bad) }
        }
        let plan = try JSONValue.parse(#"{"plan_id":"actual","dataset_id":"fixture.places"}"#)
        await bindings.recordPlan(plan)
        let replay = try JSONValue.parse(await bindings.resolve(#"{"plan":"$plan","plan_id":"$plan-id"}"#))
        #expect(replay["plan"] == plan)
        #expect(replay["plan_id"] == .string("actual"))
    }

    @Test func mockRefreshReviewRequiresTheCurrentPinnedComparison() throws {
        let staged = try JSONValue.parse(#"""
        {"dataset_id":"fixture.places","layer_id":"layer","revision":3,"applicable":true,
         "same_release":true,"refresh_id":"staged",
         "counts":{"added":0,"removed":0,"changed":0,"live_total":7,"candidate_total":7,
                   "unchanged":4,"ambiguous":1,"unkeyed_live":1,"unkeyed_candidate":1},
         "analysis":{"review_id":"reviewed","has_baseline":true,"conflict_count":0,
          "warnings":["Duplicate and missing IDs cannot be matched. Their incoming rows replace local rows without transferring edits."]}}
        """#)
        let ids = try HeadlessMockBindings.refreshIDs(staged, layerID: "layer", revision: 3)
        #expect(ids.refresh == "staged" && ids.review == "reviewed")
        func reject(_ preview: JSONValue, layer: String = "layer", revision: UInt64 = 3) {
            #expect(throws: HeadlessMockBindings.BindingError.self) {
                _ = try HeadlessMockBindings.refreshIDs(preview, layerID: layer, revision: revision)
            }
        }
        reject(staged, layer: "other")
        reject(staged, revision: 4)
        var moreDuplicates = try #require(staged.objectValue)
        var counts = try #require(staged["counts"]?.objectValue)
        counts["ambiguous"] = .integer(2)
        moreDuplicates["counts"] = .object(counts)
        reject(.object(moreDuplicates))
        for (key, value) in ["review_id": JSONValue.string(""), "warnings": .array([.string("New terms")]),
                             "conflict_count": .integer(1), "has_baseline": .bool(false)] {
            var preview = try #require(staged.objectValue)
            var analysis = try #require(staged["analysis"]?.objectValue)
            analysis[key] = value
            preview["analysis"] = .object(analysis)
            reject(.object(preview))
        }
    }

    @Test func initialManualFrameLockResolvesTheFixtureWithoutGrantingApproval() async throws {
        let engine = Engine()
        let bindings = HeadlessMockBindings(engine: engine)
        for (operation, json) in [
            ("page.tree.add", #"{"name":"Existing","size":"A4"}"#),
            ("art.frame.add", #"{"page_id":"$page:Existing","name":"Original"}"#)
        ] {
            let args = try HeadlessMockBindings.scriptArguments(JSONValue.parse(json), engine: engine, output: nil)
            let result = try engine.invoke(operationId: operation, argumentsJson: args.jsonText,
                                           expectedRevision: engine.revision(), idempotencyKey: nil)
            #expect(try JSONValue.parse(result)["outcome"] == .string("success"))
        }
        let json = #"{"art_id":"$art:Original","locked":true}"#
        let turn = HeadlessTurn.manual(operationID: "art.lock.set", arguments: try JSONValue.parse(json))
        let model = try engine.invoke(operationId: "art.lock.set", argumentsJson: await bindings.resolve(json),
                                      expectedRevision: engine.revision(), idempotencyKey: nil)
        #expect(try JSONValue.parse(model)["outcome"] == .string("needs_approval"))
        let missing = HeadlessTurn.manual(operationID: "art.lock.set", arguments: .object([
            "art_id": .string("$art:Missing"), "locked": .bool(true)]))
        await #expect(throws: HeadlessMockBindings.BindingError.self) {
            try await bindings.applyFixtureLock(missing, beforeFirstPrompt: true)
        }
        #expect(engine.revision() == 2)
        #expect(try await bindings.applyFixtureLock(turn, beforeFirstPrompt: true))
        #expect(engine.revision() == 3)
        #expect(try JSONValue.parse(engine.artList(pageId: nil)).arrayValue?.first?["node"]?["locked"] == .bool(true))
    }

    @Test func fixtureLocksRequireAnExactManualLockBeforeAnyPrompt() async throws {
        let directory = try TemporaryDirectory()
        let engine = Engine()
        let layer = try engine.importVector(path: source(directory).path, name: "Countries")
        let bindings = HeadlessMockBindings(engine: engine)
        let id = JSONValue.string(layer.id)
        let args = JSONValue.object(["layer_id": id, "locked": .bool(true)])
        let turn = HeadlessTurn.manual(operationID: "layer.lock.set", arguments: args)
        #expect(try await bindings.applyFixtureLock(turn, beforeFirstPrompt: false) == false)
        #expect(try await bindings.applyFixtureLock(.prompt(args.jsonText), beforeFirstPrompt: true) == false)
        let other = HeadlessTurn.manual(operationID: "host.terrain_authoring.set", arguments: args)
        #expect(try await bindings.applyFixtureLock(other, beforeFirstPrompt: true) == false)
        for fields: [String: JSONValue] in [
            ["layer_id": id], ["layer_id": id, "locked": .bool(false)],
            ["layer_id": id, "locked": .integer(1)], ["layer_id": id, "locked": .string("true")],
            ["art_id": id, "locked": .bool(true)], ["layer_id": .null, "locked": .bool(true)],
            ["layer_id": id, "locked": .bool(true), "extra": .null]
        ] {
            let invalid = HeadlessTurn.manual(operationID: "layer.lock.set", arguments: .object(fields))
            await #expect(throws: HeadlessProtocolError.invalidTurn) {
                try await bindings.applyFixtureLock(invalid, beforeFirstPrompt: true)
            }
        }
        #expect(engine.revision() == 1)
        #expect(engine.listLayers().first?.locked == false)
        #expect(try await bindings.applyFixtureLock(turn, beforeFirstPrompt: true))
        #expect(engine.listLayers().first?.locked == true)
        #expect(engine.revision() == 2)
    }

    @Test func unknownAmbiguousAndDeletedAliasesCannotRetarget() async throws {
        let directory = try TemporaryDirectory()
        let engine = Engine()
        let path = try source(directory)
        let first = try engine.importVector(path: path.path, name: "Original")
        let bindings = HeadlessMockBindings(engine: engine)
        await #expect(throws: HeadlessMockBindings.BindingError.self) { try await bindings.resolve(#"{"id":"$layer:Missing"}"#) }
        _ = try engine.importVector(path: path.path, name: "Duplicate")
        _ = try engine.importVector(path: path.path, name: "Duplicate")
        await #expect(throws: HeadlessMockBindings.BindingError.self) { try await bindings.resolve(#"{"id":"$layer:Duplicate"}"#) }
        try engine.removeLayer(id: first.id)
        _ = try engine.importVector(path: path.path, name: "Original")
        await #expect(throws: HeadlessMockBindings.BindingError.self) { try await bindings.resolve(#"{"id":"$layer:Original"}"#) }
        _ = engine.forkDocumentIdentity()
        await #expect(throws: HeadlessMockBindings.BindingError.self) { try await bindings.resolve(#"{"id":"$document"}"#) }
    }
}
