// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

@MainActor
struct TerrainFrameSheet: View {
    let model: LayoutWorkspaceModel
    @Bindable var draft: TerrainFrameChoice

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Label(draft.replacing == nil ? "Insert Terrain Frame" : "Relink Terrain Frame",
                  systemImage: "mountain.2").font(.title2.bold())
            if draft.scenes.isEmpty {
                Text("Open View → 3D Scenes, prepare terrain and save a view. Return to this page to insert it.")
            } else {
                Picker("Scene", selection: Binding(get: { draft.scene }, set: {
                    draft.select($0, engine: model.document.engine)
                })) {
                    ForEach(draft.scenes, id: \.sceneId) { Text($0.name).tag($0.sceneId) }
                }
                Picker("Saved view", selection: $draft.view) {
                    if draft.view.isEmpty { Text("Choose an unlocked view…").tag("") }
                    ForEach(draft.views, id: \.viewId) { view in
                        Text(view.name + (view.locked ? " · Locked" : "")).tag(view.viewId).disabled(view.locked)
                    }
                }
                if draft.view.isEmpty {
                    Text("In 3D Scenes, save a camera or unlock an existing view.").foregroundStyle(.secondary)
                }
                if draft.replacing == nil {
                    if !draft.maps.isEmpty {
                        Picker("Initial extent", selection: $draft.map) {
                            Text("Follow the saved camera").tag("")
                            ForEach(draft.maps, id: \.id) { item in
                                Text("Copy once from \(item.name)").tag(item.id)
                            }
                        }
                    }
                    Text(draft.map.isEmpty
                        ? "The frame follows its saved view. Press Return or double-click to adjust the camera locally."
                        : "Fit the map extent once using the saved viewing angle. Later map pans leave this camera alone. Reset to follow the saved view.")
                        .foregroundStyle(.secondary)
                } else {
                    Text("This frame will follow the selected view. Relinking replaces its local camera and keeps its page position and size.")
                }
            }
            if let error = draft.error {
                Label(error, systemImage: "exclamationmark.triangle").foregroundStyle(.red)
            }
            Divider()
            HStack {
                Button("Cancel") { model.terrainPicker = nil }.keyboardShortcut(.cancelAction)
                Spacer()
                if draft.replacing == nil {
                    Button("Fit to Margins") { model.acceptTerrainChoice(draft, draw: false) }
                        .disabled(draft.choice == nil)
                }
                Button(draft.replacing == nil ? "Draw Frame" : "Relink Frame") {
                    model.acceptTerrainChoice(draft, draw: true)
                }.keyboardShortcut(.defaultAction).disabled(draft.choice == nil)
            }
        }.padding(20).frame(width: 476).fixedSize(horizontal: false, vertical: true)
    }
}

@MainActor
struct TerrainContentsBar: View {
    let model: LayoutWorkspaceModel
    let contents: LayoutFrameContents
    let frame: TerrainFrameInfo

    var body: some View {
        HStack(spacing: 8) {
            Button("Done") {
                if model.toggleFrameContents() { model.focusPageCanvas?() }
            }.disabled(!model.canEditMapContents)
            if let camera = contents.draftCamera ?? frame.pose?.camera {
                Image(systemName: "location.north.fill")
                    .rotationEffect(.degrees(-camera.headingDeg))
                    .accessibilityLabel("Grid north")
                let heading = camera.headingDeg.formatted(.number.precision(.fractionLength(0...1)))
                let pitch = camera.depressionDeg.formatted(.number.precision(.fractionLength(0...1)))
                let readout = "\(heading)° · \(pitch)° · \(camera.widthM.formatted(.number.precision(.fractionLength(0)))) m"
                let hint = "Drag to orbit · Space-drag to pan · Pinch to zoom · Esc to return"
                ViewThatFits(in: .horizontal) {
                    HStack {
                        Text(frame.localCamera ? "Local camera" : "Saved camera").fontWeight(.medium)
                        Text(readout)
                        Text(hint).foregroundStyle(.secondary)
                    }.fixedSize()
                    Text("Terrain · " + readout).fixedSize()
                    Text("\(heading)° · \(pitch)°").lineLimit(1)
                }
                .monospacedDigit()
                .accessibilityElement(children: .ignore)
                .help(hint)
                .accessibilityLabel("Terrain contents, heading \(heading) degrees, angle \(pitch) degrees, width \(camera.widthM.formatted()) metres")
            }
            Button("Require Features…", systemImage: "scope") { model.requireFeatures() }
                .labelStyle(.iconOnly).help("Require features and compare cameras")
                .disabled(!model.canRequireFeatures)
            Button("Reset") {
                model.resetTerrainFrame(frame)
                model.focusPageCanvas?()
            }.disabled(!frame.localCamera || contents.gesture != nil || !model.canSwitchSheet)
            .help("Return this frame to the saved camera")
        }.controlSize(.small)
    }
}

