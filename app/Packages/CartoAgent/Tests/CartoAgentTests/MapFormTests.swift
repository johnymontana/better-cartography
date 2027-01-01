// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

struct MapFormTests {
    private let request = "I have neighborhood boundaries, total housing units and vacant units. What kind of map should I make for renters?"

    private func data(_ geometry: String = "POLYGON") throws -> MapForm.Source {
        let columns = try JSONValue.parse(#"[{"name":"district_id","data_type":"INTEGER"},{"name":"units","data_type":"BIGINT"},{"name":"vacant","data_type":"INTEGER"},{"name":"tenure","data_type":"VARCHAR"},{"name":"duration","data_type":"INTERVAL"}]"#)
        var reads: [String] = []
        let form = try MapForm.inspect(layerID: "districts", revision: 4) { id, args in
            reads.append(id)
            switch id {
            case "host.selection.get":
                return try .parse(#"{"selected_layer_ids":["districts"],"stale":[],"revision":4}"#)
            case "layer.tree.list":
                return try .parse(#"[{"id":"districts","name":"Districts","kind":"vector"}]"#)
            case "data.layer.describe":
                #expect(args["layer_id"] == .string("districts"))
                return .object(["geometry_type": .string(geometry), "columns": columns])
            case "style.thematic.list":
                #expect(args["layer_id"] == .string("districts"))
                return .object(["fields": columns, "starters": try .parse(#"[{"geometry":"point"},{"geometry":"polygon"}]"#),
                                "palettes": try .parse(#"[{"kind":"qualitative"}]"#)])
            default: throw CocoaError(.coderInvalidValue)
            }
        }
        #expect(reads == ["host.selection.get", "layer.tree.list", "data.layer.describe", "style.thematic.list"])
        guard case .ready(let source) = form else { throw CocoaError(.coderInvalidValue) }
        return source
    }

    @Test func sameFieldsNeedDifferentGeometriesAndExplicitConfirmation() throws {
        let regions = try data()
        #expect(regions.numeric == ["units", "vacant"])
        let points = try data("POINT")
        let ratio = MapForm.Choice(measure: .share, value: "vacant", denominator: "units", units: "housing units")
        let totals = MapForm.Choice(measure: .total, value: "vacant", units: "homes")
        let fill = try regions.review(ratio, request: request).get()
        let circles = try points.review(totals, request: request).get()
        #expect(fill.skillID == "thematic-fill" && circles.skillID == "proportional-symbols")
        #expect(fill.expression.contains("vacant ÷ units") && circles.reason.contains("area"))
        #expect(throws: MapWorkflowPlan.Stop.self) { try regions.review(totals, request: request).get() }
        #expect(throws: MapWorkflowPlan.Stop.self) { try points.review(ratio, request: request).get() }
        for invalid in ["", "vacant", "district_id", "other"] {
            let missing = MapForm.Choice(measure: .share, value: "vacant", denominator: invalid, units: "homes")
            #expect(throws: MapWorkflowPlan.Stop.self) { try regions.review(missing, request: request).get() }
        }
        let categorical = MapForm.Choice(measure: .category, value: "tenure")
        #expect(try regions.review(categorical, request: request).get().skillID == "map-color")
        let explicit = "I want proportional circles. Which representation fits neighborhood density?"
        var density = MapForm.Choice(measure: .density, value: "units", units: "homes")
        #expect(throws: MapWorkflowPlan.Stop.self) { try regions.review(density, request: explicit).get() }
        density.changeDirection = true
        #expect(try regions.review(density, request: explicit).get().expression.contains("per km²"))
    }

    @Test func planRejectsChangedLayerAndRevisionAndKeepsDesignSeparate() throws {
        let brief = MapBriefRequest(humanRequest: request)
        #expect(MapBriefRequest.recognizes(request) && brief.planTarget == .mapForm && brief.audience == "Renters")
        #expect(SkillDiscovery.choose(request) == .playbook("map-form"))
        let explicit = "Shade districts by vacant units divided by all housing units"
        #expect(SkillDiscovery.choose(explicit) == .playbook("thematic-fill"))
        #expect(ThematicGoal.intent(explicit.lowercased()) == .rate)
        #expect(!MapBriefRequest.recognizes("Hide ‘Which map type works here?’"))
        let manifest = try CapabilityManifest.load(from: Engine())
        let decision = try data().review(.init(measure: .share, value: "vacant", denominator: "units", units: "homes"),
                                         request: request).get()
        func plan(_ layer: String, _ revision: UInt64) -> MapWorkflowPlan {
            .init(origin: .init(documentID: "map", incarnation: UUID(), conversationID: UUID(), originalEventID: 1,
                                revision: revision), target: .mapForm, request: brief,
                  bindings: [.layers([layer]), .measure(decision)], manifest: manifest, scope: .full)
        }
        let ready = plan("districts", 4)
        #expect(ready.steps.map(\.id) == [.measure, .mapForm])
        #expect(ready.steps.last?.skill?.id == "thematic-fill" && ready.steps.last?.mode == .review)
        #expect(plan("other", 4).stop != nil && plan("districts", 5).stop != nil)
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        _ = bridge.nextTurnTools(phase: .styleLabels, request: .init(text: request))
        for operation in ["style.thematic.apply", "layer.style.set", "agent.proposal.begin"] {
            let row = try #require(manifest.row(id: operation))
            #expect(bridge.turn.collaborationRefusal(row: row, argumentsJSON: "{}") != nil)
        }
    }
}
