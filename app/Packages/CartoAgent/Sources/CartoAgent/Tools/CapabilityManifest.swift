// Better Cartography — proprietary, see app/LICENSE.
import Foundation

// The capability manifest as Swift reads it (#502, ADR 0012 "Registry ownership and
// invoke"). The Rust registry is the only list of operations: this is a lenient mirror
// of `schemas/capabilities.json`, decoded at runtime from `Engine.capabilitiesJson()`.
// Unknown keys are ignored, so rows and fields added by later issues never break it,
// and nothing here counts rows or names an operation.

/// One argument of a row, as the manifest lists it.
public struct ParameterRow: Decodable, Sendable, Equatable {
    public let name: String
    /// The manifest's value type: `layer_id`, `string`, `integer`, `number`, `json`, …
    public let type: String
    /// The unit name (`fraction`, `points`, `none`, …).
    public let unit: String
    public let required: Bool
    public let doc: String
    /// Preserve the registry's recursive array element descriptor, including ID
    /// arrays; goal grounding must not silently discard this manifest fact.
    public let of: JSONValue?

    public init(name: String, type: String, unit: String = "none", required: Bool, doc: String = "", of: JSONValue? = nil) {
        self.name = name
        self.type = type
        self.unit = unit
        self.required = required
        self.doc = doc
        self.of = of
    }

    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        name = try c.decode(String.self, forKey: .name)
        type = try c.decodeIfPresent(String.self, forKey: .type) ?? "json"
        unit = try c.decodeIfPresent(String.self, forKey: .unit) ?? "none"
        required = try c.decodeIfPresent(Bool.self, forKey: .required) ?? false
        doc = try c.decodeIfPresent(String.self, forKey: .doc) ?? ""
        of = try c.decodeIfPresent(JSONValue.self, forKey: .of)
    }

    enum CodingKeys: String, CodingKey { case name, type, unit, required, doc, of }
}

/// One operation of the manifest.
public struct CapabilityRow: Decodable, Sendable, Equatable {
    public struct Availability: Decodable, Sendable, Equatable {
        /// `implemented`, `pending-adapter`, `host-only` or `unavailable`.
        public let state: String
        public let owner: String?
        public let milestone: String?

        public init(state: String, owner: String? = nil, milestone: String? = nil) {
            self.state = state
            self.owner = owner
            self.milestone = milestone
        }
    }

    public let id: String
    public let version: Int
    public let domain: String
    /// `inspect`, `action` or `job`.
    public let kind: String
    public let summary: String
    public let arguments: [ParameterRow]
    public let result: JSONValue
    public let availability: Availability
    public let effect: String
    public let prerequisites: [String]
    public let cancellable: Bool
    public let undoable: Bool

    public init(id: String, version: Int = 1, domain: String, kind: String, summary: String,
                arguments: [ParameterRow] = [], result: JSONValue = .null,
                availability: Availability = Availability(state: "implemented"), effect: String = "inspect",
                prerequisites: [String] = [], cancellable: Bool = false, undoable: Bool = false) {
        self.id = id
        self.version = version
        self.domain = domain
        self.kind = kind
        self.summary = summary
        self.arguments = arguments
        self.result = result
        self.availability = availability
        self.effect = effect
        self.prerequisites = prerequisites
        self.cancellable = cancellable
        self.undoable = undoable
    }

    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        version = try c.decodeIfPresent(Int.self, forKey: .version) ?? 1
        domain = try c.decode(String.self, forKey: .domain)
        kind = try c.decode(String.self, forKey: .kind)
        summary = try c.decodeIfPresent(String.self, forKey: .summary) ?? ""
        arguments = try c.decodeIfPresent([ParameterRow].self, forKey: .arguments) ?? []
        result = try c.decodeIfPresent(JSONValue.self, forKey: .result) ?? .null
        availability = try c.decodeIfPresent(Availability.self, forKey: .availability) ?? Availability(state: "unavailable")
        effect = try c.decodeIfPresent(String.self, forKey: .effect) ?? "inspect"
        prerequisites = try c.decodeIfPresent([String].self, forKey: .prerequisites) ?? []
        cancellable = try c.decodeIfPresent(Bool.self, forKey: .cancellable) ?? false
        undoable = try c.decodeIfPresent(Bool.self, forKey: .undoable) ?? false
    }

    enum CodingKeys: String, CodingKey {
        case id, version, domain, kind, summary, arguments, result, availability, effect, prerequisites, cancellable, undoable
    }

    public var isImplemented: Bool { availability.state == "implemented" }

    /// The tool name the bridge gives this row.
    public var toolName: String { CapabilityManifest.toolName(for: id) }

    /// "pending-adapter (#326)", "unavailable (M3.5 #317)", "implemented".
    public var availabilityText: String {
        var text = availability.state
        let detail = [availability.owner, availability.milestone].compactMap { $0 }.joined(separator: ", ")
        if !detail.isEmpty { text += " (\(detail))" }
        return text
    }
}

public enum CapabilityManifestError: Error, Equatable {
    /// The manifest text is not the `{"operations": [...]}` document.
    case malformed(String)
}

/// The manifest's rows, in the registry's order.
public struct CapabilityManifest: Sendable {
    public let rows: [CapabilityRow]
    private let byID: [String: Int]
    private let byTool: [String: String]

    public init(rows: [CapabilityRow]) {
        self.rows = rows
        var byID: [String: Int] = [:]
        var byTool: [String: String] = [:]
        for (index, row) in rows.enumerated() {
            if byID[row.id] == nil { byID[row.id] = index }
            // The first row wins; `ToolCatalog` refuses duplicates outright.
            if byTool[row.toolName] == nil { byTool[row.toolName] = row.id }
        }
        self.byID = byID
        self.byTool = byTool
    }

    /// Decodes `capabilities.json` text (or a `capability.registry.list` result).
    public init(json: String) throws {
        struct Document: Decodable { let operations: [CapabilityRow] }
        do {
            self.init(rows: try JSONDecoder().decode(Document.self, from: Data(json.utf8)).operations)
        } catch {
            throw CapabilityManifestError.malformed(String(describing: error))
        }
    }

    public static func load(from invoker: any CapabilityInvoker) throws -> CapabilityManifest {
        try CapabilityManifest(json: invoker.capabilitiesJSON())
    }

    public func row(id: String) -> CapabilityRow? {
        byID[id].map { rows[$0] }
    }

    /// The tool name of an operation id: `layer.tree.list` → `layer_tree_list`. With
    /// `operationID(forTool:)` the only converter between the two (ADR 0012).
    public static func toolName(for id: String) -> String {
        id.replacingOccurrences(of: ".", with: "_")
    }

    /// The operation id a tool name stands for, nil for a name no row has.
    public func operationID(forTool name: String) -> String? {
        byTool[name]
    }
}
