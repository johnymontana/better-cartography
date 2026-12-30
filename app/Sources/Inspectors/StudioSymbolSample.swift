// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

/// A rule is identified by its place and full value, never by its display
/// name. A transient request from a previous incarnation cannot paint here.
struct StudioSymbolSample: View {
    let engine: Engine
    let layerID: String
    let rule: StyleRule
    let position: Int
    let generation: Int
    let pending: Bool
    private struct Request: Equatable {
        let layerID: String
        let index: Int
        let generation: Int
        let rule: StyleRule
        let pending: Bool
    }

    private var request: Request {
        .init(layerID: layerID, index: position, generation: generation, rule: rule, pending: pending)
    }
    @State private var finished: Request?
    @State private var ink: NSImage?
    @State private var message = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            ZStack {
                RoundedRectangle(cornerRadius: 5)
                    .fill(Color.white)
                    .overlay(RoundedRectangle(cornerRadius: 5).strokeBorder(Color.black.opacity(0.14)))
                if finished == request, let ink {
                    Image(nsImage: ink).resizable().aspectRatio(contentMode: .fit)
                        .frame(maxWidth: 208, maxHeight: 32)
                        .accessibilityLabel("Composite symbol for \(rule.name), \(rule.layers.count) passes")
                } else {
                    Text(finished == request ? message : "Updating sample…")
                        .font(.caption).foregroundStyle(Color.black.opacity(0.72)).lineLimit(1)
                }
            }.frame(height: 36)
            Text("Fitted sample · SQL uses defaults")
                .font(.caption).foregroundStyle(.secondary)
                .help("The engine draws a sample shape on paper. Check data-driven values, label placement, filters and scale on the map.")
        }
        .task(id: request) {
            let target = request
            guard !target.pending, let index = UInt32(exactly: target.index) else { return }
            let renderer = engine
            do {
                try await Task.sleep(for: .milliseconds(55))
                let bytes = try await Task.detached(priority: .userInitiated) {
                    try renderer.symbolSamplePng(layerId: target.layerID, index: index, expected: target.rule)
                }.value
                guard !Task.isCancelled, request == target else { return }
                ink = bytes.flatMap { NSImage(data: $0) }
                message = rule.layers.isEmpty ? "No passes" : "Check placement on the map"
            } catch {
                guard !Task.isCancelled, request == target else { return }
                ink = nil
                message = "Sample unavailable"
            }
            finished = target
        }
    }
}

/// Supply the native Undo menu with a precise description when the change
/// is unambiguous. Keep one command and the complete typed style payload.
enum StudioStyleHistory {
    static func name(from previous: StyleRules, to next: StyleRules) -> String {
        if previous.rules.count != next.rules.count {
            return previous.rules.count < next.rules.count ? "Add Style Rule" : "Remove Style Rule"
        }
        guard previous.obstacle == next.obstacle, previous.generalize == next.generalize,
              previous.symbolLevels == next.symbolLevels else {
            return previous.rules == next.rules && previous.symbolLevels != next.symbolLevels
                ? "Change Symbol Levels" : "Change Drawing Options"
        }
        let changes = zip(previous.rules, next.rules).filter { $0 != $1 }
        guard changes.count == 1, let (before, after) = changes.first else {
            return sameElements(previous.rules, next.rules) ? "Reorder Style Rules" : "Change Style"
        }
        if before.layers == after.layers {
            let scales = before.minScale != after.minScale || before.maxScale != after.maxScale
            let properties = [before.name != after.name, before.filter != after.filter, scales]
            guard properties.filter({ $0 }).count == 1 else { return "Change Style Rule" }
            if before.name != after.name { return "Rename Style Rule" }
            if before.filter != after.filter { return "Change Rule Filter" }
            return "Change Rule Scales"
        }
        guard before.name == after.name, before.filter == after.filter, before.minScale == after.minScale,
              before.maxScale == after.maxScale else { return "Change Style" }
        if before.layers.count != after.layers.count {
            return before.layers.count < after.layers.count ? "Add Symbol Layer" : "Remove Symbol Layer"
        }
        if sameElements(before.layers, after.layers) { return "Reorder Symbol Layers" }
        let passes = zip(before.layers, after.layers).filter { $0 != $1 }
        guard passes.count == 1, let (left, right) = passes.first else { return "Change Symbol Layers" }
        if case let .stroke(a) = left, case let .stroke(b) = right {
            var modified = a
            modified.dash = b.dash
            if modified == b { return "Change Stroke Dash" }
            modified = a
            modified.offset = b.offset
            if modified == b { return "Change Stroke Offset" }
            modified = a
            modified.width = b.width
            if modified == b { return "Change Stroke Width" }
            modified = a
            modified.color = b.color
            if modified == b { return "Change Stroke Color" }
        }
        return "Change \(right.title)"
    }

    private static func sameElements<Value: Hashable>(_ lhs: [Value], _ rhs: [Value]) -> Bool {
        lhs.count == rhs.count &&
            Dictionary(grouping: lhs, by: { $0 }).mapValues(\.count) ==
            Dictionary(grouping: rhs, by: { $0 }).mapValues(\.count)
    }
}

/// Beside each stack, so order is available without a drag or context menu.
struct StudioOrderButtons: View {
    let noun: String
    let count: Int
    let selection: Int?
    let move: (IndexSet, Int) -> Void

    var body: some View {
        HStack(spacing: 6) {
            if let selection, (0..<count).contains(selection) {
                let row = count - 1 - selection
                Text("\(selection + 1) of \(count)").font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                    .help("Paint order, starting from the bottom. The top row is drawn last.")
                Button("Move \(noun) Forward", systemImage: "chevron.up") {
                    move(IndexSet(integer: row), row - 1)
                }.disabled(row == 0).help("Move \(noun) Forward")
                Button("Move \(noun) Backward", systemImage: "chevron.down") {
                    move(IndexSet(integer: row), row + 2)
                }.disabled(row + 1 == count).help("Move \(noun) Backward")
            }
        }.buttonStyle(.borderless).labelStyle(.iconOnly)
    }
}
