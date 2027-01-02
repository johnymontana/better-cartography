// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

/// The real engine's manifest through the bridge (#502): every row becomes a tool, names
/// are unique, and the arguments the SDK cannot type are a pinned list.
struct ManifestFixtureTests {
    /// Compare structural JSON, not row counts: a packaged engine with the same number
    /// of rows can still predate an argument or availability change. #filePath anchors
    /// the fixture to this checkout under both SwiftPM and Xcode's test host.
    static func currentManifest(from engine: Engine) throws -> CapabilityManifest {
        let fixture = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../../../../schemas/capabilities.json").standardized
        let expectedJSON = try String(contentsOf: fixture, encoding: .utf8)
        let actualJSON = engine.capabilitiesJson()
        let matches = try JSONValue.parse(actualJSON) == JSONValue.parse(expectedJSON)
        try #require(matches,
            "The linked engine differs from \(fixture.path). Rebuild the engine bindings in this checkout before testing.")
        return try CapabilityManifest(json: actualJSON)
    }

    @Test func theLinkedEngineMatchesTheCheckedInManifest() throws {
        _ = try Self.currentManifest(from: Engine())
    }

    @Test func everyManifestRowBecomesOneUniquelyNamedTool() throws {
        let engine = Engine()
        let manifest = try Self.currentManifest(from: engine)
        #expect(manifest.rows.count > 100)
        let (catalog, _) = try BridgeFixtures.catalog(invoker: engine)
        #expect(catalog.tools.count == manifest.rows.count)
        #expect(Set(catalog.names).count == catalog.names.count)
        for row in manifest.rows {
            let tool = try #require(catalog.tool(named: row.toolName), "\(row.id)")
            #expect(tool.row.id == row.id)
            #expect(manifest.operationID(forTool: tool.name) == row.id)
        }
        #expect(CapabilityManifest.toolName(for: "layer.tree.list") == "layer_tree_list")
        #expect(manifest.operationID(forTool: "layer_tree_list") == "layer.tree.list")
        #expect(manifest.operationID(forTool: "set_projection") == nil)
        // Rows that are not implemented are tools too, and say so.
        let opening = try #require(catalog.tool(named: "agent_history_export"))
        #expect(!opening.row.isImplemented)
        #expect(opening.description.contains("Not callable in this build: pending-adapter (#404)"))
        let crs = try #require(catalog.tool(named: "projection_crs_set"))
        #expect(crs.row.isImplemented)
        // No control tool name is a row's.
        #expect(Set(ControlToolName.all).isDisjoint(with: catalog.names))
    }

    /// Reviewed RGB keys are indexed by scene ID. Only that dictionary
    /// needs JSON text, including inside a recipe role's acquisition plan.
    private static let catalogPreviewKeys: [(operation: String, field: String)] = [
        ("catalog.acquisition.run", "plan"),
        ("catalog.acquisition.run_paid", "plan"),
        ("catalog.recipe.run", "plan"),
        ("catalog.swiss.query", "request"),
        ("catalog.terrain.preview", "request"),
        ("catalog.transfer.retry", "plan"),
    ]

    /// Arguments containing JSON-text fallbacks that are not free-form `object` arguments (those,
    /// `x-shape` with no properties, always are, and a row adding one needs no change
    /// here). Each is a shape `SchemaBridge` or the SDK cannot type, recorded from the
    /// macOS 27.0 SDK; a change to this list is a reviewed change:
    ///
    /// - `prefixItems` tuples: `project.RampSpec` stops (`[number, colour]`) in
    ///   `style.raster.set style`, feature-id pairs in `host.context.set context`;
    /// - values of any JSON type (`{}` or `true` schemas): a constraint's `value`
    ///   (`agent.constraint.add record`, `agent.constraint.set patch`), a reference's
    ///   `target` (`agent.reference.query conversation_refs`), an eval recipe step's
    ///   `arguments` (`agent.eval_fixture.run recipe`, `agent.eval_task.check recipe`), a whole eval task
    ///   (`agent.eval_task.check task`), a change-set step's `arguments`, which are
    ///   another row's (`agent.changeset.begin steps`, #44, and both lists of
    ///   `agent.proposal.begin`, #501 and #912);
    /// - arrays of free-form objects: a terrain import's local sources
    ///   (`terrain.layer.import sources`, #328) and a catalog refresh's column
    ///   mapping overrides (`catalog.refresh.apply mapping`, #360), and locator
    ///   indicators (`art.node.set extent_indicators`, #887);
    /// - A print review's finding evidence and remedy arguments contain arbitrary JSON
    ///   (`export.preset.run review`). The review still has typed surrounding fields.
    /// - a keyed map: in `page.tree.remove disposition`, only the retarget action's
    ///   `targets` dictionary (assignment ID to replacement artwork UUID) is JSON text.
    /// - Clipboard payloads contain keyed assets and frame and legend overrides.
    ///   These dictionaries fall back individually inside the typed payload.
    /// - Local edits have layer-specific attribute dictionaries in create,
    ///   set_attributes and merge. The edit and its review stay typed.
    /// - Raster preparation reports carry class legend tuples of code, color
    ///   and label. Only the classes array needs JSON text.
    /// - Sheet reviews carry inferred field names and policies as tuples.
    ///   Only the inferred array needs JSON text.
    ///
    /// - Reader profile density enumerates four integers. Only density needs JSON
    ///   text because the SDK only supports string enumerations.
    ///
    /// Typed surrounding fields remain available when one nested field falls back.
    /// Every other `$defs` tree, the terrain pipeline, node and input unions, the vector
    /// style and `project.Bbox` included, is accepted by `GenerationSchema(root:dependencies:)`.
    static let pinnedRefusals: [String] = ([
        "agent.changeset.begin steps",
        "agent.constraint.add record",
        "agent.constraint.set patch",
        "agent.eval_fixture.run recipe",
        "agent.eval_task.check recipe",
        "agent.eval_task.check task",
        "agent.proposal.begin alternative_steps",
        "agent.proposal.begin steps",
        "agent.reference.query conversation_refs",
        "art.clipboard.apply payload",
        "art.node.set extent_indicators",
        "catalog.refresh.apply mapping",
        "data.editable.apply review",
        "data.editable.preview request",
        "data.raster.apply report",
        "data.sheet.apply report",
        "export.preset.run review",
        "host.context.set context",
        "layer.style.set_patch patch",
        "page.tree.remove disposition",
        "publish.profile.set profile",
        "style.raster.set style",
        "terrain.layer.import sources",
        "terrain.source.set sources",
        "terrain.source_conflict.list sources",
    ] + catalogPreviewKeys.map { $0.operation + " " + $0.field }).sorted()

    @Test func theFallbackListIsPinned() throws {
        let engine = Engine()
        let manifest = try Self.currentManifest(from: engine)
        let turn = TurnContext(runID: UUID(), startingRevision: engine.currentRevision())
        let catalog = try ToolCatalog(manifest: manifest, invoker: engine, turn: turn)
        let actual = catalog.fallbacks.map { "\($0.operationID) \($0.argument)" }.sorted()
        for fallback in catalog.fallbacks.sorted(by: { ($0.operationID, $0.argument) < ($1.operationID, $1.argument) }) {
            print("fallback: \(fallback.operationID) \(fallback.argument): \(fallback.reason)")
        }
        // Every free-form object argument of the manifest is a fallback, for that reason.
        let objects = Set(manifest.rows.flatMap { row in
            row.arguments.filter { $0.type == "object" }.map { "\(row.id) \($0.name)" }
        })
        #expect(objects.count >= 8)
        #expect(objects.isSubset(of: Set(actual)))
        for fallback in catalog.fallbacks where objects.contains("\(fallback.operationID) \(fallback.argument)") {
            #expect(fallback.reason.contains("a free-form object"), "\(fallback.operationID) \(fallback.argument)")
        }
        // Everything else is pinned.
        #expect(actual.filter { !objects.contains($0) } == Self.pinnedRefusals)
        let clipboard = try #require(catalog.tool(named: "art_clipboard_apply"))
        #expect(!clipboard.bridged.jsonTextProperties.contains("payload"))
        #expect(clipboard.bridged.nestedJSONTextSchemas["payload"]?.isEmpty == false)
        let reviewedExport = try #require(catalog.tool(named: "export_preset_run"))
        #expect(!reviewedExport.bridged.jsonTextProperties.contains("review"))
        #expect(reviewedExport.bridged.nestedJSONTextSchemas["review"]?.isEmpty == false)
        try checkCatalogPreviewKeys(catalog)
        try checkEditableDictionaries(catalog)
        try checkRasterLegendClasses(catalog)
        try checkInferredSheetColumns(catalog)
        try checkPublishDensity(catalog)
        // The SDK can still type the disposition and its action. Only the dictionary
        // with keys from this particular page's dependency report needs decoding.
        let removal = try #require(catalog.tool(named: "page_tree_remove"))
        #expect(!removal.bridged.jsonTextProperties.contains("disposition"))
        func arguments(_ disposition: JSONValue) -> String {
            JSONValue.object(["page_id": .string("00000000-0000-4000-8000-000000000001"),
                              "disposition": disposition]).jsonText
        }
        let remove = arguments(.object(["action": .string("remove")]))
        #expect(ArgumentNormalizer.normalize(remove, bridged: removal.bridged) == .arguments(remove))
        let targets = JSONValue.object(["00000000-0000-4000-8000-000000000002":
                                        .string("00000000-0000-4000-8000-000000000003")])
        let retarget = arguments(.object(["action": .string("retarget"), "targets": .string(targets.jsonText)]))
        let resolved = arguments(.object(["action": .string("retarget"), "targets": targets]))
        #expect(ArgumentNormalizer.normalize(retarget, bridged: removal.bridged) == .arguments(resolved))
        for fallback in catalog.fallbacks {
            let tool = try #require(catalog.tool(named: CapabilityManifest.toolName(for: fallback.operationID)))
            #expect(tool.bridged.jsonTextProperties.contains(fallback.argument)
                || tool.bridged.nestedJSONTextSchemas[fallback.argument]?.isEmpty == false)
        }
    }

    private func checkCatalogPreviewKeys(_ catalog: ToolCatalog) throws {
        let keys = JSONValue.object(["scene-1": .array([.string("red"), .string("green"), .string("blue")])])
        for (operation, field) in Self.catalogPreviewKeys {
            let tool = try #require(catalog.tool(named: CapabilityManifest.toolName(for: operation)))
            #expect(!tool.bridged.jsonTextProperties.contains(field))
            #expect(tool.bridged.nestedJSONTextSchemas[field]?.count == 1)
            let recipe = operation == "catalog.recipe.run"
            func input(_ value: JSONValue) -> String {
                let selection = JSONValue.object(["scenes": .array([]), "preview_keys": value])
                let options = JSONValue.object(["imagery": .object(["selection": selection])])
                let plan = JSONValue.object(["service_options": options])
                let role = JSONValue.object(["plan": plan])
                let payload: JSONValue = recipe ? .object(["roles": .array([role])]) : plan
                return JSONValue.object([field: payload]).jsonText
            }
            let expected = input(keys)
            for text in [expected, input(.string(keys.jsonText))] {
                #expect(ArgumentNormalizer.normalize(text, bridged: tool.bridged) == .arguments(expected))
            }
            let invalid = ArgumentNormalizer.normalize(input(.string("{")), bridged: tool.bridged)
            guard case .invalid(let problems) = invalid else {
                Issue.record("Malformed preview keys accepted by \(operation)")
                continue
            }
            let prefix = recipe ? "/plan/roles/0/plan" : "/\(field)"
            #expect(problems.first?.path == prefix + "/service_options/imagery/selection/preview_keys")
            #expect(problems.first?.code == "invalid_json")
        }
    }

    private func checkPublishDensity(_ catalog: ToolCatalog) throws {
        let tool = try #require(catalog.tool(named: "publish_profile_set"))
        #expect(!tool.bridged.jsonTextProperties.contains("profile"))
        #expect(tool.bridged.nestedJSONTextSchemas["profile"]?.count == 1)
        func input(_ density: JSONValue) -> String {
            let settings = JSONValue.object(["density": density, "quality": .string("high")])
            let destination = JSONValue.object(["reader_map": settings])
            return JSONValue.object(["profile": .object(["destination": destination])]).jsonText
        }
        for density: Int64 in [6, 9, 12, 18] {
            let expected = input(.integer(density))
            for text in [expected, input(.string(String(density)))] {
                #expect(ArgumentNormalizer.normalize(text, bridged: tool.bridged) == .arguments(expected))
            }
        }
        let invalid = ArgumentNormalizer.normalize(input(.string("[")), bridged: tool.bridged)
        guard case .invalid(let problems) = invalid else {
            Issue.record("Malformed publish density JSON accepted")
            return
        }
        #expect(problems.first?.path == "/profile/destination/reader_map/density")
        #expect(problems.first?.code == "invalid_json")
    }

    private func checkRasterLegendClasses(_ catalog: ToolCatalog) throws {
        let tool = try #require(catalog.tool(named: "data_raster_apply"))
        #expect(!tool.bridged.jsonTextProperties.contains("report"))
        #expect(tool.bridged.nestedJSONTextSchemas["report"]?.count == 1)
        let classes = JSONValue.array([
            .array([.integer(10), .string("#006400"), .string("Tree cover")]),
            .array([.integer(80), .string("#0064c8"), .string("Permanent water bodies")])
        ])
        func input(_ value: JSONValue) -> String {
            let legend = JSONValue.object(["dataset_id": .string("worldcover.map-2021-v200"), "classes": value])
            let recipe = JSONValue.object(["class_legend": legend])
            return JSONValue.object(["report": .object(["revision": .integer(1), "recipe": recipe])]).jsonText
        }
        let expected = input(classes)
        for text in [expected, input(.string(classes.jsonText))] {
            #expect(ArgumentNormalizer.normalize(text, bridged: tool.bridged) == .arguments(expected))
        }
        let invalid = ArgumentNormalizer.normalize(input(.string("[")), bridged: tool.bridged)
        guard case .invalid(let problems) = invalid else {
            Issue.record("Malformed raster legend JSON accepted")
            return
        }
        #expect(problems.first?.path == "/report/recipe/class_legend/classes")
        #expect(problems.first?.code == "invalid_json")
    }

    private func checkInferredSheetColumns(_ catalog: ToolCatalog) throws {
        let tool = try #require(catalog.tool(named: "data_sheet_apply"))
        #expect(!tool.bridged.jsonTextProperties.contains("report"))
        #expect(tool.bridged.nestedJSONTextSchemas["report"]?.isEmpty == false)
        let columns = JSONValue.array([.array([.string("station code"), .string("text")])])
        func input(_ value: JSONValue) -> String {
            JSONValue.object(["report": .object(["revision": .integer(1), "inferred": value])]).jsonText
        }
        let expected = input(columns)
        for text in [expected, input(.string(columns.jsonText))] {
            #expect(ArgumentNormalizer.normalize(text, bridged: tool.bridged) == .arguments(expected))
        }
        let invalid = ArgumentNormalizer.normalize(input(.string("[")), bridged: tool.bridged)
        guard case .invalid(let problems) = invalid else {
            Issue.record("Malformed inferred-column JSON accepted")
            return
        }
        #expect(problems.first?.path == "/report/inferred" && problems.first?.code == "invalid_json")
    }

    private func checkEditableDictionaries(_ catalog: ToolCatalog) throws {
        let id = JSONValue.string("00000000-0000-4000-8000-000000000002")
        let attributes = JSONValue.object(["code": .string("001"), "name": .null])
        for (toolName, field) in [("data_editable_preview", "request"), ("data_editable_apply", "review")] {
            let tool = try #require(catalog.tool(named: toolName))
            #expect(!tool.bridged.jsonTextProperties.contains(field))
            #expect(tool.bridged.nestedJSONTextSchemas[field]?.isEmpty == false)
            func input(_ value: JSONValue) -> String {
                let edit = JSONValue.object(["action": .string("set_attributes"), "id": id, "values": value])
                let request = JSONValue.object(["expected_revision": .integer(3), "edit": edit])
                let payload: JSONValue = field == "review" ? .object(["request": request]) : request
                return JSONValue.object(["layer_id": id, field: payload]).jsonText
            }
            let expected = input(attributes)
            for text in [expected, input(.string(attributes.jsonText))] {
                #expect(ArgumentNormalizer.normalize(text, bridged: tool.bridged) == .arguments(expected))
            }
            let invalid = ArgumentNormalizer.normalize(input(.string("{")), bridged: tool.bridged)
            guard case .invalid(let problems) = invalid else {
                Issue.record("Malformed attribute JSON accepted by \(toolName)")
                continue
            }
            let path = field == "review" ? "/review/request/edit/values" : "/request/edit/values"
            #expect(problems.first?.path == path && problems.first?.code == "invalid_json")
        }
    }

    @Test func aManifestRowAddedLaterNeedsNoSwiftChange() throws {
        // A row and a field this build has never heard of.
        let json = #"""
            {"operations": [{"id": "map.future.thing", "version": 3, "domain": "map", "kind": "action",
              "summary": "Something a later issue adds.", "arguments": [
                {"name": "amount", "type": "number", "unit": "fraction", "required": true, "doc": "How much."}],
              "result": {"type": "boolean"}, "availability": {"state": "pending-adapter", "owner": "#999"},
              "effect": "reversible_edit", "prerequisites": [], "cancellable": false, "undoable": true,
              "brand_new_field": {"x": 1}}]}
            """#
        let schema = #"""
            {"argument_schema": {"type": "object", "additionalProperties": false, "required": ["amount"],
              "properties": {"amount": {"type": "number", "minimum": 0, "maximum": 1, "x-unit": "fraction",
                                        "description": "How much."}}}}
            """#
        let invoker = ScriptedInvoker(manifestJSON: json, schemas: ["map.future.thing": schema])
        let (catalog, _) = try BridgeFixtures.catalog(invoker: invoker)
        let tool = try #require(catalog.tool(named: "map_future_thing"))
        #expect(tool.row.version == 3)
        #expect(catalog.fallbacks.isEmpty)
        // An unknown domain is presented by the control phase.
        #expect(ToolPhase.phase(forDomain: "map") == .control)
    }
}
