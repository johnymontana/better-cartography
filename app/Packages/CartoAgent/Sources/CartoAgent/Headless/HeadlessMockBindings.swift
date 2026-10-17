// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation

/// Explicit-mock fixture arguments only. Actual providers never construct this
/// adapter; reading identities here neither invokes a model tool nor grants it
/// authority. Every resolved call still traverses the ordinary runner/engine.
actor HeadlessMockBindings {
    private let engine: Engine
    private let documentID: String
    private var aliases: [String: String] = [:]
    private let ambiguous: Set<String>

    init(engine: Engine) {
        self.engine = engine
        self.documentID = engine.documentId()
        let grouped = Dictionary(grouping: engine.listLayers(), by: \.name)
        self.ambiguous = Set(grouped.filter { $0.value.count != 1 }.keys)
        self.aliases = grouped.compactMapValues { $0.count == 1 ? $0.first?.id : nil }
    }

    func resolve(_ argumentsJSON: String) throws -> String {
        guard engine.documentId() == documentID else { throw BindingError.documentChanged }
        let layers = engine.listLayers()
        let liveIDs = Set(layers.map(\.id))
        let names = Dictionary(grouping: layers, by: \.name).mapValues { $0.map(\.id) }
        let value = try JSONValue.parse(argumentsJSON)
        return try replace(value, names: names, liveIDs: liveIDs).jsonText
    }

    private func replace(_ value: JSONValue, names: [String: [String]], liveIDs: Set<String>) throws -> JSONValue {
        switch value {
        case .string("$document"): return .string(documentID)
        case .string(let marker) where marker.hasPrefix("$layer:"):
            let name = String(marker.dropFirst(7))
            guard !name.isEmpty, !ambiguous.contains(name) else { throw BindingError.ambiguousLayer(name) }
            if let id = aliases[name] {
                guard liveIDs.contains(id) else { throw BindingError.missingLayer(name) }
                return .string(id)
            }
            guard let matches = names[name], !matches.isEmpty else { throw BindingError.missingLayer(name) }
            guard matches.count == 1, let id = matches.first else { throw BindingError.ambiguousLayer(name) }
            aliases[name] = id
            return .string(id)
        case .array(let values): return .array(try values.map { try replace($0, names: names, liveIDs: liveIDs) })
        case .object(let fields): return .object(try fields.mapValues { try replace($0, names: names, liveIDs: liveIDs) })
        default: return value
        }
    }

    enum BindingError: Error, LocalizedError {
        case documentChanged, missingLayer(String), ambiguousLayer(String)
        var errorDescription: String? {
            switch self {
            case .documentChanged: "Explicit mock binding belongs to another document; start a fresh case."
            case .missingLayer(let name): "Explicit mock layer reference is missing or deleted: \(name.prefix(128))."
            case .ambiguousLayer(let name): "Explicit mock layer reference must name one unique layer: \(name.prefix(128))."
            }
        }
    }
}
