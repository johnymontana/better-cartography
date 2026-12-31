// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

@MainActor
struct TerrainReviewSheet: View {
    let model: LayoutWorkspaceModel
    @Bindable var review: TerrainFrameReview
    @State private var confirmingRequirements = false

    private var compact: Bool { (model.document.windowForSheet?.contentLayoutRect.width ?? 800) < 990 }
    private var routes: Bool { review.purpose == .routes }
    private var title: String {
        if routes { return review.hasReport ? "Route Visibility" : "Review Routes" }
        return review.hasReport ? "Compare Cameras" : "Require Features"
    }
    private var sheetHeight: CGFloat {
        min(review.hasReport ? 662 : 520,
            max(322, (model.document.windowForSheet?.contentLayoutRect.height ?? 510) - 62))
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                VStack(alignment: .leading, spacing: 3) {
                    Text(title).font(.title2.bold())
                    Text([review.frame.sceneName, review.frame.viewName].compactMap { $0 }.joined(separator: "  /  "))
                        .foregroundStyle(.secondary).lineLimit(1)
                }
                Spacer()
                if review.running {
                    ProgressView().controlSize(.small)
                    Text(review.stopping ? "Stopping…" : (routes ? "Checking routes…" : "Comparing cameras…"))
                    Button("Stop") { review.stop() }.disabled(review.stopping)
                } else if review.hasReport {
                    Button(routes ? "Change Routes…" : "Change Features…") { review.reviewFeatures() }
                }
            }
            Divider()
            if let report = review.routeReport {
                TerrainRouteReview(model: model, review: review, report: report, compact: compact)
            } else if let result = review.result {
                if result.routesOmitted {
                    Label("Camera drafts omit route strokes. Use Review Routes on the page to inspect visible sections.",
                          systemImage: "info.circle").font(.callout)
                }
                if compact {
                    Picker("Camera", selection: $review.choice) {
                        ForEach(result.candidates, id: \.name) { camera in
                            Text("\(camera.name) · \(camera.viewpoint)").tag(camera.name)
                        }
                    }.pickerStyle(.segmented).labelsHidden()
                }
                ScrollViewReader { reader in
                    ScrollView {
                        comparison(result, cameras: compact ? [review.chosen].compactMap { $0 } : result.candidates)
                            .id("terrain-camera-previews")
                    }
                    .onChange(of: review.focus) { _, feature in
                        if feature != nil { reader.scrollTo("terrain-camera-previews", anchor: .top) }
                    }
                }
            } else if !review.stale {
                featurePicker
            } else { Spacer() }
            if let message = review.message {
                Label(message, systemImage: "info.circle").fixedSize(horizontal: false, vertical: true)
            }
            Divider()
            footer
        }
        .padding(20).frame(width: !review.hasReport || compact ? 644 : 940, height: sheetHeight)
        .onChange(of: model.document.state.refreshGeneration) { _, _ in review.validate(in: model) }
        .onChange(of: model.document.state.selectedArtIDs) { _, _ in review.validate(in: model) }
        .onChange(of: model.selectedPage?.id) { _, _ in review.validate(in: model) }
        .onDisappear { review.stop() }
        .alert(review.required.isEmpty ? "Clear this frame’s requirements?" : "Replace this frame’s requirements?",
               isPresented: $confirmingRequirements) {
            Button("Cancel", role: .cancel) {}
            Button(review.required.isEmpty ? "Clear Requirements" : "Save Requirements") {
                review.saveRequirements(in: model)
            }
        } message: {
            Text("Preflight will check only the selected anchors. This also removes any previously required features that are now unavailable. The camera stays as it is.")
        }
    }

    @ViewBuilder private var featurePicker: some View {
        if routes, review.available.isEmpty {
            ContentUnavailableView("No scene routes", systemImage: "point.topleft.down.to.point.bottomright.curvepath",
                description: Text("In 3D Scenes → Scene Layers, add a line by its unique key and choose Ground. Bridges, tunnels and elevated lines need separate height information."))
        } else if review.available.isEmpty {
            ContentUnavailableView("No scene features", systemImage: "scope", description: Text(
                "Open 3D Scenes → Scene Layers. Add a marker or area with a unique key and set its elevation to Ground."))
        } else {
            Text(routes
                 ? "Choose up to eight ground routes. Each is required for this review. A hidden, uncertain or clipped section leaves a gap."
                 : "Choose up to eight points or areas. Save to require their anchors in this frame’s preflight, or compare cameras without saving.")
                .fixedSize(horizontal: false, vertical: true)
            List(review.available, id: \.featureId) { item in
                let selected = review.required.contains(item.featureId)
                let blocked = review.restriction(item)
                let source = review.catalog.candidates.first { $0.layerId == item.layerId }?.name ?? "Missing layer"
                Toggle(isOn: Binding(get: { selected }, set: { review.require(item, selected: $0) })) {
                    HStack {
                        VStack(alignment: .leading) {
                            Text(item.key).fontWeight(.medium)
                            Text("\(source) · \(item.keyColumn) · \(item.role)").font(.callout).foregroundStyle(.secondary)
                        }
                        Spacer()
                        if let blocked { Text(blocked).foregroundStyle(.secondary) }
                    }
                }
                .toggleStyle(.checkbox)
                .disabled(blocked != nil || (!selected && review.required.count == 8))
                .padding(.vertical, 4)
            }
            .accessibilityLabel(routes ? "Required routes" : "Required anchors")
            .disabled(review.running)
            if routes {
                Text("Bridges, tunnels and elevated lines need separate height information. This selection lasts until you close the sheet.")
                    .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            } else if !review.unavailableRequirements.isEmpty {
                Label("\(review.unavailableRequirements.count) saved requirements unavailable. Repair the links or explicitly replace the requirements.",
                      systemImage: "exclamationmark.triangle").fixedSize(horizontal: false, vertical: true)
            } else {
                Text("\(review.frame.requiredFeatureIds.count) saved for preflight. Only a clear anchor counts. Applying a camera leaves this list unchanged.")
                    .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    private var footer: some View {
        HStack {
            if let report = review.routeReport {
                let count = report.routes.filter(\.requiredGap).count
                let message = report.routes.count == 1
                    ? (count == 0 ? "Required route visible" : "Required route has a gap")
                    : (count == 0 ? "All required routes visible" : "Required routes with gaps · \(count) of \(report.routes.count)")
                Label(message, systemImage: count == 0 ? "checkmark.circle" : "exclamationmark.triangle")
            } else if let camera = review.chosen {
                let count = camera.anchors.count - camera.clearCount
                VStack(alignment: .leading, spacing: 3) {
                    Text(count == 0 ? "All required anchors clear" : "\(count) of \(camera.anchors.count) anchors need review")
                        .fontWeight(.medium)
                    Text("Only this frame changes. The saved view stays intact.")
                        .font(.callout).foregroundStyle(.secondary)
                }
            } else if !review.stale {
                Text("\(review.required.count) of 8 selected").foregroundStyle(.secondary)
            }
            Spacer()
            Button("Close") { model.terrainReview = nil }.keyboardShortcut(.cancelAction)
            if !routes && !review.stale {
                Button(review.required.isEmpty && !review.frame.requiredFeatureIds.isEmpty ? "Clear Requirements…" : "Save Requirements") {
                    if Set(review.frame.requiredFeatureIds).isSubset(of: review.required) {
                        review.saveRequirements(in: model)
                    } else { confirmingRequirements = true }
                }
                .disabled(!review.canSaveRequirements)
                .help("Save only the selected anchors to this frame and close. The camera stays as it is.")
            }
            if review.result != nil {
                Button("Apply Local Camera") { review.apply(in: model) }
                    .accessibilityHint("Replace the selected frame’s camera in one undoable step.")
                    .disabled(!review.canApply)
                    .keyboardShortcut(.return, modifiers: .command)
            } else if !review.stale, !review.hasReport {
                Button(routes ? "Inspect Visible Runs" : "Compare Cameras") { review.compare(in: model) }
                    .disabled(review.required.isEmpty || review.running)
                    .keyboardShortcut(.defaultAction)
            }
        }
    }

    private func comparison(_ report: SceneComparison, cameras: [SceneCameraCandidate]) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Grid(horizontalSpacing: 10, verticalSpacing: 8) {
                GridRow {
                    VStack(alignment: .leading, spacing: 5) {
                        if let id = review.focus, let item = review.features.first(where: { $0.featureId == id }) {
                            Text(item.key).font(.headline).lineLimit(2)
                            if compact, let camera = cameras.first {
                                let status = camera.status(for: id)
                                Label(status.title, systemImage: status.symbol).font(.callout.weight(.medium))
                            }
                            Text("The ring marks the projected point. Points outside the frame have no ring.")
                                .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        } else {
                            Text("Required anchors").font(.headline)
                            Text("Choose a feature to mark its projected position for review.")
                                .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        }
                    }.frame(width: 148, alignment: .leading)
                    ForEach(cameras, id: \.name) { camera in
                        candidate(camera, report: report)
                    }
                }
                ForEach(review.features, id: \.featureId) { feature in
                    Divider()
                    GridRow {
                        Button {
                            review.focus = review.focus == feature.featureId ? nil : feature.featureId
                        } label: {
                            Label(feature.key, systemImage: review.focus == feature.featureId ? "scope" : "circle")
                                .lineLimit(2).frame(width: 148, alignment: .leading)
                        }
                        .buttonStyle(.borderless).help("Review \(feature.key) · \(feature.keyColumn)")
                        .accessibilityValue(review.focus == feature.featureId ? "Review marker on" : "Review marker off")
                        ForEach(cameras, id: \.name) { camera in
                            anchorCell(feature, camera)
                        }
                    }
                }
                if cameras.contains(where: { $0.water != nil }) {
                    Divider()
                    GridRow {
                        Text("All water samples").fontWeight(.medium).frame(width: 148, alignment: .leading)
                        ForEach(cameras, id: \.name) { camera in
                            Text(areaSummary(camera.water)).monospacedDigit().fontWeight(.medium)
                                .help(detail(camera.water))
                                .accessibilityLabel("\(camera.name), all water. \(detail(camera.water))")
                        }
                    }
                }
            }
            if let id = review.focus, let key = review.features.first(where: { $0.featureId == id })?.key {
                Label("Review marker for \(key). A ring can mark a hidden point. It never appears on the page.",
                      systemImage: "scope").font(.callout)
            }
            Text("Anchor status tests one point. Area percentages count occluded sample centres at \(report.spacingM.formatted()) m spacing, including all classes in the total. All water uses the whole scene mask at half coverage or more.")
                .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            DisclosureGroup("How to read the results") {
                Text("Clear means the anchor is visible. Occluded means nearer terrain hides it. Outside is beyond the frame or crop. Unknown means the surface or sightline has a gap. For missing edge data, crop the saved view to surveyed terrain. Borderline means depth is too close to call.")
                    .fixedSize(horizontal: false, vertical: true)
                if let chosen = review.chosen {
                    ForEach(review.features, id: \.featureId) { item in
                        if let anchor = chosen.anchors.first(where: { $0.featureId == item.featureId }) {
                            Text("\(item.key) · \(location(anchor)) · \(detail(anchor.area))")
                        }
                    }
                    if let water = chosen.water { Text("All water · \(detail(water))") }
                }
            }.font(.callout)
        }.padding(4)
    }

    private func candidate(_ camera: SceneCameraCandidate, report: SceneComparison) -> some View {
        let selected = review.choice == camera.name
        let pose = camera.camera
        let angle = pose.depressionDeg.formatted(.number.precision(.fractionLength(0...1)))
        return Button { review.choice = camera.name } label: {
            VStack(spacing: 6) {
                HStack {
                    Image(systemName: selected ? "checkmark.circle.fill" : "circle")
                        .foregroundStyle(selected ? Color.accentColor : Color.secondary)
                    Text(camera.viewpoint).fontWeight(.semibold)
                    Spacer()
                    Text(camera.name).foregroundStyle(.secondary)
                }
                if let preview = sceneImage(camera.rgba, width: report.width, height: report.height) {
                    Image(decorative: preview, scale: 1).resizable().scaledToFit()
                        .overlay {
                            if let point = camera.anchors.first(where: { $0.featureId == review.focus }),
                               point.status != .outside, let x = point.x, let y = point.y,
                               (0..<Double(report.width)).contains(x), (0..<Double(report.height)).contains(y) {
                                GeometryReader { geo in
                                    Circle().stroke(.white, lineWidth: 3)
                                        .overlay(Circle().stroke(.black, lineWidth: 1))
                                        .frame(width: 16, height: 16)
                                        .position(x: x * geo.size.width / Double(report.width),
                                                  y: y * geo.size.height / Double(report.height))
                                }
                            }
                        }
                        .frame(maxWidth: .infinity).frame(height: compact ? 128 : 112)
                        .background(.white).clipped()
                        .overlay(alignment: .topLeading) {
                            if review.focus != nil {
                                Text("Review only").font(.caption.weight(.medium)).foregroundStyle(.white)
                                    .padding(.vertical, 2).padding(.horizontal, 5)
                                    .background(.black.opacity(0.75), in: Capsule()).padding(4)
                            }
                        }
                }
                HStack {
                    Text("\(angle)° · \(pose.exaggeration.formatted())×")
                    Spacer()
                    Text("\(camera.clearCount) of \(camera.anchors.count) clear").fontWeight(.medium)
                }.font(.callout).monospacedDigit()
            }
            .padding(9)
            .background(selected ? Color.accentColor.opacity(0.08) : Color.secondary.opacity(0.05),
                        in: RoundedRectangle(cornerRadius: 10))
            .overlay(RoundedRectangle(cornerRadius: 10).stroke(selected ? Color.accentColor : Color.secondary.opacity(0.25),
                                                              lineWidth: selected ? 2 : 1))
        }
        .buttonStyle(.plain)
        .accessibilityLabel("\(camera.name), \(camera.viewpoint), looking at \(pose.headingDeg.formatted()) degrees, \(angle) degrees down, \(pose.exaggeration.formatted()) times height, \(camera.clearCount) anchors clear")
        .accessibilityValue(selected ? "Selected" : "Select camera")
    }

    private func anchorCell(_ item: SceneFeatureSummary, _ candidate: SceneCameraCandidate) -> some View {
        let point = candidate.anchors.first { $0.featureId == item.featureId }
        let status = point?.status ?? .unknown
        let area = point?.area
        let description = "\(candidate.name), \(item.key), \(status.title). " + (point.map(location) ?? "") +
            (item.role == "Area" ? ". " + detail(area) : "")
        return VStack(spacing: 2) {
            Label {
                Text(status.title).fontWeight(.medium)
            } icon: {
                Image(systemName: status.symbol)
                    .foregroundStyle(status == .clear ? Color.green : Color.orange)
            }
            if item.role == "Area" {
                Text("Area · " + areaSummary(area)).font(.callout).monospacedDigit().foregroundStyle(.secondary)
            }
        }.accessibilityElement(children: .ignore).accessibilityLabel(description).help(description)
    }

    private func areaSummary(_ counts: SceneVisibilityCounts?) -> String {
        guard let fraction = counts?.occludedShare else { return "No samples" }
        return fraction.formatted(.percent.precision(.fractionLength(2))) + " occluded"
    }

    private func detail(_ counts: SceneVisibilityCounts?) -> String {
        guard let counts else { return "No area samples" }
        return "\(counts.sampleCount) samples, \(counts.clear) clear, \(counts.occluded) occluded, \(counts.outside) outside, \(counts.unknown) unknown, \(counts.borderline) borderline"
    }

    private func location(_ point: SceneAnchorReview) -> String {
        let east = point.eastingM.formatted(.number.precision(.fractionLength(0...1)))
        let north = point.northingM.formatted(.number.precision(.fractionLength(0...1)))
        return "\(point.derived ? "Suggested interior" : "Feature") point, \(east) m east, \(north) m north"
    }
}
