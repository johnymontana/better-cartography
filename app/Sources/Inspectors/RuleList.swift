// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// A style's rules in drawing order, the last (drawn on top) listed first,
/// like the layer list. Rows drag to reorder and rename in place (double
/// click, or the context menu); "+" adds a rule with a copy of the selected
/// rule's symbol, "−" removes the selected rule.
struct RuleList: View {
    @Environment(\.inspectorPresentationContext) private var presentation
    private var blocked: Bool { presentation?.hasPendingFields == true }
    private var guardedSelection: Binding<Int?> {
        Binding(get: { selection }, set: { if !blocked { selection = $0 } })
    }
    @Binding var rules: [StyleRule]
    @Binding var selection: Int?
    /// The rule whose name is being edited in place.
    @Binding var renaming: Int?
    let addRule: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack {
                StudioHeading("Rules")
                Spacer()
                StudioOrderButtons(noun: "Rule", count: rules.count, selection: selection, move: move)
                    .disabled(blocked)
            }
            List(selection: guardedSelection) {
                ForEach(Array(rules.indices.reversed()), id: \.self) { index in
                    RuleRow(
                        rule: rules[index], isRenaming: renaming == index,
                        commitRename: { rename(index, to: $0) })
                        .tag(index)
                }
                .onMove(perform: move)
            }
            .listStyle(.bordered(alternatesRowBackgrounds: false))
            .frame(height: StyleListMetrics.height(rows: rules.count))
            .contextMenu(forSelectionType: Int.self) { ids in
                if !blocked, let index = ids.first {
                    Button("Rename") { renaming = index }
                    Button("Delete") { remove(index) }
                }
            } primaryAction: { ids in
                // Double-click renames.
                if !blocked { renaming = ids.first }
            }
            .overlay {
                if rules.isEmpty {
                    Text("No rules: the layer draws nothing")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                }
            }
            StyleListButtons(
                add: { Button(action: addRule) { Image(systemName: "plus") }.help("Add a rule") },
                remove: { if let index = selection { remove(index) } },
                canRemove: selection != nil,
                removeHelp: "Remove the selected rule")
                .disabled(blocked)
        }
    }

    /// `offsets` and `destination` are positions in the list, which shows the
    /// rules reversed; the selection follows a moved rule.
    private func move(from offsets: IndexSet, to destination: Int) {
        let count = rules.count
        guard !blocked, offsets.allSatisfy(rules.indices.contains), (0...count).contains(destination) else { return }
        let selectedRow = selection.map { count - 1 - $0 }
        var order = Array(0..<count)
        order.move(fromOffsets: offsets, toOffset: destination)
        let shown = Array(rules.reversed())
        let moved = Array(order.map { shown[$0] }.reversed())
        guard moved != rules else { return }
        rules = moved
        if let row = selectedRow, let newRow = order.firstIndex(of: row) {
            selection = count - 1 - newRow
        }
    }

    private func remove(_ index: Int) {
        guard !blocked, rules.indices.contains(index) else { return }
        rules.remove(at: index)
        renaming = nil
        // The rule listed next, else the one before.
        selection = rules.isEmpty ? nil : max(0, index - 1)
    }

    /// End an inline rename: `name` is the edited text, `nil` to cancel.
    private func rename(_ index: Int, to name: String?) {
        guard renaming == index else { return }
        renaming = nil
        guard let name, rules.indices.contains(index) else { return }
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed != rules[index].name else { return }
        rules[index].name = trimmed
    }
}

private struct RuleRow: View {
    let rule: StyleRule
    let isRenaming: Bool
    /// The edited name, or `nil` when the rename was cancelled.
    let commitRename: (String?) -> Void

    var body: some View {
        HStack(spacing: 6) {
            SymbolPreview(layers: rule.layers)
            if isRenaming {
                CommitTextField(title: "Rule name", text: rule.name, onDismiss: { commitRename(nil) }) { name in
                    commitRename(name); return true
                }
            } else {
                Text(rule.name.isEmpty ? "Untitled" : rule.name)
                    .lineLimit(1)
                    .foregroundStyle(rule.name.isEmpty ? .secondary : .primary)
            }
            Spacer(minLength: 4)
            if let filter = rule.filter {
                Image(systemName: "line.3.horizontal.decrease")
                    .foregroundStyle(.secondary)
                    .help("Only features where \(filter)")
            }
            if rule.minScale != nil || rule.maxScale != nil {
                Image(systemName: "magnifyingglass")
                    .foregroundStyle(.secondary)
                    .help("Drawn only within a scale range")
            }
        }
        .contentShape(Rectangle())
    }
}

/// The selected rule's filter and scale range.
struct RuleDetail: View {
    @Binding var rule: StyleRule

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            VStack(alignment: .leading, spacing: 2) {
                Text("Filter")
                StyleSQLField(
                    title: "Filter", kind: .filter, sql: rule.filter ?? "", prompt: "Every feature",
                    commit: { sql in
                        let trimmed = sql.trimmingCharacters(in: .whitespacesAndNewlines)
                        rule.filter = trimmed.isEmpty ? nil : trimmed
                    })
                    .help("A SQL condition on the layer’s columns, e.g. CONTINENT = 'Africa'; "
                        + "empty draws every feature")
            }
            RuleScaleFields(rule: $rule)
        }
    }
}

