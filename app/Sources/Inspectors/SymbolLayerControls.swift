// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// The properties of one symbol layer. Each colour and number is a constant
/// or SQL ("ƒ" switches); everything the controls do not show (a label's
/// halo, placement, priority) is carried through the edit untouched.
struct SymbolLayerControls: View {
    @Binding var layer: SymbolLayerSpec
    let defaults: SymbolDefaults
    let swatches: [Swatch]

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(layer.title).font(.subheadline.weight(.semibold))
            switch layer {
            case .fill:
                ColorProperty(title: "Color", value: fillColor, defaultColor: defaults.fillColor, swatches: swatches)
            case .stroke:
                StrokeControls(stroke: stroke, defaults: defaults.stroke, swatches: swatches)
            case let .marker(_, _, _, outline, _, _):
                Picker("Shape", selection: markerShape) {
                    Text("Circle").tag(MarkerShapeSpec.circle)
                    Text("Square").tag(MarkerShapeSpec.square)
                    Text("Triangle").tag(MarkerShapeSpec.triangle)
                    Text("Diamond").tag(MarkerShapeSpec.diamond)
                    Text("Cross").tag(MarkerShapeSpec.cross)
                    Text("X").tag(MarkerShapeSpec.x)
                    Text("Star").tag(MarkerShapeSpec.star)
                    Text("Bar").tag(MarkerShapeSpec.bar)
                }
                NumberProperty(
                    title: "Size", unit: "pt", value: markerSize, defaultValue: defaults.markerSize,
                    range: 0...500, step: 0.5)
                ColorProperty(title: "Fill", value: markerFill, defaultColor: defaults.markerFill, swatches: swatches)
                Toggle("Outline", isOn: markerHasOutline)
                if outline != nil {
                    StrokeControls(stroke: markerOutline, defaults: defaults.markerOutline, swatches: swatches)
                        .padding(.leading, 12)
                }
            case .label:
                LabelControls(label: label, defaults: defaults.label, swatches: swatches)
            }
        }
    }

    // One binding per associated value: `get` reads it from the layer's
    // case, `set` rebuilds the case with the new value.

    private func part<T>(_ fallback: T, get: @escaping (SymbolLayerSpec) -> T?,
                         set: @escaping (SymbolLayerSpec, T) -> SymbolLayerSpec?) -> Binding<T> {
        Binding(get: { get(layer) ?? fallback }, set: { value in
            if let updated = set(layer, value) { layer = updated }
        })
    }

    private var fillColor: Binding<ColorValue> {
        part(.constant(defaults.fillColor)) {
            if case let .fill(c, _) = $0 { c } else { nil }
        } set: { layer, value in
            if case let .fill(_, gradient) = layer { .fill(color: value, gradient: gradient) } else { nil }
        }
    }

    private var stroke: Binding<StrokeSpec> {
        part(defaults.stroke) {
            if case let .stroke(s) = $0 { s } else { nil }
        } set: { layer, value in
            if case .stroke = layer { .stroke(stroke: value) } else { nil }
        }
    }

    // A marker's rotation and placement have no controls yet; every edit
    // rebuilds the case with them as they were.

    private var markerShape: Binding<MarkerShapeSpec> {
        part(.circle) {
            if case let .marker(shape, _, _, _, _, _) = $0 { shape } else { nil }
        } set: { layer, value in
            if case let .marker(_, size, fill, stroke, rotation, placement) = layer {
                .marker(shape: value, size: size, fill: fill, stroke: stroke,
                        rotation: rotation, placement: placement)
            } else { nil }
        }
    }

    private var markerSize: Binding<NumberValue> {
        part(.constant(defaults.markerSize)) {
            if case let .marker(_, size, _, _, _, _) = $0 { size } else { nil }
        } set: { layer, value in
            if case let .marker(shape, _, fill, stroke, rotation, placement) = layer {
                .marker(shape: shape, size: value, fill: fill, stroke: stroke,
                        rotation: rotation, placement: placement)
            } else { nil }
        }
    }

    private var markerFill: Binding<ColorValue> {
        part(.constant(defaults.markerFill)) {
            if case let .marker(_, _, fill, _, _, _) = $0 { fill } else { nil }
        } set: { layer, value in
            if case let .marker(shape, size, _, stroke, rotation, placement) = layer {
                .marker(shape: shape, size: size, fill: value, stroke: stroke,
                        rotation: rotation, placement: placement)
            } else { nil }
        }
    }

    private var markerOutlineSpec: Binding<StrokeSpec?> {
        part(nil) {
            if case let .marker(_, _, _, stroke, _, _) = $0 { .some(stroke) } else { nil }
        } set: { layer, value in
            if case let .marker(shape, size, fill, _, rotation, placement) = layer {
                .marker(shape: shape, size: size, fill: fill, stroke: value,
                        rotation: rotation, placement: placement)
            } else { nil }
        }
    }

    /// Turning the outline on gives it the engine's default marker outline.
    private var markerHasOutline: Binding<Bool> {
        let outline = markerOutlineSpec
        return Binding(get: { outline.wrappedValue != nil }, set: { on in
            outline.wrappedValue = on ? (outline.wrappedValue ?? defaults.markerOutline) : nil
        })
    }

    private var markerOutline: Binding<StrokeSpec> {
        let outline = markerOutlineSpec
        return Binding(get: { outline.wrappedValue ?? defaults.markerOutline },
                       set: { outline.wrappedValue = $0 })
    }

    private var label: Binding<LabelSpec> {
        let fallback = defaults.label ?? LabelSpec(
            text: .constant("Label"), size: .constant(10), color: .constant(.black),
            font: LabelFontSpec(family: nil, weight: 400, italic: false), halo: nil, placement: nil,
            priority: .constant(0))
        return part(fallback) {
            if case let .label(l) = $0 { l } else { nil }
        } set: { layer, value in
            if case .label = layer { .label(label: value) } else { nil }
        }
    }
}

