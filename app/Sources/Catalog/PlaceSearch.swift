// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import CoreLocation
import Foundation
import MapKit
import Observation
import SwiftUI

// Find a place by name (#56, CAT-02 "place result"; board 04 area control and
// callout 5). The one network request the catalog makes before Add to Map:
// user-initiated (Enter or Search, never per keystroke), to Apple through
// MapKit, carrying only the typed text: no map region, project data or
// assistant prompt. The Assistant can only inspect local place IDs. A chosen
// candidate becomes `CatalogAreaKind.place` (the engine freezes its lon/lat
// bounds) or, from Go to Place, one Undo step that frames it on the map.

/// One place a search found: what the candidate list shows (name, type,
/// region, extent) and the lon/lat bounds a plan freezes.
struct PlaceCandidate: Identifiable, Equatable, Hashable, Sendable {
    /// `MKMapItem.identifier?.rawValue`, else `"<title>|<lat>,<lon>"`.
    let id: String
    /// "Jackson, WY": the name with its disambiguating context.
    let title: String
    /// "City", "Park", "Place".
    let kind: String
    /// "Jackson, WY, United States".
    let region: String
    let bounds: CatalogGeographicBounds
    /// The extent is a box around the place's location, not Apple's region.
    let extentIsApproximate: Bool

    /// "-110.80°…-110.72°, 43.45°…43.51°", with "approximate" when it is.
    var extentText: String {
        let b = bounds
        let text = "\(CatalogText.degrees(b.west))…\(CatalogText.degrees(b.east)), "
            + "\(CatalogText.degrees(b.south))…\(CatalogText.degrees(b.north))"
        return extentIsApproximate ? "\(text) · approximate" : text
    }
}

/// Why a place search gave no list. Never a reason to ask another service.
enum PlaceSearchError: Error, Equatable, Sendable {
    case offline, throttled, failed(String)

    var message: String {
        switch self {
        case .offline: "Place search unavailable offline"
        case .throttled: "Apple Maps is busy; try again shortly"
        case .failed(let message): message
        }
    }
}

/// A place lookup: the typed text in, candidates out. Implementations send
/// nothing but `text`.
protocol PlaceSearching: Sendable {
    func search(_ text: String) async throws -> [PlaceCandidate]
}

// MARK: MapKit

/// Apple Maps through `MKLocalSearch`: no credentials, no region (the
/// request never carries the map's area), addresses and points of interest.
struct MapKitPlaceSearch: PlaceSearching {
    /// The disclosed destination.
    static let destination = "Apple Maps"
    /// The fallback extent's half-size when Apple gives no region.
    static let approximateCityRadius = 5_000.0
    static let approximatePointRadius = 500.0

    func search(_ text: String) async throws -> [PlaceCandidate] {
        try await Self.run(text)
    }

    @MainActor private static func run(_ text: String) async throws -> [PlaceCandidate] {
        // Only the typed text: `region` is left unset on purpose (#56).
        let request = MKLocalSearch.Request(naturalLanguageQuery: text)
        request.resultTypes = [.address, .pointOfInterest]
        do {
            let response = try await MKLocalSearch(request: request).start()
            return response.mapItems.map(candidate)
        } catch {
            if let mapped = mapError(error) { throw mapped }
            return []
        }
    }

    @MainActor private static func candidate(_ item: MKMapItem) -> PlaceCandidate {
        let representations = item.addressRepresentations
        let name = item.name
        let isCity = name != nil && name == representations?.cityName
        let title = (isCity ? representations?.cityWithContext : nil) ?? name
            ?? representations?.cityWithContext ?? "Unnamed place"
        let region = representations?.cityWithContext(.full) ?? item.address?.shortAddress ?? ""
        let kind = item.pointOfInterestCategory.map { categoryName($0.rawValue) } ?? (isCity ? "City" : "Place")
        let coordinate = item.location.coordinate
        let bounds: CatalogGeographicBounds
        let approximate: Bool
        if let circle = appleRegion(of: item) {
            bounds = Self.bounds(latitude: circle.latitude, longitude: circle.longitude, radiusMeters: circle.radius)
            approximate = false
        } else {
            let radius = item.pointOfInterestCategory == nil ? approximateCityRadius : approximatePointRadius
            bounds = Self.bounds(latitude: coordinate.latitude, longitude: coordinate.longitude, radiusMeters: radius)
            approximate = true
        }
        let id = item.identifier?.rawValue ?? "\(title)|\(coordinate.latitude),\(coordinate.longitude)"
        return PlaceCandidate(id: id, title: title, kind: kind, region: region, bounds: bounds,
                              extentIsApproximate: approximate)
    }

    /// The region Apple gives a result, as a circle. The macOS 27 SDK
    /// deprecates `MKMapItem.placemark` and offers no per-item region in its
    /// place (`location`, `address` and `addressRepresentations` are points
    /// and text), so this one read stays on the deprecated placemark until
    /// MapKit has a replacement. When it is missing the caller falls back to
    /// a box it labels "approximate", never presented as Apple's.
    @MainActor private static func appleRegion(of item: MKMapItem) -> (latitude: Double, longitude: Double, radius: Double)? {
        guard let circle = item.placemark.region as? CLCircularRegion, circle.radius > 0 else { return nil }
        return (circle.center.latitude, circle.center.longitude, circle.radius)
    }

