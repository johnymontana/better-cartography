// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// ST-04. Keep titles in the accessibility heading rotor even in the small
/// subsections of Style. Titles and values can grow independently.
struct StudioHeading: View {
    let title: String
    var isTarget: Bool

    init(_ title: String, isTarget: Bool = false) {
        self.title = title
        self.isTarget = isTarget
    }

    var body: some View {
        Text(title)
            .font(isTarget ? .title3.weight(.semibold) : .headline)
            .fixedSize(horizontal: false, vertical: true)
            .accessibilityAddTraits(.isHeader)
    }
}

/// This is an ink key, never a render of the map. Dynamic colors keep the
/// expression mark. Do not imply that a representative feature was evaluated.
struct StudioSwatch: View {
    let value: ColorValue
    var isStroke = false
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.cartoAccessibilityPreview) private var preview

    var body: some View {
        let heavy = contrast == .increased || preview.increasedContrast
        ZStack {
            if let color = value.constantValue {
                if isStroke {
                    Capsule().fill(color.color).frame(height: 4)
                        .overlay(Capsule().stroke(.primary.opacity(heavy ? 0.9 : 0.4), lineWidth: heavy ? 1 : 0.5))
                } else {
                    RoundedRectangle(cornerRadius: 3).fill(color.color)
                        .overlay(RoundedRectangle(cornerRadius: 3).strokeBorder(.primary.opacity(heavy ? 0.9 : 0.4)))
                }
            } else {
                Image(systemName: "function").font(.callout)
            }
        }
        .frame(width: 22, height: 14)
        .accessibilityElement()
        .accessibilityLabel(value.constantValue?.hex ?? "Color from expression")
        .help(value.constantValue?.hex ?? "Color from expression")
    }
}

/// Keep a single field in the hierarchy as the inspector changes width.
/// AppKit owns input methods, numeric validation, selection and typing Undo.
struct StudioMeasurement: View {
    let title: String
    let unit: String
    @Binding var value: Double
    let range: ClosedRange<Double>
    let step: Double

    var body: some View {
        HStack(alignment: .top, spacing: 5) {
            InspectorNumberField(title: title, value: $value)
                .environment(\.studioMeasurementUnit, unit)
                .frame(minWidth: 72, idealWidth: 84, maxWidth: 106)
            if !unit.isEmpty {
                Text(unit).foregroundStyle(.secondary).fixedSize().padding(.top, 3)
                    .accessibilityHidden(true)
            }
            Stepper(title, value: $value, in: range, step: step)
                .labelsHidden()
                .accessibilityLabel("Adjust \(title)")
                .accessibilityValue("\(SQLLiteral.number(value)) \(unit)")
        }
        .layoutPriority(1)
    }
}

extension EnvironmentValues {
    @Entry var studioMeasurementUnit: String?
}

struct StudioNotice: View {
    let text: String
    var isError = false
    var body: some View {
        Label {
            Text(text).fixedSize(horizontal: false, vertical: true)
                .textSelection(.enabled)
        } icon: {
            Image(systemName: isError ? "xmark.octagon.fill" : "exclamationmark.triangle.fill")
                .foregroundStyle(isError ? Color.red : Color.orange)
        }
        .font(.callout)
        .accessibilityElement(children: .combine)
        .accessibilityLabel(isError ? "Error, \(text)" : "Render warning: \(text)")
    }
}

/// Multiple selection remains read-only here. The existing context menu
/// owns multi-layer actions, including their permission checks and Undo.
struct StudioLayerSelection: View {
    let layers: [LayerSummary]
    let state: DocumentState

    private func row(_ name: String, _ value: String) -> some View {
        VStack {
            LabeledContent(name, value: value)
                .accessibilityElement(children: .ignore)
                .accessibilityAddTraits(.isStaticText)
                .accessibilityLabel(name)
                .accessibilityValue(value)
        }
        .accessibilityElement(children: .contain)
    }

    static func common<Value: Equatable>(_ values: [Value], format: (Value) -> String) -> String {
        guard let first = values.first else { return "None" }
        return values.dropFirst().allSatisfy { $0 == first } ? format(first) : "Mixed"
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            StudioHeading("\(layers.count) layers selected", isTarget: true)
            row("Opacity", Self.common(layers.map(\.opacity)) {
                $0.formatted(.percent.precision(.fractionLength(0...2)))
            })
            row("Blend", Self.common(layers.map(\.blend), format: BlendModes.title))
            row("Visibility", Self.common(layers.map(\.visible)) { $0 ? "Visible" : "Hidden" })
            row("Edit lock", Self.common(layers.map { state.isLocked($0.id) }) { $0 ? "Locked" : "Unlocked" })
            row("Assistant", Self.common(layers.map { state.isProtectedFromAssistant($0.id) }) {
                $0 ? "Protected" : "Unprotected"
            })
            Divider()
            Text("Select one layer to edit its style. Use the Layers context menu for the selection.")
                .font(.callout).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
        .monospacedDigit()
        .padding(14)
    }
}

/// Docked panels normally inherit the AppKit sidebar material. Supply an
/// opaque backing without recreating any of the controls above it.
struct StudioPanel: ViewModifier {
    @Environment(\.accessibilityReduceTransparency) private var opaque
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.cartoAccessibilityPreview) private var preview
    #if CARTO_MAC_UI_SMOKE
    @Environment(\.inspectorPresentationContext) private var presentation
    #endif

    func body(content: Content) -> some View {
        #if CARTO_MAC_UI_SMOKE
        let options = presentation?.smokeAppearance ?? preview
        #else
        let options = preview
        #endif
        let solid = opaque || options.reduceTransparency || contrast == .increased || options.increasedContrast
        content
            .background(solid ? Color(nsColor: .windowBackgroundColor) : .clear)
            #if CARTO_MAC_UI_SMOKE
            .environment(\.cartoAccessibilityPreview, options)
            #endif
    }
}
