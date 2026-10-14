// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import CoreGraphics
import Foundation
import FoundationModels
import ImageIO
import Testing
@testable import CartoAgent

/// #603: scripted tool content, the real session and the exact typed records the
/// native inspector reads/writes. Real-model and running-inspector evidence are separate.
struct NativeStyleRoundTripTests {
    struct Fixture {
        let directory: TemporaryDirectory
        let engine: Engine
        let layer: LayerSummary
        let other: LayerSummary
        let catalog: ToolCatalog
        let turn: TurnContext

        init() throws {
            directory = try TemporaryDirectory()
            let source = directory.url.appending(path: "squares.geojson")
            try Self.squares.write(to: source, atomically: true, encoding: .utf8)
            engine = Engine()
            layer = try engine.importVector(path: source.path, name: "Places")
            other = try engine.importVector(path: source.path, name: "Other Places")
            let pin = directory.url.appending(path: "pin.svg")
            try ##"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><rect width="4" height="4" fill="#ff8800"/></svg>"##
                .write(to: pin, atomically: true, encoding: .utf8)
            let tile = directory.url.appending(path: "tile.png")
            let destination = try #require(CGImageDestinationCreateWithURL(tile as CFURL, "public.png" as CFString, 1, nil))
            CGImageDestinationAddImage(destination, try Fixtures.image(), nil)
            try #require(CGImageDestinationFinalize(destination))
            let pinName = try engine.importAsset(path: pin.path)
            let tileName = try engine.importAsset(path: tile.path)
            let style = Self.complexStyle(pin: pinName, tile: tileName)
            for id in [layer.id, other.id] {
                let changed = try engine.setStyle(layerId: id, json: style)
                try #require(changed)
                for (feature, value) in Self.overrides {
                    let overridden = try engine.setLabelOverride(layerId: id, featureId: feature, labelOverride: value)
                    try #require(overridden)
                }
            }
            _ = try engine.setLayerLocked(id: other.id, locked: true)
            (catalog, turn) = try BridgeFixtures.catalog(invoker: engine)
        }

