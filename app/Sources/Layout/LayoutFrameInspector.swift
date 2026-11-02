// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

/// The inspector of one selected map frame (#847; board 19, callout 3, the
/// "Main Map · 1:25 000 / Map frame" header and its Contents section): the
/// frame's box in the workspace's unit, its centre in CRS units, its scale
/// 1 : N, the scale policy and the frame's CRS (read-only here: #850 sets
/// them through `art.frame.set`, the CLI and the assistant), Clip to frame,
/// and Rotation shown as unavailable
/// (#171; frame rotation is #895). Each accepted value is one engine undo
/// step (`art.node.set` for the box, `art.frame.set` for the view); the
/// project's map view is never touched. Edit Map Contents (and Done) enter
/// and leave contents mode (#852, `FrameContentsMode`). Board 19's Source
/// picker, Scale policy picker and graticule are not part of this build;
/// Frame Overrides is `FrameOverridesSection` (#859).
@MainActor
struct LayoutFrameInspector: View {
    @Bindable var model: LayoutWorkspaceModel
    let frame: LayoutFrameRecord

    /// Whether the Rotation control takes input: not until #895.
    static let rotationAvailable = false
    /// Board 19's tooltip for rotation, naming the owning issues.
    static let rotationHelp = "Rotation is not available yet (#171; frame rotation is #895)"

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
                LabeledContent("Rotation") {
                    // Shown, never editable: frame rotation is #895's.
                    HStack(spacing: 4) {
                        TextField("Rotation", value: .constant(frame.rotationDeg), format: .number)
                            .multilineTextAlignment(.trailing)
                            .frame(maxWidth: 110)
                            .disabled(!Self.rotationAvailable)
                            .accessibilityLabel("Rotation, unavailable")
                        Text("°").foregroundStyle(.secondary).accessibilityHidden(true)
                            .frame(width: 20, alignment: .leading)
                    }
                }
                .help(Self.rotationHelp)
                .accessibilityIdentifier("FrameRotation")
            }
            Section {
                // #852: drag in the frame pans its map; Escape or Done returns.
                let editing = model.activeFrameContents?.frameID == frame.id
                Button(editing ? "Done" : "Edit Map Contents") { model.toggleFrameContents() }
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
            // #859: per-frame layer visibility and labels.
            FrameOverridesSection(model: model, frame: frame)
        }
        .disabled(frame.locked)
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