/// A stroke's colour, width and dash pattern; also a marker's outline.
private struct StrokeControls: View {
    @Binding var stroke: StrokeSpec
    let defaults: StrokeSpec
    let swatches: [Swatch]

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            ColorProperty(
                title: "Color", value: $stroke.color, defaultColor: defaults.color.constantValue ?? .black,
                swatches: swatches)
            NumberProperty(
                title: "Width", unit: "pt", value: $stroke.width,
                defaultValue: defaults.width.constantValue ?? 1, range: 0...100, step: 0.1)
            LabeledContent("Dash") {
                CommitTextField(
                    title: "Dash", text: Self.dashText(stroke.dash), prompt: "Solid",
                    commit: { text in
                        guard let dash = Self.dash(from: text) else { return false }
                        stroke.dash = dash
                        return true
                    })
                    .frame(maxWidth: 110)
            }
            .help("Dash and gap lengths in points, separated by commas (4, 2); empty for a solid line")
        }
    }

    static func dashText(_ dash: [Double]?) -> String {
        (dash ?? []).map(SQLLiteral.number).joined(separator: ", ")
    }

    /// Comma- or space-separated non-negative lengths: `.some(nil)` for an
    /// empty field (solid), `nil` for anything else.
    static func dash(from text: String) -> [Double]?? {
        let parts = text.split(whereSeparator: { $0 == "," || $0.isWhitespace })
        if parts.isEmpty { return .some(nil) }
        let lengths = parts.compactMap { Double($0) }.filter { $0.isFinite && $0 >= 0 }
        return lengths.count == parts.count ? .some(lengths) : nil
    }
}

/// A label's text, size, colour and font family. The rest of the label
/// editor (halo, placement, priority, weight) is #163's.
private struct LabelControls: View {
    @Binding var label: LabelSpec
    let defaults: LabelSpec?
    let swatches: [Swatch]

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            TextProperty(
                title: "Text", value: $label.text,
                defaultText: defaults?.text.constantValue ?? "Label")
            NumberProperty(
                title: "Size", unit: "pt", value: $label.size,
                defaultValue: defaults?.size.constantValue ?? 10, range: 0...500, step: 0.5)
            ColorProperty(
                title: "Color", value: $label.color,
                defaultColor: defaults?.color.constantValue ?? .black, swatches: swatches)
            LabeledContent("Font") {
                CommitTextField(
                    title: "Font", text: label.font.family ?? "", prompt: "System",
                    commit: { text in
                        let family = text.trimmingCharacters(in: .whitespacesAndNewlines)
                        label.font.family = family.isEmpty ? nil : family
                        return true
                    })
                    .frame(maxWidth: 120)
            }
            .help("A font family installed on this Mac; empty for the system font")
            Text("More label options (halo, placement, priority) arrive with #163.")
                .font(.footnote)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
    }
}

