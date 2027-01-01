// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing

@MainActor @Suite(.serialized)
struct StudioProviderTests {
    @Test func neverRepeatCredentialMaterialInDisclosures() {
        for address in ["https://name:private-value@example.org/imagery", "https://example.org/img?token=private-value",
                        "https://example.org/img#private-value", "https://example.org/wfs?x-api-key=private-value",
                        "https://example.org/a b?token=private-value", "https://example.org/wfs?private-value",
                        "https://example.org/token=private-value/{z}/{x}/{y}.png",
                        "https://firms.modaps.eosdis.nasa.gov/api/area/csv/private-value/world",
                        "https://example.org/api%252Fcountry%252Fgeojson%252Fprivate-value%252FUSA",
                        "https://example.org/%3Fkey%3Dprivate-value"] {
            for route in [StudioEndpoint.Route.service, .archive, .raster, .terms, .tiles] {
                let check = StudioEndpoint(address, route: route)
                #expect(!check.allowed)
                let input = StudioEndpoint.publicInput(address, route: route)
                #expect(!input.contains("private-value"))
                #expect(!StudioEndpoint(input, route: route).allowed)
                #expect(!check.provider.contains("private-value"))
                #expect(check.problem?.contains("private-value") == false)
            }
        }
    }

    @Test func changingTheAddressInvalidatesInspectionImmediatelyAndDropsPrivateInput() {
        let review = CatalogSourceReview()
        review.url = "https://example.org/wfs?SERVICE=WFS&REQUEST=GetCapabilities"
        #expect(review.endpoint.allowed)
        let ticket = ServiceDescribeControl()
        review.control = ticket
        review.query = "stations"
        review.selected = ["first"]
        review.url = "https://example.org/new?token=private-value"
        #expect(ticket.isCancelled() && review.control == nil)
        #expect(review.selected.isEmpty && review.query.isEmpty)
        #expect(review.url == StudioEndpoint.rejected && !review.endpoint.allowed)
    }

    @Test func localAndNetworkRequestsHaveDifferentDestinations() {
        let local = StudioEndpoint("/tmp/Alpine places.pmtiles", route: .archive)
        #expect(local.allowed && local.isLocal)
        #expect(!StudioEndpoint("/tmp/Alpine places.pmtiles", route: .raster).allowed)
        let template = "https://tiles{s}.example.org/{z}/{x}/{y}.png"
        #expect(!StudioEndpoint(template, route: .tiles).allowed)
        #expect(StudioEndpoint(template, route: .tiles, subdomains: ["b", "c"]).provider == "tilesb.example.org")
        #expect(!StudioEndpoint(template, route: .tiles, subdomains: ["x@example.org"]).allowed)
        let typing = "https://example.org/wfs?SERVICE=WFS&REQUEST=GetCapabilities"
        for end in typing.indices {
            let draft = String(typing[...end])
            #expect(StudioEndpoint.publicInput(draft, route: .service) == draft)
        }
        #expect(!StudioEndpoint.failure("https://example.org/403.tif").contains("Access denied"))
        let service = StudioEndpoint("https://example.org/wfs?SERVICE=WFS&REQUEST=GetCapabilities", route: .service)
        #expect(service.allowed && service.provider == "example.org")
        #expect(StudioEndpoint("http://127.0.0.1:8080/ogc", route: .service).allowed)
        #expect(!StudioEndpoint("http://example.org/ogc", route: .service).allowed)
        #expect(StudioEndpoint("https://a.example.org/{z}/{x}/{-y}.png", route: .tiles).allowed)
        #expect(!StudioEndpoint("https://example.org/tiles", route: .tiles).allowed)
        #expect(!StudioEndpoint("file:///tmp/remote.tif", route: .raster).allowed)
        #expect(!StudioEndpoint("https://", route: .service).allowed)
        #expect(StudioEndpoint("", route: .terms).allowed)
    }

    @Test func failureMessagesAreActionableWithoutEchoingServerText() {
        let cases = [("HTTP 403", "access"), ("HTTP 429", "limit"), ("invalid URL", "address"),
                     ("network is offline", "offline"), ("opaque server details", "request"),
                     ("this service needs sign-in", "access"), ("networking is denied", "offline")]
        for (reason, word) in cases {
            let message = StudioEndpoint.failure(reason + " private-value")
            #expect(message.localizedCaseInsensitiveContains(word))
            #expect(!message.contains("private-value"))
        }
    }
}
