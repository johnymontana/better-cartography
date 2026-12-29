// Better Cartography — proprietary, see app/LICENSE.
import Testing
@testable import CartoAgent

struct MapBriefRequestTests {
    @Test func creationRequests() {
        for prompt in ["Make an A4 visitor map for families", "A4 visitor map",
                       "Can you make this a one-page visitor map?",
                       "Turn this into a trail map", "Map population", "Create a population density map"] {
            #expect(MapBriefRequest.recognizes(prompt), "\(prompt)")
        }
    }

    @Test func inspectionsAndEditsKeepTheirUsualRouting() {
        for prompt in ["Make the map fit this window", "Make this map easier to read",
                       "Rename the layer to “Map population”", "Export an A4 visitor map",
                       "Which layers does the visitor map use?", "Make the map background blue"] {
            #expect(!MapBriefRequest.recognizes(prompt), "\(prompt)")
        }
    }

    @Test func onlyExplicitPreferencesBelongToTheUser() {
        let prompt = "Make an A4 visitor map of Grand Teton for families. Keep the lake labels."
        let request = MapBriefRequest(humanRequest: prompt)
        #expect(request.original == prompt)
        #expect(request.audience == "Families")
        #expect(request.medium == "A4")
        #expect(request.area == "Grand Teton")
        #expect(request.purpose == "Visitor map")
        #expect(request.constraints == "Keep the lake labels")
        #expect(request.orientation == nil)
        #expect(request.question == nil)
        let unknown = MapBriefRequest(humanRequest: "Make a landscape map for children")
        #expect(unknown.area.isEmpty)
        #expect(unknown.orientation == "Landscape")
    }

    @Test func populationNeedsOneMeaningfulChoice() {
        var request = MapBriefRequest(humanRequest: "Map population")
        #expect(request.question != nil)
        #expect(request.measure == nil)
        #expect(MapBriefRequest.Measure.answer("Both") == nil)
        request.measure = MapBriefRequest.Measure.answer(" Density ")
        #expect(request.question == nil)
        #expect(request.measure == .density)
        #expect(MapBriefRequest(humanRequest: "Map population totals").measure == .totals)
        #expect(MapBriefRequest(humanRequest: "Map population density").measure == .density)
        #expect(MapBriefRequest(humanRequest: "Map population totals or density").question != nil)
    }
}
