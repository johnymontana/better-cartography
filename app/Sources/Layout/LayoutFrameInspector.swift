// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

/// The inspector of one selected map frame (#847; board 19, callout 3, the
/// "Main Map · 1:25 000 / Map frame" header and its Contents section): the
/// frame's box in the workspace's unit, its centre in CRS units, its scale
/// 1 : N, the scale policy and the frame's CRS (read-only here: #850 sets
/// them through `art.frame.set`, the CLI and the assistant), Clip to frame,
/// and the map's clockwise rotation within the frame. Each accepted value is one engine undo
/// step (`art.node.set` for the box, `art.frame.set` for the view); the
/// project's map view is never touched. Edit Map Contents (and Done) enter
/// and leave contents mode (#852, `FrameContentsMode`). Board 19's Source
/// picker and Scale policy picker are not part of this build;
/// Frame Overrides is `FrameOverridesSection` (#859).
@MainActor
struct LayoutFrameInspector: View {
    @Bindable var model: LayoutWorkspaceModel
    let frame: LayoutFrameRecord

    var body: some View {
        Group {
            Section {
                LabeledContent {
                    Text("Map frame").foregroundStyle(.secondary)
                } label: {
                    Label("\(frame.name) · \(LayoutFrameRecord.scaleText(frame.scaleDenominator))", systemImage: "map")
                        .font(.headline)
                }
                .accessibilityElement(children: .combine)
                if frame.locked {
                    Label("Locked: unlock it to edit the frame.", systemImage: "lock")
                        .font(.callout).foregroundStyle(.secondary)
                }
            }
            Section("Frame") {
                length("X", frame.x, action: "Move Map Frame") { .x($0, of: frame) }
                length("Y", frame.y, action: "Move Map Frame") { .y($0, of: frame) }
                length("W", frame.width, action: "Resize Map Frame") { .width($0, of: frame) }
                length("H", frame.height, action: "Resize Map Frame") { .height($0, of: frame) }
            }
            Section {
                // #852: drag in the frame pans its map; Escape or Done returns.
                let editing = model.activeFrameContents?.frameID == frame.id
                Button(editing ? "Done" : "Edit Map Contents") {
                    if model.toggleFrameContents() { model.focusPageCanvas?() }
                }
                    .disabled(!model.canEditMapContents || model.activeFrameContents?.gesture != nil ||
                              model.activeFrameAnchorEditor?.hasDrag == true)
                    .help(editing ? "Return to moving the frame (Escape)"
                                  : "Drag in the frame to pan its map and pinch to zoom it; Escape returns to the frame")
                    .accessibilityIdentifier("EditMapContents")
                LabeledContent("Scale policy", value: frame.scalePolicyTitle)
                    .help(frame.scalePolicy == "fit_extent"
                          ? "The frame fits an extent; typing a scale makes it a fixed scale again."
                          : "The frame keeps this scale whatever its size.")
                LabeledContent("Scale") {
                    HStack(spacing: 4) {
                        Text("1 :").foregroundStyle(.secondary).accessibilityHidden(true)
                        LayoutCommitField(text: LayoutFrameRecord.formatDenominator(frame.scaleDenominator),
                                          accessibilityName: "Scale denominator",
                                          commit: { model.commitFrameScale(frame.id, text: $0) },
                                          session: model.session)
                        .frame(minWidth: 80, maxWidth: 130)
                        .id("\(frame.id)-scale")
                    }
                }
                coordinate("Centre X", axis: 0)
                coordinate("Centre Y", axis: 1)
                LabeledContent("Map rotation") {
                    HStack(spacing: 4) {
                        LayoutCommitField(text: LayoutFrameRecord.formatCoordinate(frame.rotationDeg),
                                          accessibilityName: "Map rotation in degrees clockwise",
                                          commit: { model.commitFrameRotation(frame.id, text: $0) },
                                          session: model.session)
                            .frame(maxWidth: 110)
                            .id("\(frame.id)-rotation")
                        Text("°").foregroundStyle(.secondary).accessibilityHidden(true)
                    }
                }
                .help("Turn the map and its grids clockwise inside this frame. The frame stays in place.")
                .accessibilityIdentifier("FrameRotation")
                LabeledContent("CRS", value: frame.crs)
                    .help("The CRS the frame's map is drawn in. It is not chosen in this inspector yet.")
                Toggle("Clip to frame", isOn: Binding(get: { frame.clip }, set: { on in
                    model.setFrame(frame.id, .clip(on), actionName: "Toggle Frame Clip")
                }))
            } header: {
                Text("Contents")
            } footer: {
                Text("The frame keeps its own centre and scale: the Map workspace's view is unchanged.")
                    .font(.caption)
            }
            FrameGridLabelsSection(model: model, frame: frame)
                .id(frame.id)
            extentIndicators
            // #859: per-frame layer visibility and labels.
            FrameOverridesSection(model: model, frame: frame)
        }
        .disabled(frame.locked)
    }

