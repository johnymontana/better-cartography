// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

/// A `label` symbol layer: its text, size and colour, font, halo, placement
/// and priority. Every change writes the whole `LabelSpec` back through
/// `label`, which the style editor commits as one `setStyleRules` call (one
/// undo step). Help texts follow `engine/README.md`'s "Labels" table.
struct LabelLayerEditor: View {
    @Environment(\.inspectorPresentationContext) private var presentation
    @Binding var label: LabelSpec
    /// The engine's new label layer for this layer, if it gave one.
    let defaults: LabelSpec?
    let swatches: [Swatch]
    @Environment(\.styleSQLContext) private var context
    @State private var preferred = ""
    @State private var abbreviated = ""
    @State private var language = ""

    /// Read once: the families do not change while the app runs often enough
    /// to rebuild a menu of hundreds of names on every edit.
    @MainActor private static let installedFamilies = NSFontManager.shared.availableFontFamilies

    private static let white = StyleColor(r: 255, g: 255, b: 255, a: 255)

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            TextProperty(
                title: "Text", value: $label.text,
                defaultText: defaults?.text.constantValue ?? "Label")
                .help("The label’s text: a constant, or SQL such as NAME or upper(NAME); "
                    + "a NULL or blank text means no label for that feature")
            nameFallback
            Picker("Backplate", selection: $label.shield) {
                Text("None").tag(ShieldSpec?.none)
                Text("Road").tag(ShieldSpec?.some(.road))
                Text("Trail").tag(ShieldSpec?.some(.trail))
                Text("Callout").tag(ShieldSpec?.some(.callout))
            }
            .help("Fits one line of up to 128 characters in 512 × 256 pt with 4 pt padding. One shield per feature.")
            Toggle("Suppress duplicate names", isOn: $label.suppressDuplicates)
                .help("Keep the lowest feature ID for each exact name in this rule and label layer. Hand edits take precedence.")
            NumberProperty(
                title: "Size", unit: "pt", value: $label.size,
                defaultValue: defaults?.size.constantValue ?? 10, range: 0...500, step: 0.5)
                .help("Font size in points, a constant or SQL")
            ColorProperty(
                title: "Color", value: $label.color,
                defaultColor: defaults?.color.constantValue ?? .black, swatches: swatches)
                .help("The text’s fill colour, a constant or SQL giving '#rrggbb'")

            Divider()
            font

            Divider()
            halo

            Divider()
            placement