    /// A circle as the lon/lat rectangle around it, clamped to the world.
    nonisolated static func bounds(latitude: Double, longitude: Double, radiusMeters: Double) -> CatalogGeographicBounds {
        let metresPerDegree = 111_320.0
        let dLat = radiusMeters / metresPerDegree
        let dLon = radiusMeters / (metresPerDegree * max(cos(latitude * .pi / 180), 0.01))
        return CatalogGeographicBounds(west: max(longitude - dLon, -180), south: max(latitude - dLat, -90),
                                       east: min(longitude + dLon, 180), north: min(latitude + dLat, 90))
    }

    /// "MKPOICategoryNationalPark" as "National Park".
    nonisolated static func categoryName(_ raw: String) -> String {
        let word = raw.hasPrefix("MKPOICategory") ? String(raw.dropFirst("MKPOICategory".count)) : raw
        var out = ""
        for character in word {
            if character.isUppercase, !out.isEmpty { out.append(" ") }
            out.append(character)
        }
        return out.isEmpty ? "Place" : out
    }

    /// What a MapKit failure means to the user; `nil` for "no such place",
    /// which is an empty list. Offline is a server failure or a lost,
    /// missing or refused connection, however MapKit wraps it.
    nonisolated static func mapError(_ error: any Error) -> PlaceSearchError? {
        let error = error as NSError
        let offlineCodes: Set<Int> = [NSURLErrorNotConnectedToInternet, NSURLErrorNetworkConnectionLost,
                                      NSURLErrorCannotFindHost, NSURLErrorCannotConnectToHost,
                                      NSURLErrorTimedOut, NSURLErrorDataNotAllowed]
        var chain: NSError? = error
        while let current = chain {
            if current.domain == NSURLErrorDomain, offlineCodes.contains(current.code) { return .offline }
            chain = current.userInfo[NSUnderlyingErrorKey] as? NSError
        }
        if error.domain == MKErrorDomain {
            switch UInt(error.code) {
            case MKError.Code.serverFailure.rawValue: return .offline
            case MKError.Code.loadingThrottled.rawValue: return .throttled
            case MKError.Code.placemarkNotFound.rawValue: return nil
            default: break
            }
        }
        return .failed(error.localizedDescription)
    }
}

// MARK: Stub

/// Canned candidates, for tests and the debug screenshot fixture: never
/// contacts anything.
struct StubPlaceSearch: PlaceSearching {
    var results: @Sendable (String) -> [PlaceCandidate]
    var failure: PlaceSearchError?

    init(failure: PlaceSearchError? = nil, results: @escaping @Sendable (String) -> [PlaceCandidate] = Self.jacksons) {
        self.failure = failure; self.results = results
    }

    func search(_ text: String) async throws -> [PlaceCandidate] {
        if let failure { throw failure }
        return results(text)
    }

    /// Jackson, Wyoming, Mississippi and Tennessee, for any text naming
    /// "jackson"; nothing otherwise.
    static let jacksons: @Sendable (String) -> [PlaceCandidate] = { text in
        guard text.localizedCaseInsensitiveContains("jackson") else { return [] }
        return [
            PlaceCandidate(id: "stub.jackson-wy", title: "Jackson, WY", kind: "City", region: "Jackson, WY, United States",
                           bounds: CatalogGeographicBounds(west: -110.80, south: 43.45, east: -110.72, north: 43.51),
                           extentIsApproximate: false),
            PlaceCandidate(id: "stub.jackson-ms", title: "Jackson, MS", kind: "City", region: "Jackson, MS, United States",
                           bounds: CatalogGeographicBounds(west: -90.33, south: 32.20, east: -90.07, north: 32.43),
                           extentIsApproximate: false),
            PlaceCandidate(id: "stub.jackson-tn", title: "Jackson, TN", kind: "City", region: "Jackson, TN, United States",
                           bounds: CatalogGeographicBounds(west: -88.93, south: 35.56, east: -88.71, north: 35.72),
                           extentIsApproximate: false),
        ]
    }
}

// MARK: Model

/// The place search popover's state. `search()` is its only call into the
/// service, run from Enter or the Search button: typing sends nothing, and
/// empty text does nothing.
@MainActor @Observable
final class PlaceSearchModel {
    enum State: Equatable { case idle, searching, results([PlaceCandidate]), empty, failed(String) }

    static let searchingText = "Searching Apple Maps…"
    static let emptyText = "No places found"
    static let footnote = "Searching sends the name you type to Apple Maps."

    var query = "" {
        didSet {
            guard query != oldValue else { return }
            sequence &+= 1
            task?.cancel()
            state = .idle
        }
    }
    private(set) var state: State = .idle
    @ObservationIgnored private let service: any PlaceSearching
    @ObservationIgnored private var sequence: UInt64 = 0
    @ObservationIgnored private var task: Task<Void, Never>?

    init(service: any PlaceSearching = PlaceSearchModel.defaultService) { self.service = service }