        static let squares = #"""
            {"type":"FeatureCollection","features":[
              {"type":"Feature","properties":{"name":"a","pop":30},"geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}},
              {"type":"Feature","properties":{"name":"b","pop":5},"geometry":{"type":"Polygon","coordinates":[[[2,0],[3,0],[3,1],[2,1],[2,0]]]}},
              {"type":"Feature","properties":{"name":"c","pop":15},"geometry":{"type":"Polygon","coordinates":[[[4,0],[5,0],[5,1],[4,1],[4,0]]]}}
            ]}
            """#

        static let overrides: [(Int64, LabelOverride)] = [
            (0, LabelOverride(position: MapPoint(x: 0.5, y: 0.25), rotationDeg: nil, hidden: false, text: nil)),
            (1, LabelOverride(position: nil, rotationDeg: 30, hidden: false, text: "Bee")),
            (2, LabelOverride(position: nil, rotationDeg: nil, hidden: true, text: nil)),
        ]

        static func complexStyle(pin: String, tile: String) -> String {
            #"""
            {"symbol_levels": true, "obstacle": "outline", "generalize": false, "rules": [
              {"name": "big", "filter": "pop > 10", "min_scale": 1, "max_scale": 1000000, "symbol": {"layers": [
                {"type": "fill", "color": {"sql": "CASE WHEN pop > 20 THEN '#ff0000' ELSE '#00ff00' END"}},
                {"type": "stroke", "color": "#333333", "width": 0.5, "dash": [2, 1], "cap": "round", "join": "bevel",
                 "offset": 0.25, "smooth": 1, "arrows": {"start": true, "end": true, "size": 3, "closed": false}}]}},
              {"name": "small", "filter": "pop <= 10", "symbol": {"layers": [
                {"type": "fill", "color": "#90caf9", "gradient": {"kind": {"type": "linear", "angle_deg": 90},
                  "stops": [{"offset": 0, "color": "#bbdefb"}, {"offset": 1, "color": "#1e88e5"}]}},
                {"type": "stroke", "color": "#000000", "width": {"sql": "pop / 10.0"}}]}},
              {"name": "symbols", "symbol": {"layers": [
                {"type": "hatch", "color": "#607d8b", "width": 0.5, "spacing": 4, "angle_deg": 45, "cross": true, "background": "#eeeeee"},
                {"type": "pattern", "asset": "\#(tile)", "scale": 1.5, "opacity": 0.25},
                {"type": "marker", "shape": "circle", "size": 4, "fill": "#37474f", "rotation": {"sql": "pop"},
                  "placement": {"type": "interval", "spacing": 18, "align": true, "offset": 3}, "offset": 0.5, "smooth": 1,
                  "stroke": {"color": "#ffffff", "width": 0.75, "dash": [2, 1], "cap": "square", "join": "round"}},
                {"type": "svg_marker", "asset": "\#(pin)", "size": 8, "rotation": 15, "placement": {"type": "vertices"},
                  "offset": 0.25, "smooth": 1, "fill": "#ff8800", "stroke": "#333333"},
                {"type": "label", "text": {"sql": "name"}, "size": 9, "color": "#212121", "priority": {"sql": "pop"},
                  "font": {"family": "Helvetica", "weight": 700, "italic": true}, "halo": {"color": "#ffffff", "width": 1.25},
                  "placement": {"type": "point", "offset": 3, "leader": 12, "leader_color": "#112233", "leader_width": 0.75}}]}}
            ]}
            """#
        }

        func generated(_ name: String, arguments: JSONValue) async throws -> OutcomeRepresentation {
            try await #require(catalog.tool(named: name)).call(arguments: try GeneratedContent(json: arguments.jsonText))
        }

        func get() async throws -> JSONValue {
            try await Self.style(from: generated("layer_style_get", arguments: .object(["layer_id": .string(layer.id)])))
        }

        static func style(from output: OutcomeRepresentation) throws -> JSONValue {
            guard case .success(_, let result, _) = output.outcome else {
                Issue.record("expected a style, got \(output.text)")
                throw CocoaError(.coderReadCorrupt)
            }
            return result
        }

        func patch() async throws -> OutcomeRepresentation {
            try await generated("layer_style_set_patch", arguments: .object([
                "layer_id": .string(layer.id),
                "patch": .array([.object(["op": .string("replace"), "path": .string("/rules/0/symbol/layers/1/width"),
                                          "value": .integer(3)])]),
            ]))
        }
    }

    static func allTags(_ style: JSONValue) -> Set<String> {
        Set((style["rules"]?.arrayValue ?? []).flatMap { rule in
            (rule["symbol"]?["layers"]?.arrayValue ?? []).compactMap { $0["type"]?.stringValue }
        })
    }

    @Test func getSetAndNativeTypedRecordsPreserveEveryVariantUnchanged() async throws {
        let f = try Fixture()
        let beforeText = try f.engine.getStyle(layerId: f.layer.id)
        let before = try JSONValue.parse(beforeText)
        let overrides = try f.engine.labelOverrides(layerId: f.layer.id)
        let revision = f.engine.revision()
        #expect(Self.allTags(before) == ["fill", "hatch", "pattern", "stroke", "marker", "svg_marker", "label"])
        let read = try await f.get()
        #expect(read == before)
        let set = try await f.generated("layer_style_set", arguments: .object(["layer_id": .string(f.layer.id), "style": read]))
        #expect(set.outcome == .unchanged(revision: revision), "\(set.text)")
        let native = try f.engine.styleRules(layerId: f.layer.id)
        #expect(try !f.engine.setStyleRules(layerId: f.layer.id, rules: native))
        #expect(try f.engine.styleRules(layerId: f.layer.id) == native)
        #expect(try f.engine.getStyle(layerId: f.layer.id) == beforeText)
        #expect(try f.engine.labelOverrides(layerId: f.layer.id) == overrides)
        #expect(try await f.get() == before)
        #expect(f.engine.revision() == revision && f.turn.lastKnownRevision == revision)
    }

    @Test func oneFieldPatchPreservesEveryOtherPropertyAndManualOverride() async throws {
        let f = try Fixture()
        let before = try await f.get()
        let beforeText = try f.engine.getStyle(layerId: f.layer.id)
        let other = try f.engine.getStyle(layerId: f.other.id)
        let overrides = try f.engine.labelOverrides(layerId: f.layer.id)
        let revision = f.engine.revision()
        let patch = try await f.patch()
        #expect(patch.outcome.tag == "success", "\(patch.text)")
        #expect(f.engine.revision() == revision + 1)
        let afterText = try f.engine.getStyle(layerId: f.layer.id)
        #expect(afterText.components(separatedBy: #""width": 3.0"#).count == 2)
        #expect(afterText.replacingOccurrences(of: #""width": 3.0"#, with: #""width": 0.5"#) == beforeText,
                "byte-for-byte comparison proves every other property survives")
        let after = try await f.get()
        #expect(after["rules"]?.arrayValue?.first?["symbol"]?["layers"]?.arrayValue?[1]["width"] == .integer(3))
        let native = try f.engine.styleRules(layerId: f.layer.id)
        #expect(try !f.engine.setStyleRules(layerId: f.layer.id, rules: native))
        #expect(try await f.get() == after)
        #expect(try f.engine.labelOverrides(layerId: f.layer.id) == overrides)
        #expect(try f.engine.getStyle(layerId: f.other.id) == other)
        _ = try f.engine.undo()
        #expect(try await f.get() == before)
        #expect(try f.engine.labelOverrides(layerId: f.layer.id) == overrides)
    }

    @Test func nativePackageReopenPreservesTheAgentEditedStyleAndAssets() async throws {
        let f = try Fixture()
        #expect(try await f.patch().outcome.tag == "success")
        let edited = try await f.get()
        let labels = try f.engine.labelOverrides(layerId: f.layer.id)
        let native = try f.engine.styleRules(layerId: f.layer.id)
        let package = f.directory.url.appending(path: "roundtrip.bcarto")
        try f.engine.savePackage(path: package.path)
        let reopened = Engine()
        try reopened.openPackage(path: package.path)
        #expect(try reopened.styleRules(layerId: f.layer.id) == native)
        #expect(try reopened.labelOverrides(layerId: f.layer.id) == labels)
        #expect(reopened.listAssets().count == 2)
        let (catalog, _) = try BridgeFixtures.catalog(invoker: reopened)
        let tool = try #require(catalog.tool(named: "layer_style_get"))
        let read = try await tool.call(arguments: try GeneratedContent(json: #"{"layer_id":"\#(f.layer.id)"}"#))
        #expect(try Fixture.style(from: read) == edited)
        // Opt-in artifact for the separate running-app walkthrough; default tests
        // write only inside their temporary directory.
        if let path = ProcessInfo.processInfo.environment["CARTO_STYLE_ROUNDTRIP_FIXTURE_PATH"] {
            try f.engine.savePackage(path: path)
        }
    }
}
