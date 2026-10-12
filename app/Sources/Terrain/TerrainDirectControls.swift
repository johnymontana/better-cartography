// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// A numeric field never clamps its stored value to the convenient slider.
/// Field text belongs to the editor's error-aware pending draft.
struct TerrainNumberControl: View {
    let title: String
    let unit: String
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

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack {
                Text(title)
                Spacer()
                TextField(title, text: $text)
                    .multilineTextAlignment(.trailing)
                    .frame(width: 115)
                    .focused($focused)
                    .onSubmit(accept)
                    .onExitCommand(perform: cancel)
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
        .onChange(of: focused) { was, now in if was && !now { accept() } }
        .onChange(of: requestFocus) { _, requested in if requested { focused = true } }
        .onChange(of: focusSerial) { _, _ in if requestFocus { focused = true } }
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
    @State private var dragging = false

    var body: some View {
        GeometryReader { geometry in
            let center = CGPoint(x: geometry.size.width / 2, y: geometry.size.height / 2)
            let radius = min(center.x, center.y) - 16
            let radians = value * .pi / 180
            ZStack {
                Circle().stroke(.secondary, lineWidth: 1).padding(16)
                Text("N").font(.caption).position(x: center.x, y: 7)
                Path { path in
                    path.move(to: center)
                    path.addLine(to: CGPoint(x: center.x + sin(radians) * radius,
                                            y: center.y - cos(radians) * radius))
                }.stroke(Color.accentColor, lineWidth: 3)
                Circle().fill(Color.accentColor).frame(width: 9, height: 9).position(center)
            }
            .contentShape(Rectangle())
            .gesture(DragGesture(minimumDistance: 0).onChanged { drag in
                if !dragging { dragging = true; editingChanged(true) }
                let degrees = atan2(drag.location.x - center.x, center.y - drag.location.y) * 180 / .pi
                changed(degrees < 0 ? degrees + 360 : degrees)
            }.onEnded { _ in dragging = false; editingChanged(false) })
        }
        .frame(width: 112, height: 112)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Light azimuth, clockwise from processing-grid north")
        .accessibilityValue("\(value.formatted()) degrees")
        .accessibilityHint("Use the adjacent azimuth number field for keyboard entry.")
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
