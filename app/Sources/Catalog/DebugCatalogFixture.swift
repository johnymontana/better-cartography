// Better Cartography — proprietary, see app/LICENSE.
#if DEBUG
import CartoEngine
import Foundation

/// Debug builds only: the loopback catalog fixture (#336) for native QA of
/// the network-job pill and job card before #52's Catalog workspace exists.
///
///     Better Cartography --catalog-fixture-url http://127.0.0.1:8765 [--catalog-fixture-add] <map.bcarto>
///
/// `--catalog-fixture-url` adds the fixture provider (`fixture.places`,
/// served by `scripts/catalog-fixture-serve.py`) to each document's catalog
/// through `Engine.setCatalogFixtureBaseUrl`. `--catalog-fixture-add` also
/// starts Add to Map once per opened document: it plans `fixture.places`
/// for the map extent and runs that exact plan through
/// `Engine.catalogAcquisitionRun`, the call #52's Add button makes. Only a
/// loopback http URL is accepted; nothing here contacts another host. The
/// acquisition itself, its checks and its job are the engine's.
enum DebugCatalogFixture {
    enum FixtureError: LocalizedError {
        case invalid(String)
        var errorDescription: String? {
            switch self { case .invalid(let reason): "Invalid catalog fixture launch argument: \(reason)." }
        }
    }
    static let urlArgument = "--catalog-fixture-url"
    /// `--place-search-stub`: place search answers from `StubPlaceSearch`
    /// (Jackson WY, MS and TN) and contacts nothing, for a reproducible
    /// board 04 screenshot (#56).
    static let placeStubArgument = "--place-search-stub"
    static var usesPlaceSearchStub: Bool { CommandLine.arguments.contains(placeStubArgument) }
    static let addArgument = "--catalog-fixture-add"

    struct Configuration: Equatable {
        let baseURL: String
        let add: Bool
    }

    /// The process's configuration, validated once (main checks it before
    /// any document opens).
    static let current = Result<Configuration?, any Error> { try load(arguments: CommandLine.arguments) }

    static func load(arguments: [String]) throws -> Configuration? {
        let matches = arguments.indices.filter { arguments[$0] == urlArgument }
        let add = arguments.contains(addArgument)
        guard matches.count <= 1 else { throw FixtureError.invalid("\(urlArgument) is repeated") }
        guard let index = matches.first else {
            if add { throw FixtureError.invalid("\(addArgument) needs \(urlArgument)") }
            return nil
        }
        guard index + 1 < arguments.count, !arguments[index + 1].hasPrefix("--") else {
            throw FixtureError.invalid("\(urlArgument) needs a loopback URL such as http://127.0.0.1:8765")
        }
        let value = arguments[index + 1]
        guard let url = URL(string: value), url.scheme == "http",
              let host = url.host(), ["127.0.0.1", "localhost", "::1"].contains(host),
              url.user == nil, url.password == nil, url.query == nil else {
            throw FixtureError.invalid("the fixture URL must be http on 127.0.0.1, localhost or ::1")
        }
        return Configuration(baseURL: value, add: add)
    }

    /// The plan request #52 sends for the fixture's places over the map extent.
    static let planRequest = #"{"dataset_id":"fixture.places","area":{"kind":"map_extent"},"clip":true}"#

    /// Point `engine`'s catalog at the fixture and, when asked, start Add to
    /// Map. Called once per document window; failures are logged, not shown.
    @MainActor static func apply(to engine: Engine) {
        guard case .success(let configuration?) = current else { return }
        do {
            try engine.setCatalogFixtureBaseUrl(url: configuration.baseURL)
        } catch {
            NSLog("Catalog fixture: %@", String(describing: error))
            return
        }
        guard configuration.add else { return }
        // After the window's first layout, which may move the view (a new
        // revision): plan then, and plan again if the plan went stale.
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) {
            DispatchQueue.global(qos: .userInitiated).async { startAdd(engine: engine, attempts: 3) }
        }
    }

    private static func startAdd(engine: Engine, attempts: Int) {
        do {
            let planJSON = try engine.catalogPlan(requestJson: planRequest)
            guard let plan = try JSONSerialization.jsonObject(with: Data(planJSON.utf8)) as? [String: Any],
                  let planID = plan["plan_id"] as? String else {
                NSLog("Catalog fixture: the plan has no id")
                return
            }
            let job = try engine.catalogAcquisitionRun(planJson: planJSON, idempotencyKey: planID)
            NSLog("Catalog fixture: Add to Map started job %@", job)
        } catch {
            let message = String(describing: error)
            if attempts > 1, message.contains("stale plan") {
                Thread.sleep(forTimeInterval: 0.5)
                startAdd(engine: engine, attempts: attempts - 1)
            } else {
                NSLog("Catalog fixture: Add to Map refused: %@", message)
            }
        }
    }
}
#endif