            Divider()
            NumberProperty(
                title: "Priority", unit: "", value: $label.priority,
                defaultValue: defaults?.priority.constantValue ?? 0,
                range: -1_000_000_000...1_000_000_000, step: 1)
                .help("Higher places first, across all layers, e.g. SQL POP_MAX")
        }
    }

    /// Build ordinary, editable style SQL from quoted column names. The
    /// existing rule bounds determine the scale range for this class.
    @ViewBuilder private var nameFallback: some View {
        if let context {
            let names = (context.schemas.columns[context.layerID] ?? []).map(\.name)
            DisclosureGroup("Name fallback") {
                VStack(alignment: .leading) {
                    columnPicker("Preferred", $preferred, names)
                    columnPicker("Short", $abbreviated, names)
                    columnPicker("Language", $language, names)
                    Button("Use first nonblank name") {
                        label.text = .sql(LabelNameFallback.sql([preferred, abbreviated, language]))
                    }
                    .disabled(presentation?.hasPendingFields == true || !names.contains(preferred) ||
                        ![abbreviated, language].allSatisfy { $0.isEmpty || names.contains($0) })
                    .help("Replace the text expression with SQL for these columns in order. Blank and NULL names fall through.")
                }
            }
            .onAppear { context.schemas.load(context.layerID, engine: context.engine) }
        }
    }

    private func columnPicker(_ title: String, _ value: Binding<String>, _ names: [String]) -> some View {
        Picker(title, selection: value) {
            Text("None").tag("")
            ForEach(names, id: \.self) { Text($0).tag($0) }
        }
    }

    // MARK: Font

    private var font: some View {
        VStack(alignment: .leading, spacing: 8) {
            Picker("Font", selection: $label.font.family) {
                Text("System font").tag(String?.none)
                Divider()
                ForEach(
                    LabelOptions.fontFamilies(installed: Self.installedFamilies, current: label.font.family),
                    id: \.self
                ) { family in
                    Text(family).tag(String?.some(family))
                }
            }
            .help("A font family installed on this Mac; one that is not installed uses the system font")
            Picker("Weight", selection: $label.font.weight) {
                ForEach(LabelOptions.weights(including: label.font.weight), id: \.self) { weight in
                    Text(LabelOptions.weightName(weight)).tag(weight)
                }
            }
            .help("The font’s weight: 400 is regular, 700 bold; variable fonts take any weight")
            Toggle("Italic", isOn: $label.font.italic)
                .help("The family’s italic, or a slanted version of it when it has none")
        }
    }

    // MARK: Halo

    private var halo: some View {
        VStack(alignment: .leading, spacing: 8) {
            Toggle("Halo", isOn: hasHalo).disabled(presentation?.hasPendingFields == true)
                .help("An outline around the glyphs that lifts them off the map")
            if label.halo != nil {
                VStack(alignment: .leading, spacing: 8) {
                    ColorProperty(
                        title: "Halo color", value: haloColor,
                        defaultColor: defaultHalo.color.constantValue ?? Self.white, swatches: swatches)
                        .help("The halo’s colour, a constant or SQL giving '#rrggbb'")
                    NumberProperty(
                        title: "Halo width", unit: "pt", value: haloWidth,
                        defaultValue: LabelOptions.defaultHaloWidth,
                        range: LabelOptions.haloWidthRange, step: 0.25)
                        .help("How far the halo reaches beyond the glyphs, in points; 0 draws none")
                }
                .padding(.leading, 12)
            }
        }
    }

    /// The halo a label gets when it is switched on: the engine's new label's
    /// halo colour if it has one, else white; 1 point wide.
    private var defaultHalo: HaloSpec {
        HaloSpec(
            color: defaults?.halo?.color ?? .constant(Self.white),
            width: .constant(LabelOptions.defaultHaloWidth))
    }

    private var hasHalo: Binding<Bool> {
        Binding(get: { label.halo != nil }, set: { on in
            label.halo = on ? (label.halo ?? defaultHalo) : nil
        })
    }

    private var haloColor: Binding<ColorValue> {
        Binding(get: { (label.halo ?? defaultHalo).color }, set: { value in
            guard var halo = label.halo else { return }
            halo.color = value
            label.halo = halo
        })
    }

    private var haloWidth: Binding<NumberValue> {
        Binding(get: { (label.halo ?? defaultHalo).width }, set: { value in
            guard var halo = label.halo else { return }
            halo.width = value
            label.halo = halo
        })
    }

    // MARK: Placement

    @ViewBuilder private var placement: some View {
        VStack(alignment: .leading, spacing: 8) {
            Picker("Placement", selection: placementKind) {
                ForEach(LabelOptions.PlacementKind.allCases) { kind in
                    Text(kind.title).tag(kind)
                }
            }
            .disabled(presentation?.hasPendingFields == true)
            .help("Where labels go: by geometry (next to points, along lines, inside polygons), "
                + "or as points, along lines or inside polygons whatever the geometry")
            Group {
                switch label.placement {
                case nil:
                    Text("Next to points, along lines, inside polygons.")
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                case let .point(offset, leader, leaderColor, leaderWidth):
                    pointControls(offset: offset, leader: leader, leaderColor: leaderColor,
                                  leaderWidth: leaderWidth)
                case let .line(every, upright):
                    OptionalLengthField(
                        title: "Repeat every", unit: "pt", value: every, prompt: "Once",
                        range: LabelOptions.repeatRange
                    ) { label.placement = .line(repeat: $0, upright: upright) }
                        .help("Distance between repeated labels along a line in points; "
                            + "empty labels each line once, near its middle")
                    Toggle("Upright", isOn: Binding(get: { upright }, set: {
                        label.placement = .line(repeat: every, upright: $0)
                    }))
                    .help("Keep the text reading left to right whichever way the line runs")
                case let .polygon(followShape):
                    Toggle("Follow shape", isOn: Binding(get: { followShape }, set: {
                        label.placement = .polygon(followShape: $0)
                    }))
                    .help("Run the text along a polygon at least twice as long as it is wide "
                        + "(Chile, Italy); others are labelled at their pole of inaccessibility")
                }
            }
            .padding(.leading, 12)
        }
    }

    @ViewBuilder
    private func pointControls(offset: Double, leader: Double?, leaderColor: StyleColor?,
                               leaderWidth: Double) -> some View {
        LengthField(
            title: "Offset", unit: "pt", value: offset, range: LabelOptions.offsetRange, step: 0.5
        ) { setPoint(offset: $0) }
            .help("Gap in points between the marker (or the point, without one) and the text")
        OptionalLengthField(
            title: "Leader", unit: "pt", value: leader, prompt: "None", range: LabelOptions.leaderRange
        ) { setPoint(leader: .some($0)) }
            .help("When no position next to the point is free, the label may sit this many points "
                + "farther out, joined to the point by a leader line; empty draws no leaders")
        HStack(spacing: 6) {
            Text("Leader color")
            Spacer(minLength: 4)
            if let leaderColor {
                ColorPicker("Leader color", selection: Binding(get: { leaderColor.color }, set: { picked in
                    if let c = StyleColor(picked) { setPoint(leaderColor: .some(c)) }
                }))
                .labelsHidden()
            }
            Toggle("Text color", isOn: Binding(get: { leaderColor == nil }, set: { useText in
                setPoint(leaderColor: .some(useText ? nil : (label.color.constantValue ?? .black)))
            }))
            .toggleStyle(.checkbox)
        }
        .help("The leader lines’ colour; “Text color” draws them in the text’s colour")
        LengthField(
            title: "Leader width", unit: "pt", value: leaderWidth, range: LabelOptions.leaderWidthRange,
            step: 0.25
        ) { setPoint(leaderWidth: $0) }
            .help("Width of the leader lines in points; other labels keep clear of them")
    }

    /// Point placement with the given fields changed and the rest as they are.
    private func setPoint(offset: Double? = nil, leader: Double?? = nil, leaderColor: StyleColor?? = nil,
                          leaderWidth: Double? = nil) {
        label.placement = .point(
            offset: offset ?? pointOffset, leader: leader ?? pointLeader,
            leaderColor: leaderColor ?? pointLeaderColor,
            leaderWidth: leaderWidth ?? pointLeaderWidth)
    }

    // The point placement's fields as they are now, for an edit of one.

    private var pointOffset: Double {
        if case let .point(offset, _, _, _) = label.placement { offset } else { LabelOptions.defaultOffset }
    }

    private var pointLeader: Double? {
        if case let .point(_, leader, _, _) = label.placement { leader } else { nil }
    }

    private var pointLeaderColor: StyleColor? {
        if case let .point(_, _, color, _) = label.placement { color } else { nil }
    }

    private var pointLeaderWidth: Double {
        if case let .point(_, _, _, width) = label.placement { width } else { LabelOptions.defaultLeaderWidth }
    }

    /// Switching the type starts the new placement from the engine's
    /// defaults: the variants share no fields.
    private var placementKind: Binding<LabelOptions.PlacementKind> {
        Binding(get: { Self.kind(of: label.placement) }, set: { kind in
            guard kind != Self.kind(of: label.placement) else { return }
            label.placement = switch kind {
            case .byGeometry: nil
            case .point:
                .point(offset: LabelOptions.defaultOffset, leader: nil, leaderColor: nil,
                       leaderWidth: LabelOptions.defaultLeaderWidth)
            case .line: .line(repeat: nil, upright: LabelOptions.defaultUpright)
            case .polygon: .polygon(followShape: false)
            }
        })
    }

    private static func kind(of placement: PlacementSpec?) -> LabelOptions.PlacementKind {
        switch placement {
        case nil: .byGeometry
        case .point: .point
        case .line: .line
        case .polygon: .polygon
        }
    }
}

