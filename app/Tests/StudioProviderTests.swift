// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Testing

@MainActor @Suite(.serialized)
struct StudioProviderTests {
    @Test func neverRepeatCredentialMaterialInDisclosures() {
        for address in ["https://name:private-value@example.org/imagery", "https://example.org/img?token=private-value",
                        "https://example.org/img#private-value", "https://example.org/wfs?x-api-key=private-value",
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

    @Test func localAndNetworkRequestsHaveDifferentDestinations() {
        let local = StudioEndpoint("/tmp/Alpine places.pmtiles", route: .archive)
        #expect(local.allowed && local.isLocal)
        #expect(!StudioEndpoint("/tmp/Alpine places.pmtiles", route: .raster).allowed)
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
                     ("network is offline", "offline"), ("opaque server details", "request")]
        for (reason, word) in cases {
            let message = StudioEndpoint.failure(reason + " private-value")
            #expect(message.localizedCaseInsensitiveContains(word))
            #expect(!message.contains("private-value"))
        }
    }
}
