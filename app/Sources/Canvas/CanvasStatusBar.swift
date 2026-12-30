// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

/// A reserved strip below the composer. Zoom uses the same actions as View.
struct CanvasStatusBar: View {
    let document: MapDocument
    let model: CanvasInspection
    let board: BoardPresentation
    let zoom: (Int) -> Void
    let locate: () -> Void
    let retry: () -> Void
    private var separateSelection: Bool { board.active && board.tool != .pan }
    @State private var details = false

    static let height: CGFloat = 28
    private var state: DocumentState { document.state }
    private var scale: String {
        let n = state.scaleDenominator
        guard model.frame != nil, n.isFinite, n > 0 else { return "—" }
        return "1∶" + n.formatted(.number.precision(.fractionLength(n < 10 ? 2 : 0)))
    }

    private var coordinates: String {
        guard let frame = model.frame else { return "Updating map…" }
        let p = model.pointer ?? CGPoint(x: frame.size.width/2, y: frame.size.height/2)
        let xy = frame.coordinate(p)
        let format = FloatingPointFormatStyle<Double>.number.precision(.fractionLength(frame.precision)).grouping(.never)
        return (model.pointer == nil ? "Center  " : "") + xy.x.formatted(format) + "   " + xy.y.formatted(format)
    }

    private var crs: String {
        let short = state.crs.count < 32 ? state.crs : "Custom CRS"
        return short + " · " + (model.horizontalUnit ?? "map units")
    }

    private var status: [String] {
        var messages = state.renderWarnings
        if let failure = model.failure { messages.insert(failure, at: 0) }
        for item in state.terrainRenderStatus {
            if let reason = item.diagnostic, !reason.isEmpty { messages.append(reason) }
            else if item.displayedQuality == .preview { messages.append("Displaying terrain preview") }
            else if item.displayedQuality == nil { messages.append("Preparing terrain") }
        }
        return messages
    }

    private var selection: String {
        guard let selected = model.selection else { return "" }
        if model.checking { return "Locating…" }
        guard model.box != nil else { return "Bounds unavailable" }
        return (separateSelection ? "Table · " : "") + "\(selected.ids.count) selected" + (model.painted == nil ? " · not visible" : "")
    }

    var body: some View {
        HStack(spacing: 7) {
            control("Zoom Out", "minus") { zoom(-1) }
            Button(model.frame == nil ? "Fit" : scale) { zoom(0) }
                .accessibilityLabel("Zoom to Fit").accessibilityValue(scale)
                .help("Map scale in points. Zoom to Fit (⌘0)")
                .fixedSize()
            control("Zoom In", "plus") { zoom(1) }
            Divider().frame(height: 13)
            if model.failure != nil {
                Button("Retry Preview", action: retry)
                    .help(model.failure ?? "Retry Preview")
            } else if let text = model.probe {
                Button { model.clearProbe() } label: { Label(text, systemImage: "xmark.circle") }
                    .help("Clear inspection · \(text)").accessibilityLabel("Clear inspection, \(text)")
            } else {
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 10) {
                        Text(coordinates)
                        Text(crs).foregroundStyle(.secondary)
                    }.fixedSize()
                    Text(coordinates)
                }
                .accessibilityElement(children: .ignore)
                .accessibilityAddTraits(.isStaticText)
                .accessibilityLabel(model.pointer == nil ? "Map center" : "Pointer coordinates")
                .accessibilityValue(coordinates + ", " + crs)
                .help("\(coordinates) · \(crs). Option-click with Pan to inspect painted features.")
            }
            Spacer(minLength: 0)
            if model.selection != nil {
                Button(action: locate) {
                    ViewThatFits {
                        Label(selection, systemImage: "scope").fixedSize()
                        Image(systemName: "scope")
                    }
                }.disabled(!model.canZoom)
                    .accessibilityLabel(separateSelection ? "Zoom to Table Selection" : "Zoom to Selection").accessibilityValue(selection)
                    .help("\(selection) · Zoom to Selection")
            }
            Button { details.toggle() } label: {
                Image(systemName: status.isEmpty ? "info.circle" : "exclamationmark.triangle.fill")
                    .foregroundStyle(status.isEmpty ? AnyShapeStyle(.secondary) : AnyShapeStyle(.orange))
                    .frame(width: 21, height: 21)
            }.accessibilityLabel("Map status").accessibilityValue(status.first ?? (model.frame == nil ? "Updating" : "Ready"))
                .help(status.first ?? "Map scale, coordinates and rendering")
                .popover(isPresented: $details) {
                    ScrollView {
                        VStack(alignment: .leading, spacing: 8) {
                            Text("Map status").font(.headline)
                            Text("\(scale) · \(crs)")
                            Text(coordinates)
                            if let selected = model.selection {
                                let name = state.layers.first { $0.id == selected.layer }?.name ?? "Layer unavailable"
                                Text("\(name) · \(selected.ids.count) selected")
                                Text("Solid outline shows selection bounds. Dashed outline shows inspected bounds.")
                            }
                            Text("Option-click with Pan to inspect painted features without changing the selection.")
                            Divider()
                            if status.isEmpty { Text(model.frame == nil ? "Updating map…" : "Map ready") }
                            ForEach(status.indices, id: \.self) { index in Text(status[index]) }
                            if model.failure != nil { Button("Retry Preview") { details = false; retry() }.buttonStyle(.bordered) }
                        }.frame(maxWidth: .infinity, alignment: .leading).padding()
                    }.font(.body).lineLimit(nil).frame(width: 310, height: 235)
                }
        }
        .padding(.horizontal, 9).frame(maxWidth: .infinity, maxHeight: .infinity)
        .font(.system(size: 11)).monospacedDigit().lineLimit(1).buttonStyle(.plain)
        .background(.bar).overlay(alignment: .top) { Divider() }
        .task(id: state.crs) {
            let code = state.crs
            model.horizontalUnit = nil
            let result = await Task.detached(priority: .utility) { [engine = document.engine] in
                engine.horizontalUnit(crs: code)
            }.value
            if !Task.isCancelled && code == state.crs { model.horizontalUnit = result }
        }
    }

    private func control(_ title: String, _ icon: String, action: @escaping () -> Void) -> some View {
        Button(action: action) { Image(systemName: icon).frame(width: 19, height: 21).contentShape(Rectangle()) }
            .help(title).accessibilityLabel(title)
    }
}
