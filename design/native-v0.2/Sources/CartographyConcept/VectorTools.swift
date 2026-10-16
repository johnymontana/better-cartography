import SwiftUI

/// Floating path-editing bar shown while editing anchors.
struct VectorBar: View {
    @Bindable var model: ConceptModel

    var body: some View {
        let route = model.state.route
        let n = model.selectedNode.flatMap { $0 < route.nodeCount ? $0 : nil }
        HStack(spacing: 2) {
            ForEach(NodeKind.allCases) { kind in
                barButton(kind.symbol, "\(kind.name) anchor", active: n.map { route.kinds[$0] == kind } ?? false, disabled: n == nil) {
                    if let n { model.routeCommand("Convert to \(kind.name)") { $0.setKind(n, kind) } }
                }
            }
            divider
            barButton("pencil.tip.crop.circle.badge.plus", "Add anchor — click on the path", active: model.tool == .pen) {
                model.tool = model.tool == .pen ? .direct : .pen
            }
            barButton("minus.circle", "Delete anchor", disabled: n == nil || route.nodeCount <= 2) {
                if let n {
                    model.routeCommand("Delete Anchor") { $0.deleteNode(n) }
                    model.selectedNode = nil
                }
            }
            barButton("arrow.left.arrow.right", "Reverse path direction") {
                model.routeCommand("Reverse Direction") { $0.reverse() }
                if let n { model.selectedNode = route.nodeCount - 1 - n }
            }
            divider
            barButton("magnet", "Snap anchors to source vertices", active: model.snapToSource) { model.snapToSource.toggle() }
            barButton("point.3.connected.trianglepath.dotted", "Show source geometry (trails.gpkg)", active: model.showSource) {
                model.showSource.toggle()
            }
            divider
            Menu {
                Button("Ease the Bend at the Pass") { model.ask("Give the pass a gentler bend") }
                Button("Generalize for 1:50 000") { model.ask("Generalize the route for 1:50 000") }
                Button("Fit Route to Source") { model.ask("Fit the route to the source geometry") }
            } label: {
                Label("Assist", systemImage: "sparkles")
            }
            .menuStyle(.borderlessButton)
            .fixedSize()
            .padding(.horizontal, 6)
            .help("Ask the on-device assistant to propose a geometry change")
        }
        .padding(.horizontal, 8)
        .frame(height: 40)
        .glassEffect(.regular, in: .capsule)
    }

    private var divider: some View {
        Divider().frame(height: 20).padding(.horizontal, 4)
    }

    private func barButton(_ symbol: String, _ help: String, active: Bool = false, disabled: Bool = false,
                           action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: symbol)
                .symbolRenderingMode(.monochrome)
                .font(.system(size: 14, weight: .medium))
                .frame(width: 30, height: 28)
                .background(active ? AnyShapeStyle(.tint.opacity(0.22)) : AnyShapeStyle(.clear), in: .rect(cornerRadius: 8))
                .foregroundStyle(active ? AnyShapeStyle(.tint) : AnyShapeStyle(.primary))
        }
        .buttonStyle(.plain)
        .disabled(disabled)
        .opacity(disabled ? 0.35 : 1)
        .help(help)
    }
}

/// Readout pill under the bar: what is selected and where.
struct AnchorReadout: View {
    @Bindable var model: ConceptModel

    var body: some View {
        let route = model.state.route
        HStack(spacing: 8) {
            if let n = model.selectedNode, n < route.nodeCount {
                let a = route.anchor(n)
                Image(systemName: route.kinds[n].symbol)
                Text("Anchor \(n + 1) of \(route.nodeCount) · \(route.kinds[n].name)")
                Text("E \(Int(Ground.easting(a)))  N \(Int(Ground.northing(a)))").monospacedDigit().foregroundStyle(.secondary)
                Text("· \(Int(SourceLine.distanceMetres(from: a).rounded())) m from source").foregroundStyle(.secondary)
            } else {
                Image(systemName: "hand.point.up.left")
                Text(model.tool == .pen ? "Click the path to add an anchor" : "Click an anchor to edit it · drag handles to shape the curve")
                    .foregroundStyle(.secondary)
            }
        }
        .font(.caption)
        .padding(.horizontal, 12).padding(.vertical, 6)
        .glassEffect(.regular, in: .capsule)
    }
}

/// Inspector sections for the High Route path while editing anchors.
struct PathInspectorSections: View {
    @Bindable var model: ConceptModel

