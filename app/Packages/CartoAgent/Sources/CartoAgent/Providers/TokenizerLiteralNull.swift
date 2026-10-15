// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Jinja

/// mlx-swift-lm 3.32.3 emits Foundation NSNull in ToolCall.argumentsObject;
/// swift-jinja 2.5.1 Value(any:) does not accept NSNull. Use its public literal
/// null value at our existing actual tokenizer seam. Never omit or rewrite data.
/// Upstream swift-jinja 4588064a is Apache-2.0; no upstream code is copied here.
enum TokenizerLiteralNull {
    static func dictionary(_ value: [String: any Sendable]) -> [String: any Sendable] {
        value.mapValues(literal)
    }

    private static func literal(_ value: any Sendable) -> any Sendable {
        if value is NSNull { return Jinja.Value.null }
        if let object = value as? [String: any Sendable] { return dictionary(object) }
        if let array = value as? [any Sendable] { return array.map(literal) }
        return value
    }
}