    @ViewBuilder private var extentIndicators: some View {
        let other = model.pageItems.filter { $0.kind == .frame && $0.id != frame.id }
        if !other.isEmpty || !frame.indicators.isEmpty {
            Section("Extent Indicators") {
                ForEach(frame.indicators.indices, id: \.self) { index in
                    let source = frame.indicators[index]
                    let name = other.first { $0.id == source.of }?.name ?? "Missing frame"
                    HStack {
                        Text(name).lineLimit(1)
                        Spacer()
                        Button("Remove", systemImage: "minus.circle") {
                            model.setIndicators(frame, frame.indicators.filter { $0.of != source.of })
                        }.labelStyle(.iconOnly).help("Remove extent indicator")
                    }
                    Picker("Line", selection: Binding(get: { source.style.color.lowercased() }, set: { value in
                        var next = frame.indicators
                        next[index].style.color = value
                        model.setIndicators(frame, next)
                    })) {
                        Text("Rust").tag("#b73a1f")
                        Text("Blue").tag("#175990")
                        Text("Black").tag("#000000")
                        Text("White").tag("#ffffff")
                        if !["#b73a1f", "#175990", "#000000", "#ffffff"].contains(source.style.color.lowercased()) {
                            Text(source.style.color).tag(source.style.color.lowercased())
                        }
                    }
                    Stepper("Width \(source.style.width_pt.formatted()) pt", value: Binding(get: {
                        source.style.width_pt
                    }, set: { value in
                        var next = frame.indicators
                        next[index].style.width_pt = value
                        model.setIndicators(frame, next)
                    }), in: 0.05...24, step: 0.25)
                }
                let available = other.filter { item in !frame.indicators.contains { $0.of == item.id } }
                if !available.isEmpty {
                    Menu("Show Extent of…") {
                        ForEach(available, id: \.id) { item in
                            Button(item.name) {
                                model.setIndicators(frame, frame.indicators + [.init(of: item.id)])
                            }
                        }
                    }.disabled(frame.indicators.count >= 16)
                }
            }
        }
    }

    /// Fields are keyed by the frame: selecting another frame rebuilds
    /// them, so a draft typed for one never reaches the next.
    private func length(_ title: String, _ points: Double, action: String,
                        _ patch: @escaping (Double) -> LayoutFrameBoxPatch) -> some View {
        LayoutLengthField(title: title, points: points, unit: model.unit,
                          commit: { model.setFrameBox(frame.id, patch($0), actionName: action) },
                          session: model.session, invalid: { _ = model.length($0, title: title) })
        .id("\(frame.id)-\(title)")
    }

    private func coordinate(_ title: String, axis: Int) -> some View {
        LabeledContent(title) {
            LayoutCommitField(text: frame.center.indices.contains(axis)
                              ? LayoutFrameRecord.formatCoordinate(frame.center[axis]) : "",
                              accessibilityName: "\(title) in \(frame.crs) units",
                              commit: { model.commitFrameCenter(frame.id, axis: axis, text: $0) },
                              session: model.session)
            .frame(minWidth: 80, maxWidth: 150)
            .id("\(frame.id)-\(axis)")
        }
    }
}