/// A non-negative length that is always set: a field and a stepper, clamped
/// to `range` with two decimals.
private struct LengthField: View {
    let title: String
    let unit: String
    let value: Double
    let range: ClosedRange<Double>
    let step: Double
    let commit: (Double) -> Void

    var body: some View {
        HStack(spacing: 4) {
            Text(title)
            Spacer(minLength: 4)
            let binding = Binding(get: { value }, set: { new in
                let clamped = LabelOptions.length(new, in: range)
                if clamped != value { commit(clamped) }
            })
            InspectorNumberField(title: title, value: binding)
                .labelsHidden()
                .multilineTextAlignment(.trailing)
                .frame(width: 52)
            Stepper(title, value: binding, in: range, step: step)
                .labelsHidden()
            Text(unit).foregroundStyle(.secondary)
        }
    }
}

/// A length that may be left out: empty means none (no leaders, label once).
/// Commits on Return or focus loss; text that is not a non-negative number
/// reverts.
private struct OptionalLengthField: View {
    let title: String
    let unit: String
    let value: Double?
    let prompt: String
    let range: ClosedRange<Double>
    let commit: (Double?) -> Void

    var body: some View {
        HStack(spacing: 4) {
            Text(title)
            Spacer(minLength: 4)
            CommitTextField(title: title, text: LabelOptions.lengthText(value), prompt: prompt,
                            validate: { LabelOptions.optionalLength(from: $0, in: range) != nil }) { text in
                guard let parsed = LabelOptions.optionalLength(from: text, in: range) else { return false }
                if parsed != value { commit(parsed) }
                return true
            }
            .multilineTextAlignment(.trailing)
            .frame(width: 64)
            Text(unit).foregroundStyle(.secondary)
        }
    }
}

/// No SQL fragments are accepted from the name menus.
enum LabelNameFallback {
    static func sql(_ names: [String]) -> String {
        let fields = names.filter { !$0.isEmpty }.map {
            "NULLIF(TRIM(CAST(\(SQLCompletion.quoted($0)) AS VARCHAR)), '')"
        }
        return fields.count > 1 ? "COALESCE(\(fields.joined(separator: ", ")))" : (fields.first ?? "NULL")
    }
}