    var body: some View {
        let route = model.state.route
        if let n = model.selectedNode, n < route.nodeCount {
            let a = route.anchor(n)
            Section("Anchor \(n + 1) of \(route.nodeCount)") {
                Picker("Type", selection: Binding(
                    get: { route.kinds[n] },
                    set: { k in model.routeCommand("Convert to \(k.name)") { $0.setKind(n, k) } })) {
                    ForEach(NodeKind.allCases) { k in Label(k.name, systemImage: k.symbol).tag(k) }
                }
                .pickerStyle(.segmented)
                coordinate("Easting", Ground.easting(a)) { e in
                    model.routeCommand("Move Anchor") { $0.moveAnchor(n, to: Ground.unit(e: e, n: Ground.northing(a))) }
                }
                coordinate("Northing", Ground.northing(a)) { v in
                    model.routeCommand("Move Anchor") { $0.moveAnchor(n, to: Ground.unit(e: Ground.easting(a), n: v)) }
                }
                if let h = route.inHandle(n) { handle("In handle", a, h) }
                if let h = route.outHandle(n) { handle("Out handle", a, h) }
                LabeledContent("Distance to source", value: "\(Int(SourceLine.distanceMetres(from: a).rounded())) m")
                HStack {
                    Button("Snap to Source") {
                        model.routeCommand("Snap Anchor to Source") { $0.moveAnchor(n, to: SourceLine.nearest(to: a)) }
                    }
                    Spacer()
                    Button("Delete Anchor", role: .destructive) {
                        model.routeCommand("Delete Anchor") { $0.deleteNode(n) }
                        model.selectedNode = nil
                    }
                    .disabled(route.nodeCount <= 2)
                }
            }
        } else {
            Section("Anchors") {
                Text("Click an anchor on the map to edit it numerically. Corner anchors are squares, smooth are circles, symmetric are diamonds.")
                    .font(.callout).foregroundStyle(.secondary)
            }
        }
        Section("Path") {
            LabeledContent("Anchors", value: "\(route.nodeCount)")
            LabeledContent("Length", value: String(format: "%.2f km", route.lengthMetres / 1000))
            LabeledContent("Max deviation from source", value: "\(Int(route.deviationMetres.rounded())) m")
            Toggle("Show source geometry", isOn: $model.showSource)
            Toggle("Snap to source while dragging", isOn: $model.snapToSource)
            Button("Reverse Direction") { model.routeCommand("Reverse Direction") { $0.reverse() } }
        }
    }

    private func coordinate(_ title: String, _ value: Double, commit: @escaping (Double) -> Void) -> some View {
        LabeledContent(title) {
            HStack(spacing: 4) {
                TextField(title, value: Binding(get: { value }, set: commit), format: .number.precision(.fractionLength(1)).grouping(.never))
                    .labelsHidden()
                    .multilineTextAlignment(.trailing)
                    .monospacedDigit()
                    .frame(width: 110)
                Text("m").foregroundStyle(.secondary)
            }
        }
    }

    private func handle(_ title: String, _ a: CGPoint, _ h: CGPoint) -> some View {
        let dx = (h.x - a.x) * Ground.width, dy = (a.y - h.y) * Ground.height
        let angle = (atan2(dy, dx) * 180 / .pi + 360).truncatingRemainder(dividingBy: 360)
        return LabeledContent(title, value: "\(Int(hypot(dx, dy).rounded())) m · \(Int(angle.rounded()))°")
    }
}

/// The ordered appearance stack for the route (outer casing beneath inner stroke).
struct AppearanceStack: View {
    @Bindable var model: ConceptModel

    var body: some View {
        let s = model.state
        Section {
            row(color: s.trailColor, name: "Stroke", detail: String(format: "%.1f pt · round caps%@", s.trailWidth, s.trailDashed ? " · dashed" : ""), on: true)
            row(color: MapRenderer.paper, name: "Casing", detail: String(format: "%.1f pt total", s.trailWidth + s.casingWidth * 2), on: s.trailCasing)
        } header: {
            Text("Appearance")
        } footer: {
            Text("Drawn top to bottom. Casing width is the total outer width.")
        }
    }

    private func row(color: Color, name: String, detail: String, on: Bool) -> some View {
        HStack(spacing: 10) {
            Image(systemName: "line.3.horizontal").foregroundStyle(.tertiary)
            RoundedRectangle(cornerRadius: 3).fill(color).frame(width: 26, height: 12)
                .overlay(RoundedRectangle(cornerRadius: 3).strokeBorder(.separator))
            Text(name)
            Spacer()
            Text(detail).foregroundStyle(.secondary).monospacedDigit()
            Image(systemName: on ? "eye" : "eye.slash").foregroundStyle(.secondary)
        }
        .opacity(on ? 1 : 0.5)
    }
}
