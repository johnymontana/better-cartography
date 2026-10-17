// Better Cartography — proprietary, see app/LICENSE.
import Foundation

public enum ToolCatalogError: Error, Equatable {
    /// Two rows (or a row and a control tool) would get this tool name, so a call could
    /// reach the wrong operation.
    case duplicateName(String)
    /// The engine could not describe a row its manifest lists, or described it without a
    /// parsable `argument_schema` object.
    case unknownOperation(String)
}

/// One `ManifestTool` per manifest row (#502), unavailable and host-only rows included,
/// so a call answers `unavailable` honestly. Adding a row to the Rust registry adds a
/// tool here with no Swift change.
public struct ToolCatalog: Sendable {
    public let manifest: CapabilityManifest
    public let tools: [String: ManifestTool]
    /// Tool names in manifest order.
    public let names: [String]
    /// Arguments containing whole or nested JSON-text fallback, and why.
    public let fallbacks: [(operationID: String, argument: String, reason: String)]

    public init(manifest: CapabilityManifest, invoker: any CapabilityInvoker, turn: TurnContext) throws {
        var tools: [String: ManifestTool] = [:]
        var names: [String] = []
        var fallbacks: [(operationID: String, argument: String, reason: String)] = []
        let reserved = Set(ControlToolName.all + [SkillToolName.read])
        for row in manifest.rows {
            let name = row.toolName
            guard tools[name] == nil, !reserved.contains(name) else { throw ToolCatalogError.duplicateName(name) }
            let description: String
            do {
                description = try invoker.describeCapability(id: row.id)
            } catch {
                throw ToolCatalogError.unknownOperation(row.id)
            }
            // A description without an `argument_schema` object is an engine bug: say so,
            // never bridge it as a row without arguments (#564).
            guard let schema = (try? JSONValue.parse(description))?["argument_schema"], case .object = schema else {
                throw ToolCatalogError.unknownOperation(row.id)
            }
            // Never refused for its shape: the last fallback is every argument as JSON text.
            let bridged = try SchemaBridge.generationSchema(argumentSchema: schema, row: row)
            fallbacks += bridged.fallbacks.map { (row.id, $0.argument, $0.reason) }
            tools[name] = ManifestTool(row: row, bridged: bridged, invoker: invoker, turn: turn)
            names.append(name)
        }
        self.manifest = manifest
        self.tools = tools
        self.names = names
        self.fallbacks = fallbacks
    }

    public func tool(named name: String) -> ManifestTool? { tools[name] }

    /// Tool names cited in `text` (backticked lower-case snake_case words, as the Rust
    /// test `cited_tool_names` reads skills and eval tasks) that neither a manifest row
    /// nor a control tool has, sorted. A skill citing one would send the model to a tool
    /// that does not exist.
    public func validateReferences(in text: String) -> [String] {
        let known = Set(names).union(ControlToolName.all + [SkillToolName.read])
        var unresolved = Self.citedToolNames(in: text).filter { !known.contains($0) }
        for line in text.split(separator: "\n") {
            let line = line.trimmingCharacters(in: .whitespaces)
            guard line.hasPrefix("tools:") else { continue }
            let raw = String(line.dropFirst("tools:".count)).trimmingCharacters(in: .whitespaces)
            guard let ids = try? JSONDecoder().decode([String].self, from: Data(raw.utf8)) else {
                unresolved.insert("invalid tools front matter"); continue
            }
            unresolved.formUnion(ids.filter { manifest.row(id: $0)?.isImplemented != true })
        }
        return unresolved.sorted()
    }

    static func citedToolNames(in text: String) -> Set<String> {
        let pieces = text.split(separator: "`", omittingEmptySubsequences: false)
        var found: Set<String> = []
        for (index, piece) in pieces.enumerated() where index % 2 == 1 {
            let word = String(piece)
            guard word.contains("_"), let first = word.unicodeScalars.first, ("a"..."z").contains(first),
                  word.unicodeScalars.allSatisfy({ ("a"..."z").contains($0) || ("0"..."9").contains($0) || $0 == "_" })
            else { continue }
            found.insert(word)
        }
        return found
    }
}
