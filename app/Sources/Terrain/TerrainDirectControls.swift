// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// A numeric field never clamps its stored value to the convenient slider.
/// Pending text belongs to the draft; the active native editor also keeps its
/// lexical spelling across a successful autosave of that draft.
struct TerrainNumberControl: View {
    let title: String
    let unit: String
    let field: TerrainDraftFieldCallbacks
    @Binding var text: String
    let value: Double
    var slider: ClosedRange<Double>? = nil
    var sliderStep: Double? = nil
    let valueChanged: (Double) -> Void
    let editingChanged: (Bool) -> Void
    let accept: () -> Void
    let cancel: () -> Void
    var requestFocus = false
    var focusSerial: UInt64 = 0
    @FocusState private var focused: Bool
    @State private var editingText: String?

    private var fieldText: Binding<String> {
        Self.editingBinding(text: $text, retained: $editingText, field: field)
    }

    /// The same captured callback lifetime protects both presentation and model
    /// state. An accepted field keeps its native identity but retires old events.
    static func editingBinding(text: Binding<String>, retained: Binding<String?>,
                               field: TerrainDraftFieldCallbacks) -> Binding<String> {
        Binding(get: { retained.wrappedValue ?? text.wrappedValue }, set: { next in
            field.perform {
                // A binding refresh is not another keystroke or engine command.
                guard next != (retained.wrappedValue ?? text.wrappedValue) else { return }
                retained.wrappedValue = next
                text.wrappedValue = next
            }
        })
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack {
                Text(title)
                Spacer()
                TextField(title, text: fieldText)
                    .multilineTextAlignment(.trailing)
                    .frame(width: 115)
                    .focused($focused)
                    .onSubmit { field.perform(accept) }
                    .onExitCommand { field.perform(cancel) }
                    .accessibilityLabel(unit.isEmpty ? title : "\(title), \(unit)")
                if !unit.isEmpty { Text(unit).foregroundStyle(.secondary).frame(minWidth: 28, alignment: .leading) }
            }
            // An out-of-span stored value remains editable in the number box.
            // Do not let a Slider clamp that value merely by being displayed.
            if let slider, value.isFinite, slider.contains(value), slider.lowerBound < slider.upperBound {
                sliderControl(slider)
                    .accessibilityLabel(unit.isEmpty ? title : "\(title), \(unit)")
                    .accessibilityValue("\(value.formatted()) \(unit)")
            }
        }
        .onChange(of: focused) { was, now in
            field.perform {
                if now { editingText = text }
                else if was {
                    accept()
                    // A rejected draft still owns its invalid raw text. A valid
                    // accepted value can be formatted once editing really ends.
                    editingText = nil
                }
            }
        }
        .onChange(of: value) { _, _ in adoptAuthoritativeText() }
        .onChange(of: text) { _, _ in adoptAuthoritativeText() }
        .onChange(of: requestFocus) { _, requested in field.perform { if requested { focused = true } } }
        .onChange(of: focusSerial) { _, _ in field.perform { if requestFocus { focused = true } } }
    }

    private func adoptAuthoritativeText() {
        field.perform {
            guard let editingText, editingText != text else { return }
            // While the draft owns this spelling (including invalid text), keep
            // it. After acceptance, own typing has the same parsed value. A
            // slider/color picker may instead have changed the authoritative value
            // before autosave; observe the text clear too, even if value is stable.
            if Double(editingText.trimmingCharacters(in: .whitespacesAndNewlines)) != value {
                self.editingText = nil
            }
        }
    }

    @ViewBuilder private func sliderControl(_ range: ClosedRange<Double>) -> some View {
        if let sliderStep, sliderStep.isFinite, sliderStep > 0 {
            Slider(value: Binding(get: { value }, set: valueChanged), in: range, step: sliderStep,
                   onEditingChanged: editingChanged)
        } else {
            Slider(value: Binding(get: { value }, set: valueChanged), in: range, onEditingChanged: editingChanged)
        }
    }
}

/// The compass is an input device, not another illumination implementation.
/// Its angle is clockwise from processing-grid north; the engine validates it.
struct TerrainAzimuthControl: View {
    let value: Double
    let changed: (Double) -> Void
    let editingChanged: (Bool) -> Void
    let cancel: () -> Void
    @State private var dragging = false
    @GestureState private var tracking = false
    @State private var lastUpdate: ContinuousClock.Instant?

    private func interrupted() {
        guard dragging else { return }
        dragging = false
        lastUpdate = nil
        cancel()
    }
    @Environment(\.accessibilityDifferentiateWithoutColor) private var distinguish