// MARK: - Properties

/// "ƒ": whether a property is SQL rather than a constant.
private struct SQLToggle: View {
    @Binding var isSQL: Bool

    var body: some View {
        Toggle(isOn: $isSQL) {
            Text("ƒ").italic()
        }
        .toggleStyle(.button)
        .controlSize(.small)
        .help(isSQL ? "Use a constant" : "Use a SQL expression on the layer’s columns")
    }
}

/// A colour: a colour well with the library's swatches under it, or SQL
/// giving a hex colour per feature.
struct ColorProperty: View {
    let title: String
    @Binding var value: ColorValue
    /// The constant when switching back from SQL without one to return to.
    let defaultColor: StyleColor
    let swatches: [Swatch]

    /// The constant before switching to SQL, to switch back to.
    @State private var lastConstant: StyleColor?

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack(spacing: 6) {
                Text(title)
                Spacer(minLength: 4)
                if case let .constant(color) = value {
                    ColorPicker(title, selection: Binding(get: { color.color }, set: { picked in
                        if let c = StyleColor(picked) { value = .constant(c) }
                    }))
                    .labelsHidden()
                }
                SQLToggle(isSQL: isSQL)
            }
            switch value {
            case .constant:
                SwatchStrip(swatches: swatches) { value = .constant($0) }
            case let .sql(sql):
                StyleSQLField(title: title, kind: .color, sql: sql, prompt: "SQL giving '#rrggbb'") { value = .sql($0) }
            }
        }
    }

    /// To SQL: the constant as a literal (`'#ff0000'`). Back: the last
    /// constant, or the default.
    private var isSQL: Binding<Bool> {
        Binding(get: { value.constantValue == nil }, set: { sql in
            switch (sql, value) {
            case let (true, .constant(c)):
                lastConstant = c
                value = .sql(SQLLiteral.color(c))
            case (false, .sql):
                value = .constant(lastConstant ?? defaultColor)
            default:
                break
            }
        })
    }
}

/// A length or other number: a field with a stepper and its unit, or SQL.
struct NumberProperty: View {
    let title: String
    let unit: String
    @Binding var value: NumberValue
    let defaultValue: Double
    let range: ClosedRange<Double>
    let step: Double

    @State private var lastConstant: Double?

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack(spacing: 4) {
                Text(title)
                Spacer(minLength: 4)
                if case let .constant(number) = value {
                    let binding = constant(number)
                    TextField(title, value: binding, format: .number.precision(.fractionLength(0...2)))
                        .labelsHidden()
                        .multilineTextAlignment(.trailing)
                        .frame(width: 52)
                    Stepper(title, value: binding, in: range, step: step)
                        .labelsHidden()
                    Text(unit).foregroundStyle(.secondary)
                }
                SQLToggle(isSQL: isSQL)
            }
            if case let .sql(sql) = value {
                StyleSQLField(title: title, kind: .number, sql: sql, prompt: "SQL giving a number") { value = .sql($0) }
            }
        }
    }

    /// Clamped to `range`, in steps of 0.01 so stepping by 0.1 does not
    /// write float noise (0.30000000000000004) into the style.
    private func constant(_ number: Double) -> Binding<Double> {
        Binding(get: { number }, set: { new in
            let clamped = min(max(new, range.lowerBound), range.upperBound)
            value = .constant((clamped * 100).rounded() / 100)
        })
    }

    private var isSQL: Binding<Bool> {
        Binding(get: { value.constantValue == nil }, set: { sql in
            switch (sql, value) {
            case let (true, .constant(v)):
                lastConstant = v
                value = .sql(SQLLiteral.number(v))
            case (false, .sql):
                value = .constant(lastConstant ?? defaultValue)
            default:
                break
            }
        })
    }
}

/// A label's text: a constant, or SQL such as `NAME`.
struct TextProperty: View {
    let title: String
    @Binding var value: TextValue
    let defaultText: String

