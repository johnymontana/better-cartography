// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// A window takes one copy on creation. Defaults never broadcast layout to peers.
struct MapShellPreferences: Codable, Equatable {
    var version = 1
    var tab = MapInspectorTab.style
    var sidebarRequested = true
    var inspectorRequested = true
    var sidebarWidth: Double = 250
    var inspectorWidth: Double = 310
    var tableHeight: Double = 200

    func bounded(contentSize: CGSize) -> Self {
        var copy = self
        let available = max(0, Double(contentSize.width) - 320)
        copy.sidebarWidth = Self.bound(sidebarWidth, fallback: 250, lower: 220, upper: min(380, available))
        copy.inspectorWidth = Self.bound(inspectorWidth, fallback: 310, lower: 300, upper: min(480, available))
        copy.tableHeight = Self.bound(tableHeight, fallback: 200, lower: 160, upper: max(160, Double(contentSize.height) - 160))
        return copy
    }
    private static func bound(_ value: Double, fallback: Double, lower: Double, upper: Double) -> Double {
        min(max(value.isFinite ? value : fallback, lower), max(lower, upper))
    }
    static func decode(_ data: Data?) -> Self {
        guard let data, let value = try? JSONDecoder().decode(Self.self, from: data) else { return Self() }
        return value.bounded(contentSize: CGSize(width: 1280, height: 800))
    }
}

// Keep the pre-Studio v1 format, including "assistant" for the Chat tab.
// Recover compatible fields independently. Room and task state belong to
// the live window and must never redirect a newly opened document.
extension MapShellPreferences {
    init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        guard try fields.decode(Int.self, forKey: .version) == version else {
            throw DecodingError.dataCorruptedError(forKey: .version, in: fields,
                                                   debugDescription: "Unsupported window preferences")
        }
        tab = (try? fields.decode(MapInspectorTab.self, forKey: .tab)) ?? tab
        sidebarRequested = (try? fields.decode(Bool.self, forKey: .sidebarRequested)) ?? sidebarRequested
        inspectorRequested = (try? fields.decode(Bool.self, forKey: .inspectorRequested)) ?? inspectorRequested
        sidebarWidth = (try? fields.decode(Double.self, forKey: .sidebarWidth)) ?? sidebarWidth
        inspectorWidth = (try? fields.decode(Double.self, forKey: .inspectorWidth)) ?? inspectorWidth
        tableHeight = (try? fields.decode(Double.self, forKey: .tableHeight)) ?? tableHeight
    }
}

@MainActor
struct MapShellPreferencesStore {
    let defaults: UserDefaults
    static let key = "MapShell.preferences.v1"
    func load() -> MapShellPreferences { .decode(defaults.data(forKey: Self.key)) }
    func save(_ value: MapShellPreferences) {
        guard let data = try? JSONEncoder().encode(value) else { return }
        defaults.set(data, forKey: Self.key)
    }
}