/// The two ends are one constraint and therefore one raw draft. Never
/// compare a new value against the stale, committed end of the other field.
private struct RuleScaleFields: View {
    @Binding var rule: StyleRule
    @Environment(\.inspectorPresentationContext) private var presentation
    @State private var draft = Bounds()
    @State private var pending = PendingTerrainEdit()
    @State private var token = UUID()
    @State private var invalid = false

    private struct Bounds: Equatable {
        var lower = ""
        var upper = ""
        var valid: Bool {
            for value in [lower, upper] where !value.isEmpty {
                guard let n = Double(value), n.isFinite, n > 0 else { return false }
            }
            return (Double(lower) ?? 0) <= (Double(upper) ?? .infinity)
        }
    }
    private var committed: Bounds {
        Bounds(lower: rule.minScale.map(SQLLiteral.number) ?? "", upper: rule.maxScale.map(SQLLiteral.number) ?? "")
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text("Draw between")
            HStack(spacing: 4) {
                field("Rule minimum scale", \.lower)
                Text("and").foregroundStyle(.secondary)
                field("Rule maximum scale", \.upper)
            }
            if invalid { StudioNotice(text: "Enter positive scales, smaller first.", isError: true) }
        }
        .help("Draw the rule only between these scales. Leave a field empty for no limit.")
        .onChange(of: committed, initial: true) { _, pair in
            if !pending.isPending { draft = pair; invalid = false }
        }
        .onDisappear {
            guard presentation?.suppressesImplicitCommit != true else { return }
            pending.clear()
            presentation?.setPending(token, false)
        }
    }
    private func field(_ title: String, _ key: WritableKeyPath<Bounds, String>) -> some View {
        HStack(spacing: 2) {
            Text("1 :").foregroundStyle(.secondary)
            SQLTextView(text: Binding(get: { draft[keyPath: key] }, set: { change(key, $0) }),
                        prompt: "any", accessibilityName: title, columns: [], helpers: [],
                        onCommit: submit, onCancel: {
                presentation?.withoutImplicitCommit { presentation?.dismissFocus?() }
            }, singleLine: true)
            .frame(minWidth: 44, maxWidth: 84)
        }
    }
    private func change(_ key: WritableKeyPath<Bounds, String>, _ text: String) {
        draft[keyPath: key] = text
        invalid = false
        pending.clear()
        presentation?.setPending(token, draft != committed)
        guard draft != committed, let doc = presentation?.document else { return }
        pending.set(in: doc.inspectorEdits, validate: {
            guard draft.valid else {
                invalid = true
                throw InspectorDraftError(title: "rule scale range")
            }
        }, commit: accept, discard: { presentation?.setPending(token, false) })
    }
    private func accept() {
        var revised = rule
        revised.minScale = Double(draft.lower)
        revised.maxScale = Double(draft.upper)
        rule = revised
        presentation?.setPending(token, false)
        invalid = false
    }
    private func submit() {
        guard presentation?.suppressesImplicitCommit != true, draft != committed else { return }
        guard draft.valid else { invalid = true; return }
        do {
            if presentation != nil { try pending.submitField() }
            else { accept() }
        } catch { invalid = true }
    }
}

/// Heights of the inspector's lists, which sit in the sidebar's scroll view
/// and so are sized to their rows rather than to the space left.
enum StyleListMetrics {
    static let rowHeight: CGFloat = 24
    static let maxRows = 10

    static func height(rows: Int) -> CGFloat {
        CGFloat(min(max(rows, 1), maxRows)) * rowHeight + 6
    }
}

/// The "+" and "−" under an inspector list.
struct StyleListButtons<Add: View>: View {
    @ViewBuilder let add: () -> Add
    let remove: () -> Void
    let canRemove: Bool
    let removeHelp: String

    var body: some View {
        HStack(spacing: 2) {
            add()
            Button(action: remove) { Image(systemName: "minus") }
                .disabled(!canRemove)
                .help(removeHelp)
            Spacer()
        }
        .buttonStyle(.borderless)
        .menuStyle(.borderlessButton)
    }
}

/// A rule's or a symbol layer's look in a list row: the first constant
/// colours of its stack (a fill or marker over a stroke), or "ƒ" when they
/// come from SQL.
struct SymbolPreview: View {
    let layers: [SymbolLayerSpec]

    var body: some View {
        if let layer = layers.first(where: { $0.previewColor != nil }), let color = layer.previewColor {
            StudioSwatch(value: color, isStroke: layer.kind == .stroke)
        } else {
            Image(systemName: layers.first?.kind == .label ? "textformat" : "square.dashed").frame(width: 22, height: 14).accessibilityHidden(true)
        }
    }
}
