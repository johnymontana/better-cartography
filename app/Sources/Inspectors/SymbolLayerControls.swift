// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// The properties of one symbol layer. Each colour and number is a constant
/// or SQL ("ƒ" switches); everything the controls do not show (a marker's
/// rotation and placement) is carried through the edit untouched. A label
/// layer's editor is `LabelLayerEditor`.
struct SymbolLayerControls: View {
    @Environment(\.inspectorPresentationContext) private var presentation
    @Binding var layer: SymbolLayerSpec
    let defaults: SymbolDefaults
    let swatches: [Swatch]

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(layer.title).font(.subheadline.weight(.semibold))
            switch layer {
            case .knockout:
                NumberProperty(title: "Knockout width", unit: "pt", value: knockoutWidth, defaultValue: 4,
                               range: 0...144, step: 0.1)
                Stepper("Feather: \(knockoutFeather.wrappedValue.formatted()) pt", value: knockoutFeather, in: 0...144, step: 0.25)
                Text("Width 0 erases a polygon interior. Lines require a positive width. The band erases earlier marks in this group.")
                    .font(.caption).foregroundStyle(.secondary)
            case .fill:
                ColorProperty(title: "Color", value: fillColor, defaultColor: defaults.fillColor, swatches: swatches)
            case let .hatch(_, _, _, _, _, background):
                ColorProperty(title: "Color", value: hatchColor, defaultColor: defaults.fillColor, swatches: swatches)
                NumberProperty(title: "Width", unit: "pt", value: hatchWidth, defaultValue: 0.5,
                               range: 0...100, step: 0.1)
                Stepper("Spacing: \(hatchSpacing.wrappedValue.formatted()) pt", value: hatchSpacing, in: 0.1...500, step: 0.5)
                Stepper("Angle: \(hatchAngle.wrappedValue.formatted())°", value: hatchAngle, in: -360...360, step: 5)
                Toggle("Cross hatch", isOn: hatchCross)
                Toggle("Background", isOn: hatchHasBackground)
                    .disabled(presentation?.hasPendingFields == true)
                if background != nil {
                    ColorProperty(title: "Background", value: hatchBackground, defaultColor: defaults.fillColor, swatches: swatches)
                }
            case let .pattern(asset, _, _):
                LabeledContent("Asset") {
                    CommitTextField(title: "Asset", text: asset, prompt: "pattern.png", validate: { !$0.isEmpty }) { name in
                        guard !name.isEmpty else { return false }
                        patternAsset.wrappedValue = name
                        return true
                    }
                }
                Text("Import a PNG or SVG with File › Import Symbol, then enter its file name.")
                    .font(.caption).foregroundStyle(.secondary)
                Stepper("Scale: \(patternScale.wrappedValue.formatted())", value: patternScale, in: 0.1...100, step: 0.1)
                LabeledContent("Opacity") { Slider(value: patternOpacity, in: 0...1) }
            case .stroke:
                StrokeControls(stroke: stroke, defaults: defaults.stroke, swatches: swatches, isLine: true)
            case let .marker(_, _, _, outline, _, _, _, _):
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
                    .disabled(presentation?.hasPendingFields == true)
                if outline != nil {
                    StrokeControls(
                        stroke: markerOutline, defaults: defaults.markerOutline, swatches: swatches, isLine: false)
                        .padding(.leading, 12)
                }
                markerReshapeControls
            case let .svgMarker(asset, _, _, _, _, _, _, _):
                // File, colours, rotation and placement survive edits.
                LabeledContent("Symbol", value: asset)
                NumberProperty(
                    title: "Size", unit: "pt", value: svgMarkerSize, defaultValue: defaults.markerSize,
                    range: 0...500, step: 0.5)
                markerReshapeControls
            case .label:
                LabelLayerEditor(label: label, defaults: defaults.label, swatches: swatches)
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

    private var hatchColor: Binding<ColorValue> {
        part(.constant(defaults.fillColor)) {
            if case let .hatch(color, _, _, _, _, _) = $0 { color } else { nil }
        } set: { layer, value in
            if case let .hatch(_, width, spacing, angle, cross, background) = layer {
                .hatch(color: value, width: width, spacing: spacing, angleDeg: angle, cross: cross, background: background)
            } else { nil }
        }
    }

    private var knockoutWidth: Binding<NumberValue> {
        part(.constant(4)) {
            if case let .knockout(width, _) = $0 { width } else { nil }
        } set: { layer, value in
            if case let .knockout(_, feather) = layer { .knockout(widthPt: value, featherPt: feather) } else { nil }
        }
    }

    private var knockoutFeather: Binding<Double> {
        part(0) {
            if case let .knockout(_, feather) = $0 { feather } else { nil }
        } set: { layer, value in
            if case let .knockout(width, _) = layer { .knockout(widthPt: width, featherPt: value) } else { nil }
        }
    }

    private var hatchWidth: Binding<NumberValue> {
        part(.constant(0.5)) {
            if case let .hatch(_, width, _, _, _, _) = $0 { width } else { nil }
        } set: { layer, value in
            if case let .hatch(color, _, spacing, angle, cross, background) = layer {
                .hatch(color: color, width: value, spacing: spacing, angleDeg: angle, cross: cross, background: background)
            } else { nil }
        }
    }

    private var hatchSpacing: Binding<Double> {
        part(4) {
            if case let .hatch(_, _, spacing, _, _, _) = $0 { spacing } else { nil }
        } set: { layer, value in
            if case let .hatch(color, width, _, angle, cross, background) = layer {
                .hatch(color: color, width: width, spacing: value, angleDeg: angle, cross: cross, background: background)
            } else { nil }
        }
    }

    private var hatchAngle: Binding<Double> {
        part(45) {
            if case let .hatch(_, _, _, angle, _, _) = $0 { angle } else { nil }
        } set: { layer, value in
            if case let .hatch(color, width, spacing, _, cross, background) = layer {
                .hatch(color: color, width: width, spacing: spacing, angleDeg: value, cross: cross, background: background)
            } else { nil }
        }
    }

    private var hatchCross: Binding<Bool> {
        part(false) {
            if case let .hatch(_, _, _, _, cross, _) = $0 { cross } else { nil }
        } set: { layer, value in
            if case let .hatch(color, width, spacing, angle, _, background) = layer {
                .hatch(color: color, width: width, spacing: spacing, angleDeg: angle, cross: value, background: background)
            } else { nil }
        }
    }

    private var hatchBackgroundValue: Binding<ColorValue?> {
        part(nil) {
            if case let .hatch(_, _, _, _, _, background) = $0 { .some(background) } else { nil }
        } set: { layer, value in
            if case let .hatch(color, width, spacing, angle, cross, _) = layer {
                .hatch(color: color, width: width, spacing: spacing, angleDeg: angle, cross: cross, background: value)
            } else { nil }
        }
    }

    private var hatchHasBackground: Binding<Bool> {
        Binding(get: { hatchBackgroundValue.wrappedValue != nil }, set: { on in
            hatchBackgroundValue.wrappedValue = on ? (hatchBackgroundValue.wrappedValue ?? .constant(defaults.fillColor)) : nil
        })
    }

    private var hatchBackground: Binding<ColorValue> {
        Binding(get: { hatchBackgroundValue.wrappedValue ?? .constant(defaults.fillColor) },
                set: { hatchBackgroundValue.wrappedValue = $0 })
    }

    private var patternAsset: Binding<String> {
        part("pattern.png") {
            if case let .pattern(asset, _, _) = $0 { asset } else { nil }
        } set: { layer, value in
            if case let .pattern(_, scale, opacity) = layer {
                .pattern(asset: value, scale: scale, opacity: opacity)
            } else { nil }
        }
    }

    private var patternScale: Binding<Double> {
        part(1) {
            if case let .pattern(_, scale, _) = $0 { scale } else { nil }
        } set: { layer, value in
            if case let .pattern(asset, _, opacity) = layer {
                .pattern(asset: asset, scale: value, opacity: opacity)
            } else { nil }
        }
    }

    private var patternOpacity: Binding<Double> {
        part(1) {
            if case let .pattern(_, _, opacity) = $0 { opacity } else { nil }
        } set: { layer, value in
            if case let .pattern(asset, scale, _) = layer {
                .pattern(asset: asset, scale: scale, opacity: value)
            } else { nil }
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

    private var markerReshapeControls: some View {
        VStack(alignment: .leading, spacing: 8) {
            NumberProperty(title: "Offset", unit: "pt", value: markerOffset, defaultValue: 0,
                           range: -500...500, step: 0.5)
            Stepper("Smoothing: \(markerSmooth.wrappedValue)", value: markerSmooth, in: 0...4)
            Text("Use the same offset and smoothing as the stroke to align markers along it.")
                .font(.caption).foregroundStyle(.secondary)
        }
    }

    private var markerOffset: Binding<NumberValue> {
        part(.constant(0)) {
            switch $0 {
            case let .marker(_, _, _, _, _, _, offset, _),
                 let .svgMarker(_, _, _, _, _, _, offset, _): offset
            default: nil
            }
        } set: { layer, value in
            switch layer {
            case let .marker(shape, size, fill, stroke, rotation, placement, _, smooth):
                .marker(shape: shape, size: size, fill: fill, stroke: stroke, rotation: rotation,
                        placement: placement, offset: value, smooth: smooth)
            case let .svgMarker(asset, size, rotation, placement, fill, stroke, _, smooth):
                .svgMarker(asset: asset, size: size, rotation: rotation, placement: placement,
                           fill: fill, stroke: stroke, offset: value, smooth: smooth)
            default: nil
            }
        }
    }

    private var markerSmooth: Binding<Int> {
        part(0) {
            switch $0 {
            case let .marker(_, _, _, _, _, _, _, smooth),
                 let .svgMarker(_, _, _, _, _, _, _, smooth): Int(smooth)
            default: nil
            }
        } set: { layer, value in
            let smooth = UInt8(clamping: max(0, min(4, value)))
            return switch layer {
            case let .marker(shape, size, fill, stroke, rotation, placement, offset, _):
                .marker(shape: shape, size: size, fill: fill, stroke: stroke, rotation: rotation,
                        placement: placement, offset: offset, smooth: smooth)
            case let .svgMarker(asset, size, rotation, placement, fill, stroke, offset, _):
                .svgMarker(asset: asset, size: size, rotation: rotation, placement: placement,
                           fill: fill, stroke: stroke, offset: offset, smooth: smooth)
            default: nil
            }
        }
    }

    private var markerShape: Binding<MarkerShapeSpec> {
        part(.circle) {
            if case let .marker(shape, _, _, _, _, _, _, _) = $0 { shape } else { nil }
        } set: { layer, value in
            if case let .marker(_, size, fill, stroke, rotation, placement, offset, smooth) = layer {
                .marker(shape: value, size: size, fill: fill, stroke: stroke,
                        rotation: rotation, placement: placement, offset: offset, smooth: smooth)
            } else { nil }
        }
    }

    private var svgMarkerSize: Binding<NumberValue> {
        part(.constant(defaults.markerSize)) {
            if case let .svgMarker(_, size, _, _, _, _, _, _) = $0 { size } else { nil }
        } set: { layer, value in
            if case let .svgMarker(asset, _, rotation, placement, fill, stroke, offset, smooth) = layer {
                .svgMarker(asset: asset, size: value, rotation: rotation, placement: placement,
                           fill: fill, stroke: stroke, offset: offset, smooth: smooth)
            } else { nil }
        }
    }

    private var markerSize: Binding<NumberValue> {
        part(.constant(defaults.markerSize)) {
            if case let .marker(_, size, _, _, _, _, _, _) = $0 { size } else { nil }
        } set: { layer, value in
            if case let .marker(shape, _, fill, stroke, rotation, placement, offset, smooth) = layer {
                .marker(shape: shape, size: value, fill: fill, stroke: stroke,
                        rotation: rotation, placement: placement, offset: offset, smooth: smooth)
            } else { nil }
        }
    }

    private var markerFill: Binding<ColorValue> {
        part(.constant(defaults.markerFill)) {
            if case let .marker(_, _, fill, _, _, _, _, _) = $0 { fill } else { nil }
        } set: { layer, value in
            if case let .marker(shape, size, _, stroke, rotation, placement, offset, smooth) = layer {
                .marker(shape: shape, size: size, fill: value, stroke: stroke,
                        rotation: rotation, placement: placement, offset: offset, smooth: smooth)
            } else { nil }
        }
    }

    private var markerOutlineSpec: Binding<StrokeSpec?> {
        part(nil) {
            if case let .marker(_, _, _, stroke, _, _, _, _) = $0 { .some(stroke) } else { nil }
        } set: { layer, value in
            if case let .marker(shape, size, fill, _, rotation, placement, offset, smooth) = layer {
                .marker(shape: shape, size: size, fill: fill, stroke: value,
                        rotation: rotation, placement: placement, offset: offset, smooth: smooth)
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
            shield: nil, suppressDuplicates: false,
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

/// A stroke's colour, width, dash pattern, caps and joins; also a marker's
/// outline. A line's stroke (`isLine`) also shows its offset, smoothing and
/// arrow heads, which a marker's outline does not take. A gradient has no
/// control yet and is carried through every edit.
private struct StrokeControls: View {
    @Binding var stroke: StrokeSpec
    let defaults: StrokeSpec
    let swatches: [Swatch]
    let isLine: Bool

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
                    validate: { Self.dash(from: $0) != nil },
                    invalidMessage: "Use nonnegative lengths, e.g. 4, 2.",
                    commit: { text in
                        guard let dash = Self.dash(from: text) else { return false }
                        stroke.dash = dash
                        return true
                    })
                    .frame(maxWidth: 110)
            }
            .help("Dash and gap lengths in points, separated by commas (4, 2); empty for a solid line")
            Picker("Cap", selection: $stroke.cap) {
                Text("Butt").tag(LineCapSpec.butt)
                Text("Round").tag(LineCapSpec.round)
                Text("Square").tag(LineCapSpec.square)
            }
            .help("How line ends and dash ends are drawn")
            Picker("Join", selection: $stroke.join) {
                Text("Miter").tag(LineJoinSpec.miter)
                Text("Round").tag(LineJoinSpec.round)
                Text("Bevel").tag(LineJoinSpec.bevel)
            }
            .help("How corners are drawn")
            if isLine {
                NumberProperty(
                    title: "Offset", unit: "pt", value: $stroke.offset, defaultValue: 0,
                    range: -100...100, step: 0.5)
                    .help("Points beside the line: positive to the left of its direction, negative to the right")
                Stepper("Smoothing: \(stroke.smooth)", value: smooth, in: 0...4)
                    .help("Chaikin corner-cutting iterations; the line's ends stay put")
                Toggle("Arrow at start", isOn: arrowAtStart)
                Toggle("Arrow at end", isOn: arrowAtEnd)
                if let arrows = stroke.arrows {
                    Group {
                        Stepper(
                            "Head size: \(arrows.size.formatted(.number.precision(.fractionLength(0...1)))) × width",
                            value: arrowSize, in: 1...20, step: 0.5)
                        Toggle("Filled heads", isOn: arrowClosed)
                    }
                    .padding(.leading, 12)
                }
            }
        }
    }

    private var smooth: Binding<Int> {
        Binding(get: { Int(stroke.smooth) }, set: { stroke.smooth = UInt8(clamping: max(0, min(4, $0))) })
    }

    /// Turning both ends off drops the arrows; turning one on starts from a
    /// filled head four widths long, as the engine's default.
    private func arrowEnd(_ keyPath: WritableKeyPath<ArrowsSpec, Bool>) -> Binding<Bool> {
        Binding(get: { stroke.arrows?[keyPath: keyPath] ?? false }, set: { on in
            var arrows = stroke.arrows ?? ArrowsSpec(start: false, end: false, size: 4, closed: true)
            arrows[keyPath: keyPath] = on
            stroke.arrows = arrows.start || arrows.end ? arrows : nil
        })
    }

    private var arrowAtStart: Binding<Bool> { arrowEnd(\.start) }
    private var arrowAtEnd: Binding<Bool> { arrowEnd(\.end) }

    private var arrowSize: Binding<Double> {
        Binding(get: { stroke.arrows?.size ?? 4 }, set: { stroke.arrows?.size = ($0 * 10).rounded() / 10 })
    }

    private var arrowClosed: Binding<Bool> {
        Binding(get: { stroke.arrows?.closed ?? true }, set: { stroke.arrows?.closed = $0 })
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

// MARK: - Properties

/// "ƒ": whether a property is SQL rather than a constant.
private struct SQLToggle: View {
    let title: String
    @Binding var isSQL: Bool
    @Environment(\.inspectorPresentationContext) private var presentation

    var body: some View {
        Toggle(isOn: $isSQL) {
            Text("ƒ").italic()
        }
        .toggleStyle(.button)
        .controlSize(.small)
        .disabled(presentation?.hasPendingFields == true)
        .accessibilityLabel("\(title) SQL expression")
        .accessibilityValue(isSQL ? "Expression" : "Constant")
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
                    Text(color.hex.uppercased()).font(.callout.monospacedDigit())
                        .textSelection(.enabled).fixedSize()
                        .accessibilityLabel("sRGB \(color.hex)")
                    ColorPicker(title, selection: Binding(get: { color.color }, set: { picked in
                        if let c = StyleColor(picked) { value = .constant(c) }
                    }))
                    .labelsHidden()
                }
                SQLToggle(title: title, isSQL: isSQL)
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
                    StudioMeasurement(title: title, unit: unit, value: binding, range: range, step: step)
                } else if !unit.isEmpty {
                    Text(unit).foregroundStyle(.secondary).fixedSize()
                }
                SQLToggle(title: title, isSQL: isSQL)
            }
            if case let .sql(sql) = value {
                let name = unit.isEmpty ? title : "\(title) (\(unit))"
                StyleSQLField(title: name, kind: .number, sql: sql, prompt: "SQL giving a number") { value = .sql($0) }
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
                SQLToggle(title: title, isSQL: isSQL)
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
/// on after DuckDB accepts the expression. Recheck synchronously at
/// commit, including Save, because the typing verdict is debounced.
struct StyleSQLField: View {
    let title: String
    let kind: StyleSqlKind
    let sql: String
    let prompt: String
    let commit: (String) -> Void
    @Environment(\.styleSQLContext) private var context
    @Environment(\.pendingDocumentEdits) private var pendingEdits
    @Environment(\.inspectorPresentationContext) private var presentation
    @State private var draft: String
    @State private var rejected = false
    @State private var pendingSave = PendingDocumentEdit()
    @State private var rawDraft = PendingTerrainEdit()
    @State private var fieldID = UUID()

    init(title: String, kind: StyleSqlKind, sql: String, prompt: String, commit: @escaping (String) -> Void) {
        self.title = title; self.kind = kind; self.sql = sql; self.prompt = prompt; self.commit = commit
        _draft = State(initialValue: sql)
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            ExpressionField(layerID: context?.layerID ?? "", kind: kind, text: editedDraft, prompt: prompt,
                        accessibilityName: kind == .filter ? title : "\(title) SQL", onCommit: send, onCancel: cancel)
            if rejected {
                HStack {
                    Text("\(title) not applied").foregroundStyle(.secondary)
                    Spacer()
                    Button("Revert Field") {
                        pendingSave.cancel()
                        rawDraft.clear()
                        presentation?.setPending(fieldID, false)
                        rejected = false
                        draft = sql
                    }.buttonStyle(.link)
                }.font(.caption)
            }
        }
        .onChange(of: sql) { _, new in
            pendingSave.cancel(); rawDraft.clear(); presentation?.setPending(fieldID, false)
            draft = new; rejected = false
        }
            .onDisappear { if presentation?.suppressesImplicitCommit != true { pendingSave.cancel(); rawDraft.clear(); presentation?.setPending(fieldID, false) } }
    }
    private var editedDraft: Binding<String> {
        Binding(get: { draft }, set: { value in
            draft = value; rejected = false; pendingSave.cancel(); rawDraft.clear()
            presentation?.setPending(fieldID, value != sql)
            guard value != sql else { return }
            if let document = presentation?.document {
                rawDraft.set(in: document.inspectorEdits, validate: {
                    do { try validateDraft() }
                    catch { rejected = true; throw error }
                }, commit: { commit(draft); presentation?.setPending(fieldID, false) },
                discard: { presentation?.setPending(fieldID, false) })
            } else { pendingSave.set(in: pendingEdits, phase: .text, action: send) }
        })
    }
    private func validateDraft() throws {
        if draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            if kind == .filter { return }
            throw InspectorDraftError(title: title)
        }
        if let context, let problem = try context.engine.checkStyleSql(layerId: context.layerID, kind: kind, sql: draft) {
            throw StyleExpressionError(field: title, reason: problem)
        }
    }
    private func send() {
        guard presentation?.suppressesImplicitCommit != true else { return }
        do {
            if presentation != nil {
                guard rawDraft.isPending else { return }
                try rawDraft.submitField()
                context?.finishField()
            } else {
                pendingSave.cancel()
                guard draft != sql else { return }
                try validateDraft()
                commit(draft)
            }
            rejected = false
        } catch { rejected = true }
    }
    private func cancel() {
        if let presentation { presentation.withoutImplicitCommit { presentation.dismissFocus?() } }
        else { pendingSave.cancel(); draft = sql }
    }
}

private struct StyleExpressionError: LocalizedError {
    let field: String
    let reason: String
    var errorDescription: String? { "Correct \(field) before continuing. \(reason)" }
}

/// Existing field/value owners retain text and typing Undo while the shell changes tabs.
struct CommitTextField: View {
    @Environment(\.styleSQLContext) private var style
    let title: String
    let text: String
    var prompt: String?
    var validate: (String) -> Bool = { _ in true }
    var invalidMessage: String?
    var onDismiss: (() -> Void)?
    let commit: (String) -> Bool

    /// SwiftUI can replay a previous row value while reconciling a List.
    /// Bind to one live buffer so that replay cannot reset a native selection.
    @MainActor @Observable fileprivate final class Draft { var value = "" }

    @State private var draft = Draft()
    @State private var appeared = false
    @State private var error: String?
    @Environment(\.pendingDocumentEdits) private var pendingEdits
    @Environment(\.inspectorPresentationContext) private var presentation
    @State private var pendingSave = PendingDocumentEdit()
    @State private var rawDraft = PendingTerrainEdit()
    @State private var fieldID = UUID()

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            SQLTextView(text: editedDraft, prompt: prompt ?? "", accessibilityName: title,
                        columns: [], helpers: [], onCommit: send, onCancel: cancel,
                        singleLine: true, selectOnMount: onDismiss != nil)
            if let error { StudioNotice(text: error, isError: true) }
        }
        .onAppear { if !appeared { appeared = true; draft.value = text } }
        .onChange(of: text) { _, new in pendingSave.cancel(); rawDraft.clear(); presentation?.setPending(fieldID, false); draft.value = new; error = nil }
        .onDisappear { if presentation?.suppressesImplicitCommit != true { pendingSave.cancel(); rawDraft.clear(); presentation?.setPending(fieldID, false) } }
    }
    private var editedDraft: Binding<String> {
        Binding(get: { draft.value }, set: { value in
            draft.value = value; error = nil; pendingSave.cancel(); rawDraft.clear()
            presentation?.setPending(fieldID, value != text)
            guard value != text else { return }
            if let document = presentation?.document {
                rawDraft.set(in: document.inspectorEdits, validate: {
                    guard validate(draft.value) else { throw InspectorDraftError(title: title) }
                }, commit: {
                    guard commit(draft.value) else { throw InspectorDraftError(title: title) }
                    presentation?.setPending(fieldID, false)
                }, discard: { presentation?.setPending(fieldID, false) })
            } else { pendingSave.set(in: pendingEdits, phase: .text, action: send) }
        })
    }
    private func send() {
        guard presentation?.suppressesImplicitCommit != true else { return }
        if draft.value == text, let onDismiss { onDismiss(); return }
        if presentation != nil {
            do {
                guard rawDraft.isPending else { return }
                if let style {
                    try rawDraft.submitField()
                    style.finishField()
                } else { try rawDraft.flush() }
                error = nil
            } catch { self.error = validate(draft.value) ? error.localizedDescription : invalidMessage ?? error.localizedDescription }
        } else {
            pendingSave.cancel()
            guard draft.value != text else { return }
            if !validate(draft.value) || !commit(draft.value) {
                error = invalidMessage ?? InspectorDraftError(title: title).localizedDescription
            }
        }
    }
    private func cancel() {
        if let onDismiss {
            pendingSave.cancel()
            rawDraft.clear()
            presentation?.setPending(fieldID, false)
            onDismiss()
            return
        }
        if let presentation { presentation.withoutImplicitCommit { presentation.dismissFocus?() } }
        else { pendingSave.cancel(); draft.value = text }
    }
}