    var body: some View {
        GeometryReader { geometry in
            let center = CGPoint(x: geometry.size.width / 2, y: geometry.size.height / 2)
            let radius = min(center.x, center.y) - 19
            let radians = value * .pi / 180
            let sun = CGPoint(x: center.x + sin(radians) * radius, y: center.y - cos(radians) * radius)
            ZStack {
                Circle().fill(.quaternary).padding(19)
                ForEach(0..<24, id: \.self) { tick in
                    Capsule().fill(.secondary).frame(width: tick % 6 == 0 ? 2 : 1, height: tick % 3 == 0 ? 7 : 3)
                        .offset(y: -radius + 3.5).rotationEffect(.degrees(Double(tick) * 15))
                }
                ForEach(0..<4, id: \.self) { tick in
                    let a = Double(tick) * .pi / 2
                    Text(["N", "E", "S", "W"][tick]).font(.caption.weight(.semibold))
                        .position(x: center.x + sin(a) * (radius + 12), y: center.y - cos(a) * (radius + 12))
                }
                Path { path in path.move(to: center); path.addLine(to: sun) }
                    .stroke(.primary, style: StrokeStyle(lineWidth: 1.5, lineCap: .round))
                Circle().fill(.primary).frame(width: 6, height: 6).position(center)
                Image(systemName: "sun.max.fill").foregroundStyle(distinguish ? Color.primary : .orange)
                    .font(.system(size: 15, weight: .medium)).padding(3).background(.regularMaterial, in: Circle())
                    .position(sun)
            }
            .contentShape(Circle())
            .gesture(DragGesture(minimumDistance: 0)
                .updating($tracking) { _, live, _ in live = true }
                .onChanged { drag in
                guard let degrees = LightBearing.degrees(at: drag.location, center: center) else { return }
                if !dragging { dragging = true; editingChanged(true) }
                let now = ContinuousClock.now
                if let lastUpdate, lastUpdate.duration(to: now) < .milliseconds(32) { return }
                lastUpdate = now
                changed(degrees)
            }.onEnded { drag in
                guard dragging else { return }
                dragging = false
                lastUpdate = nil
                if let degrees = LightBearing.degrees(at: drag.location, center: center) { changed(degrees) }
                editingChanged(false)
            })
            .onChange(of: tracking) { if !tracking { interrupted() } }
            .onDisappear(perform: interrupted)
        }
        .frame(width: 132, height: 132)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Light azimuth, clockwise from processing-grid north")
        .accessibilityValue("\(value.formatted()) degrees")
        .accessibilityHint("Use the adjacent azimuth number field for keyboard entry.")
        .accessibilityAdjustableAction { direction in
            editingChanged(true)
            changed(LightBearing.step(value, by: direction == .increment ? 1 : -1))
            editingChanged(false)
        }
    }
}

/// Direct curve handles complement the accessible numeric point table.
/// Crossing a neighbouring X is passed to Rust as an invalid candidate; points
/// are never silently reordered and non-monotone Y remains representable.
struct TerrainCurveControl: View {
    let points: [TerrainPairSpec]
    let changed: ([TerrainPairSpec]) -> Void
    let editingChanged: (Bool) -> Void
    @State private var dragged: Int?

    var body: some View {
        GeometryReader { geometry in
            ZStack {
                Rectangle().fill(.quaternary)
                Path { path in
                    for (index, point) in points.enumerated() {
                        let location = CGPoint(x: point.first * geometry.size.width,
                                               y: (1 - point.second) * geometry.size.height)
                        if index == 0 { path.move(to: location) } else { path.addLine(to: location) }
                    }
                }.stroke(Color.accentColor, lineWidth: 2)
                ForEach(Array(points.enumerated()), id: \.offset) { index, point in
                    Circle().fill(Color.accentColor).frame(width: 10, height: 10)
                        .position(x: point.first * geometry.size.width, y: (1 - point.second) * geometry.size.height)
                        .gesture(DragGesture(minimumDistance: 0, coordinateSpace: .named("terrain-curve"))
                            .onChanged { drag in
                                guard geometry.size.width > 0, geometry.size.height > 0 else { return }
                                if dragged == nil { dragged = index; editingChanged(true) }
                                var next = points
                                next[index] = TerrainPairSpec(first: min(1, max(0, drag.location.x / geometry.size.width)),
                                                              second: min(1, max(0, 1 - drag.location.y / geometry.size.height)))
                                changed(next)
                            }.onEnded { _ in dragged = nil; editingChanged(false) })
                        .accessibilityHidden(true)
                }
            }.coordinateSpace(name: "terrain-curve")
        }
        .frame(height: 150)
        .padding(6)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Tone curve. Edit point coordinates in the table below.")
    }
}
