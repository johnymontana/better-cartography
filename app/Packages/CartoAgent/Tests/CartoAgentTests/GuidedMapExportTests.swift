// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Testing
@testable import CartoAgent

struct GuidedMapExportTests {
    @Test func resolvesOnlyUserDimensionsAndMapOutput() throws {
        let text = "Save what I see as an 800 × 1000 PNG"
        #expect(SkillDiscovery.choose(text) == .playbook("export"))
        #expect(GuidedMapExport.intent(text) == "png")
        let size = try #require(GuidedMapExport.dimensions(SkillDiscovery.intent(text), svg: false))
        #expect(size.width == 800 && size.height == 1000 && !size.physical)
        #expect(GuidedMapExport.dimensions("210 x 297 mm", svg: true)?.physical == true)
        #expect(GuidedMapExport.dimensions("800 x 1000 pixel svg", svg: true) == nil)
        #expect(GuidedMapExport.dimensions("200 × 300 pt", svg: false) == nil)
        #expect(GuidedMapExport.intent("Export this layout as PNG") == nil)
        #expect(GuidedMapExport.intent("Save the project named ‘PNG’") == nil)
        #expect(GuidedMapExport.intent("Export only a layer named ‘PNG’") == nil)
    }

    @Test func oneDestinationSizeAndExtentStayBoundToTheRevision() throws {
        let json = #"{"path":"/reviewed.png","format":"png","width":800,"height":1000,"dpi":144,"extent_mode":"all_layers"}"#
        let args = try JSONValue.parse(json)
        let step = WorkflowRunStep.mapImage(revision: 8, operation: "export.raster.run", arguments: args)
        #expect(step.admits("export.raster.run", arguments: json, revision: 8))
        #expect(!step.admits("export.raster.run", arguments: json, revision: 9))
        #expect(!step.admits("export.svg.run", arguments: json, revision: 8))
        for (key, value) in ["path": JSONValue.string("/other.png"), "height": .integer(999),
                             "extent_mode": .string("current_view"), "world_file": .bool(true),
                             "terrain_layer": .string("relief-only"), "transparent": .bool(true)] {
            var changed = try #require(args.objectValue)
            changed[key] = value
            #expect(!step.admits("export.raster.run", arguments: JSONValue.object(changed).jsonText, revision: 8))
        }
    }
}