@MainActor
struct LayoutTerrainFrameInspector: View {
    let model: LayoutWorkspaceModel
    let item: LayoutArtItem
    let frame: TerrainFrameInfo

    private var editing: Bool { model.activeFrameContents?.frameID == frame.artId }
    private var unavailable: Bool {
        model.document.isLocked || item.locked || frame.viewLocked || frame.problem != nil ||
        model.activeFrameContents?.gesture != nil
    }

    var body: some View {
        Section("Terrain frame") {
            Label(frame.sceneName ?? "Missing scene", systemImage: "mountain.2").font(.headline)
            LabeledContent("View", value: frame.viewName ?? "Missing view")
            LabeledContent("Camera", value: frame.localCamera ? "Local override" : "Follows saved view")
            if let problem = frame.problem {
                Label(problem, systemImage: "exclamationmark.triangle")
            } else if item.locked || model.document.isLocked {
                Label("Unlock this item and document to make changes.", systemImage: "lock")
            } else if frame.viewLocked {
                Label("Unlock the view in 3D Scenes or relink this frame.", systemImage: "lock")
            }
            HStack {
                Button(editing ? "Done" : "Edit Contents") {
                    if model.toggleFrameContents() { model.focusPageCanvas?() }
                }
                .disabled(unavailable || !model.canEditMapContents)
                Button("Relink…") { model.chooseTerrainFrame(replacing: frame) }
                    .disabled(item.locked || !model.canRelinkTerrain)
            }
            Button("Label Review…", systemImage: "textformat") { model.reviewLettering() }
                .disabled(!model.canReviewLettering)
                .help("Pin frame lettering and review leader endpoints after a change.")
            Button("Require Features…", systemImage: "scope") { model.requireFeatures() }
                .disabled(!model.canRequireFeatures)
                .help("Save required anchors for this frame’s preflight or compare cameras.")
            if !frame.requiredFeatureIds.isEmpty {
                LabeledContent("Required anchors", value: "\(frame.requiredFeatureIds.count)")
            }
            Button("Review Routes…", systemImage: "point.topleft.down.to.point.bottomright.curvepath") {
                model.requireFeatures(.routes)
            }
            .disabled(!model.canRequireFeatures)
            .help("Inspect visible runs and gaps in routes draped on this terrain frame.")
            Text("Resize to change the visible height at the same camera width. For a metric scale, north arrow, grid or geographic registration, use a separate plan map frame.")
                .font(.callout).foregroundStyle(.secondary)
        }
        if let camera = frame.pose?.camera {
            Section("Camera in this frame") {
                cameraField("Heading °", \.headingDeg, camera, step: 1)
                cameraField("Angle °", \.depressionDeg, camera, step: 1)
                cameraField("Width m", \.widthM, camera, step: max(1, camera.widthM * 0.05))
                cameraField("Height ×", \.exaggeration, camera, step: 0.1)
                DisclosureGroup("Target and pivot") {
                    cameraField("East m", \.targetEM, camera, step: 10)
                    cameraField("North m", \.targetNM, camera, step: 10)
                    cameraField("Elevation m", \.targetHM, camera, step: 1)
                    cameraField("Pivot m", \.pivotM, camera, step: 1)
                }
                HStack {
                    Button("1× Height") {
                        var next = camera
                        next.exaggeration = 1
                        model.setTerrainFrame(frame, camera: next, action: "Use True Height")
                    }.disabled(camera.exaggeration == 1 || !model.canSwitchSheet)
                    Button("Reset Camera") { model.resetTerrainFrame(frame) }
                        .disabled(!frame.localCamera || !model.canSwitchSheet)
                }
                Text("Edits affect only this frame. Reset resumes following the saved camera.")
                    .font(.callout).foregroundStyle(.secondary)
            }.disabled(unavailable)
        }
    }

    private func cameraField(_ label: String, _ path: WritableKeyPath<SceneCamera, Double>,
                             _ camera: SceneCamera, step: Double) -> some View {
        let value = camera[keyPath: path]
        func apply(_ number: Double) -> Bool {
            var next = camera
            next[keyPath: path] = number
            return next == camera || model.setTerrainFrame(frame, camera: next, action: "Change Terrain Camera")
        }
        return LabeledContent(label) {
            HStack(spacing: 4) {
                LayoutCommitField(text: LayoutFrameRecord.formatCoordinate(value), accessibilityName: label,
                                  commit: { text in
                    guard let number = LayoutFrameRecord.parseCoordinate(text) else {
                        model.refuse("Enter a finite number for \(label).")
                        return false
                    }
                    return apply(number)
                }, retainRejectedDraft: true, session: {
                    model.session().map { "\($0)-\(frame.artId)-\(frame.revision)" }
                }).frame(maxWidth: 120)
                Stepper(label, onIncrement: { _ = apply(value + step) }, onDecrement: { _ = apply(value - step) })
                    .labelsHidden().disabled(!model.canSwitchSheet)
            }
        }
    }
}
