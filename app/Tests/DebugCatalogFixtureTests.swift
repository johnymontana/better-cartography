// Better Cartography — proprietary, see app/LICENSE.
#if DEBUG
import Testing

struct DebugCatalogFixtureTests {
    @Test func loopbackURLAndAddAreParsed() throws {
        #expect(try DebugCatalogFixture.load(arguments: ["app"]) == nil)
        let url = try DebugCatalogFixture.load(arguments: ["app", "--catalog-fixture-url", "http://127.0.0.1:8765"])
        #expect(url == .init(baseURL: "http://127.0.0.1:8765", add: false))
        let add = try DebugCatalogFixture.load(arguments: ["app", "--catalog-fixture-add",
                                                           "--catalog-fixture-url", "http://localhost:9000", "map.bcarto"])
        #expect(add == .init(baseURL: "http://localhost:9000", add: true))
    }

    @Test func onlyAOneLoopbackHTTPURLIsAccepted() {
        let invalid: [[String]] = [
            ["app", "--catalog-fixture-add"],
            ["app", "--catalog-fixture-url"],
            ["app", "--catalog-fixture-url", "--catalog-fixture-add"],
            ["app", "--catalog-fixture-url", "https://example.com"],
            ["app", "--catalog-fixture-url", "http://example.com:8765"],
            ["app", "--catalog-fixture-url", "http://user:secret@127.0.0.1:8765"],
            ["app", "--catalog-fixture-url", "file:///tmp"],
            ["app", "--catalog-fixture-url", "http://127.0.0.1:1", "--catalog-fixture-url", "http://127.0.0.1:2"],
        ]
        for arguments in invalid {
            #expect(throws: DebugCatalogFixture.FixtureError.self) { try DebugCatalogFixture.load(arguments: arguments) }
        }
    }
}
#endif