    /// Apple Maps; in a debug build launched with `--place-search-stub`, the
    /// stub's three Jacksons (a reproducible screenshot, no network).
    static var defaultService: any PlaceSearching {
        #if DEBUG
        if DebugCatalogFixture.usesPlaceSearchStub { return StubPlaceSearch() }
        #endif
        return MapKitPlaceSearch()
    }

    func search() {
        let text = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        sequence &+= 1
        let current = sequence
        state = .searching
        let service = service
        task = Task { [weak self] in
            let next: State
            do {
                let found = try await service.search(text)
                next = found.isEmpty ? .empty : .results(found)
            } catch let error as PlaceSearchError {
                next = .failed(error.message)
            } catch {
                next = .failed(error.localizedDescription)
            }
            guard let self, current == self.sequence else { return }
            self.state = next
        }
    }

    /// Wait for the latest search to apply, for tests.
    func settle() async { await task?.value }
}

// MARK: Views

/// The search field, candidate list and disclosure: the Area picker's
/// "Place…" and View › Go to Place… show it.
@MainActor
struct PlaceSearchPopover: View {
    @State private var model: PlaceSearchModel
    let onChoose: (PlaceCandidate) -> Void
    @FocusState private var focused: Bool

    init(model: PlaceSearchModel = PlaceSearchModel(), onChoose: @escaping (PlaceCandidate) -> Void) {
        _model = State(initialValue: model); self.onChoose = onChoose
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                TextField("Place name, e.g. Jackson", text: $model.query)
                    .textFieldStyle(.roundedBorder)
                    .focused($focused)
                    .onSubmit { model.search() }
                Button("Search") { model.search() }
                    .disabled(model.query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
            content
            Label(PlaceSearchModel.footnote, systemImage: "network")
                .font(.caption).foregroundStyle(.secondary)
        }
        .padding(12)
        .frame(width: 340)
        .onAppear { focused = true }
    }

    @ViewBuilder private var content: some View {
        switch model.state {
        case .idle:
            EmptyView()
        case .searching:
            HStack(spacing: 6) { ProgressView().controlSize(.small); Text(PlaceSearchModel.searchingText) }
                .font(.callout).foregroundStyle(.secondary)
        case .empty:
            Text(PlaceSearchModel.emptyText).font(.callout).foregroundStyle(.secondary)
        case .failed(let message):
            Label(message, systemImage: "wifi.exclamationmark").font(.callout).foregroundStyle(.secondary)
        case .results(let candidates):
            ScrollView {
                VStack(alignment: .leading, spacing: 2) {
                    ForEach(candidates) { candidate in
                        Button { onChoose(candidate) } label: { PlaceCandidateRow(candidate: candidate) }
                            .buttonStyle(.plain)
                    }
                }
            }
            .frame(maxHeight: 260)
        }
    }
}

extension PlaceSearchPopover {
    /// The popover's content for AppKit hosts (the canvas's Go to Place).
    static func controller(onChoose: @escaping (PlaceCandidate) -> Void) -> NSViewController {
        NSHostingController(rootView: PlaceSearchPopover(onChoose: onChoose))
    }
}

/// Name, type, region and extent of one candidate.
struct PlaceCandidateRow: View {
    let candidate: PlaceCandidate

    var body: some View {
        HStack(alignment: .top, spacing: 8) {
            Image(systemName: candidate.kind == "City" ? "building.2" : "mappin.and.ellipse")
                .foregroundStyle(.tint).frame(width: 18).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(candidate.title).fontWeight(.medium)
                Text("\(candidate.kind) · \(candidate.region)").font(.caption).foregroundStyle(.secondary)
                Text(candidate.extentText).font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
            }
            Spacer(minLength: 0)
        }
        .padding(.vertical, 5).padding(.horizontal, 6)
        .contentShape(.rect)
        .accessibilityElement(children: .combine)
        .accessibilityHint("Uses this place's extent")
    }
}

// MARK: Go to Place

extension MapDocument {
    /// Go to Place: frame `candidate` on a canvas of `canvasSize` points as
    /// one Undo step, "Go to “<title>”", the way the canvas commits a pan.
    /// The engine maps the lon/lat bounds into the map CRS; a place beyond
    /// the projection is refused and nothing changes.
    func goToPlace(_ candidate: PlaceCandidate, canvasSize: CGSize) throws {
        guard !proposalModel.hasComparison else {
            throw EngineError.Failed(message: "Close the assistant's comparison before going to a place")
        }
        let b = candidate.bounds
        guard let extent = try engine.mapExtentOfLonlat(bounds: LonLatBounds(west: b.west, south: b.south, east: b.east, north: b.north)) else {
            throw EngineError.Failed(message: "“\(candidate.title)” lies beyond the edge of the map projection")
        }
        let fitted = fitViewExtent(extent: extent, width: Double(max(canvasSize.width, 1)), height: Double(max(canvasSize.height, 1)))
        let admission = try beginNativeEngineEdit()
        defer { admission.finish() }
        try engine.setViewExtent(extent: fitted)
        registerEngineUndo(actionName: "Go to “\(candidate.title)”")
        changed()
    }
}