    @State private var lastConstant: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack(spacing: 6) {
                Text(title)
                Spacer(minLength: 4)
                SQLToggle(isSQL: isSQL)
            }
            switch value {
            case let .constant(text):
                CommitTextField(title: title, text: text, prompt: "Text") { new in
                    value = .constant(new)
                    return true
                }
            case let .sql(sql):
                StyleSQLField(title: title, kind: .text, sql: sql, prompt: "SQL giving text, e.g. NAME") { value = .sql($0) }
            }
        }
    }

    private var isSQL: Binding<Bool> {
        Binding(get: { value.constantValue == nil }, set: { sql in
            switch (sql, value) {
            case let (true, .constant(text)):
                lastConstant = text
                value = .sql(SQLLiteral.string(text))
            case (false, .sql):
                value = .constant(lastConstant ?? defaultText)
            default:
                break
            }
        })
    }
}

/// The style library's swatches (`Engine.swatches()`); a click picks one.
private struct SwatchStrip: View {
    let swatches: [Swatch]
    let pick: (StyleColor) -> Void

    private let columns = [GridItem(.adaptive(minimum: 12, maximum: 12), spacing: 2)]

    var body: some View {
        LazyVGrid(columns: columns, alignment: .leading, spacing: 2) {
            ForEach(swatches, id: \.self) { swatch in
                Button { pick(swatch.color) } label: {
                    RoundedRectangle(cornerRadius: 2)
                        .fill(swatch.color.color)
                        .overlay {
                            RoundedRectangle(cornerRadius: 2)
                                .strokeBorder(.secondary.opacity(0.5), lineWidth: 0.5)
                        }
                        .frame(width: 12, height: 12)
                }
                .buttonStyle(.plain)
                .help("\(swatch.group): \(swatch.name) (\(swatch.color.hex))")
                .accessibilityLabel(swatch.name)
            }
        }
    }
}

// MARK: - Text fields

/// SQL for a style property or a rule's filter: an `ExpressionField` for the
/// style editor's layer (`styleSQLContext`) that edits a draft and hands it
/// on on Return or focus loss. SQL DuckDB rejects is still committed (the
/// field says why) and shows as a render warning.
struct StyleSQLField: View {
    /// The property, e.g. "Color", for VoiceOver.
    let title: String
    let kind: StyleSqlKind
    let sql: String
    let prompt: String
    let commit: (String) -> Void

    @Environment(\.styleSQLContext) private var context
    @State private var draft: String

    init(title: String, kind: StyleSqlKind, sql: String, prompt: String, commit: @escaping (String) -> Void) {
        self.title = title
        self.kind = kind
        self.sql = sql
        self.prompt = prompt
        self.commit = commit
        _draft = State(initialValue: sql)
    }

    var body: some View {
        ExpressionField(
            layerID: context?.layerID ?? "", kind: kind, text: $draft, prompt: prompt,
            accessibilityName: kind == .filter ? title : "\(title) SQL",
            onCommit: send, onCancel: { draft = sql })
            // An outside change (undo) shows; so does the committed text.
            .onChange(of: sql) { _, new in draft = new }
    }

    private func send() {
        guard draft != sql else { return }
        // Only a filter may be empty (every feature); an empty expression is
        // refused by the engine, so the field reverts.
        if kind != .filter && draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            draft = sql
            return
        }
        commit(draft)
    }
}

/// A text field that edits a draft and hands it on only on Return or when it
/// loses focus, so typing does not commit (and record an undo step) per
/// keystroke. Escape reverts; `commit` returning `false` (text it cannot
/// use) reverts too.
struct CommitTextField: View {
    let title: String
    let text: String
    var prompt: String?
    var monospaced = false
    /// Wraps long text over up to six lines; Return still commits.
    var multiline = false
    let commit: (String) -> Bool

    @State private var draft = ""
    @FocusState private var focused: Bool

    var body: some View {
        TextField(title, text: $draft, prompt: prompt.map { Text($0) },
                  axis: multiline ? .vertical : .horizontal)
            .labelsHidden()
            .font(monospaced ? .system(.body, design: .monospaced) : .body)
            .lineLimit(multiline ? 6 : 1)
            .focused($focused)
            .onSubmit(send)
            .onExitCommand { draft = text }
            .onAppear { draft = text }
            // An outside change (undo) shows; so does the committed text.
            .onChange(of: text) { _, new in draft = new }
            .onChange(of: focused) { _, isFocused in
                if !isFocused { send() }
            }
    }

    private func send() {
        guard draft != text else { return }
        if !commit(draft) { draft = text }
    }
}
