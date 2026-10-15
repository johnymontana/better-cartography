// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// Versioned, data-only IPC for the production macOS runner (#331).
/// Executable/model locations come from explicit host configuration, never a tool.
public enum HeadlessRequest: Sendable, Equatable {
    public static let version: Int64 = 1
    public static let maxLineBytes = 1 << 20

    case start(taskID: String, package: String, outputDirectory: String, limits: JSONValue)
    case turn(index: Int, value: JSONValue)
    case stop
    case finish

    public static func decode(_ data: Data) throws -> HeadlessRequest {
        guard data.count <= maxLineBytes else { throw HeadlessProtocolError.lineTooLarge }
        guard let text = String(data: data, encoding: .utf8),
              let object = try JSONValue.parse(text).objectValue else {
            throw HeadlessProtocolError.invalidJSON
        }
        guard object["protocol"] == .integer(version) else { throw HeadlessProtocolError.unsupportedVersion }
        switch object["type"]?.stringValue {
        case "start":
            try requireKeys(object, allowed: ["protocol", "type", "task_id", "package", "out_dir", "limits"])
            guard let id = object["task_id"]?.stringValue, !id.isEmpty, id.utf8.count <= 128,
                  id.utf8.allSatisfy({ ($0 >= 97 && $0 <= 122) || ($0 >= 48 && $0 <= 57) || $0 == 45 }),
                  let package = object["package"]?.stringValue, isAbsolutePath(package),
                  let out = object["out_dir"]?.stringValue, isAbsolutePath(out),
                  let limits = object["limits"], limits.objectValue != nil else {
                throw HeadlessProtocolError.invalidStart
            }
            return .start(taskID: id, package: package, outputDirectory: out, limits: limits)
        case "turn":
            try requireKeys(object, allowed: ["protocol", "type", "index", "turn"])
            guard case .integer(let index) = object["index"], index >= 0, index < 1_000,
                  let value = object["turn"], value.objectValue != nil else {
                throw HeadlessProtocolError.invalidTurn
            }
            return .turn(index: Int(index), value: value)
        case "stop":
            try requireKeys(object, allowed: ["protocol", "type"])
            return .stop
        case "finish":
            try requireKeys(object, allowed: ["protocol", "type"])
            return .finish
        default: throw HeadlessProtocolError.unknownMessage
        }
    }

    private static func requireKeys(_ object: [String: JSONValue], allowed: Set<String>) throws {
        guard Set(object.keys).isSubset(of: allowed) else { throw HeadlessProtocolError.unknownField }
    }

    private static func isAbsolutePath(_ value: String) -> Bool {
        value.hasPrefix("/") && !value.utf8.contains(0) && value.utf8.count <= 4_096
    }
}

public enum HeadlessProtocolError: Error, Sendable, Equatable {
    case invalidJSON, unsupportedVersion, unknownMessage, unknownField
    case invalidStart, invalidTurn, lineTooLarge, chunkTooLarge, truncatedLine, queueOverflow, outputLimit
}

/// Read stdin in bounded chunks; a peer cannot allocate an unbounded unterminated
/// line. EOF with a partial record is an error, never an implicit successful finish.
public struct HeadlessJSONLFramer: Sendable {
    private var pending = Data()
    public init() {}

    public mutating func append(_ chunk: Data) throws -> [Data] {
        guard chunk.count <= 64 * 1_024 else { throw HeadlessProtocolError.chunkTooLarge }
        var lines: [Data] = []
        var start = chunk.startIndex
        for position in chunk.indices where chunk[position] == 10 {
            let end = position
            guard pending.count + chunk.distance(from: start, to: end) <= HeadlessRequest.maxLineBytes else {
                throw HeadlessProtocolError.lineTooLarge
            }
            pending.append(chunk[start..<end])
            if pending.last == 13 { pending.removeLast() }
            lines.append(pending)
            pending = Data()
            start = chunk.index(after: position)
        }
        guard pending.count + chunk.distance(from: start, to: chunk.endIndex) <= HeadlessRequest.maxLineBytes else {
            throw HeadlessProtocolError.lineTooLarge
        }
        pending.append(chunk[start..<chunk.endIndex])
        return lines
    }

    public func finish() throws {
        guard pending.isEmpty else { throw HeadlessProtocolError.truncatedLine }
    }
}

/// Every answer carries its version. Public logs omit raw prompts, generated text
/// and argument/result bodies; private local artifact recording is an explicit choice.
public struct HeadlessMessage: Sendable, Equatable {
    public let type: String
    public let fields: [String: JSONValue]
    public init(type: String, fields: [String: JSONValue] = [:]) {
        self.type = type
        self.fields = fields
    }
    public var jsonLine: String {
        var object = fields
        object["protocol"] = .integer(HeadlessRequest.version)
        object["type"] = .string(type)
        return JSONValue.object(object).jsonText + "\n"
    }
}
