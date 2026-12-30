// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// The scenes of a STAC imagery dataset (#347), in the detail view's
/// grouped style (boards 04 and 14): nothing is sent until Find Scenes… is
/// clicked; then one row per scene (date, cloud cover, coverage of the
/// area, CRS and band assignments) with a check to add it to
/// the mosaic, in the order checked. The plan inspector's Imagery section
/// shows what was chosen; the engine plans and composites.
@MainActor
struct CatalogStacScenePicker: View {
    @Bindable var model: CatalogSearchModel
    @State private var approval: CatalogSceneRead?
    @State private var shown = 12

    var body: some View {
        GroupBox {
            VStack(alignment: .leading, spacing: 10) {
                if model.selectedDatasetId == "stac.sentinel-2-c1-l2a-a7f9cdcd" || model.selectedDatasetId == CatalogStac.landsatID {
                    TextField("Date interval in UTC", text: Binding(
                        get: { model.imagery.datetime ?? "" }, set: { model.setSceneDates($0) }))
                    Text("Example 2026-07-01T00:00:00Z/2026-07-31T23:59:59Z").font(.caption).foregroundStyle(.secondary)
                    if model.selectedDatasetId == CatalogStac.landsatID {
                        Text("Find Scenes sends dates and bounds to earth-search.aws.element84.com. It reads public metadata only.")
                            .font(.caption)
                        Label("AWS Requester Pays", systemImage: "creditcard")
                            .font(.callout.weight(.medium))
                        Text("Choose Landsat 8 or 9 scenes, then review your payer before Add. AWS bills requests and transfer from usgs-landsat.s3.us-west-2.amazonaws.com. No previews are downloaded.")
                            .font(.caption).fixedSize(horizontal: false, vertical: true)
                    } else {
                        Text("Find Scenes sends the bounds and dates to earth-search.aws.element84.com. Masks and bands need separate approval.").font(.caption)
                    }
                } else if let source = model.descriptor {
                    let provider = source.service?.serviceUrl.map { StudioEndpoint($0, route: .service).provider } ?? source.providerName
                    Label("Find Scenes sends the search area and filters to \(provider) using the STAC API.", systemImage: "network")
                        .font(.caption).foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                HStack {
                    Button {
                        shown = 12
                        model.findScenes()
                    } label: {
                        Label(model.sceneSearch == nil ? "Find Scenes…" : "Search Again", systemImage: "magnifyingglass")
                    }
                    .disabled(model.isSearchingScenes)
                    .accessibilityHint("Searches the STAC API for scenes over the area; nothing is sent until you click")
                    if model.isSearchingScenes {
                        ProgressView().controlSize(.small)
                        Button("Cancel") { model.cancelSceneSearch() }.controlSize(.small)
                    }
                    Spacer()
                    if !model.imagery.scenes.isEmpty {
                        Button("Clear") { model.setScenes([]) }.controlSize(.small)
                    }
                }
                if let message = model.sceneNotice {
                    Label(message, systemImage: "viewfinder").font(.callout)
                }
                if let error = model.sceneSearchError {
                    Label(error, systemImage: "exclamationmark.triangle")
                        .font(.caption).foregroundStyle(.orange)
                }
                if let search = model.sceneSearch {
                    Text(CatalogStac.searchSummary(search)).font(.caption).foregroundStyle(.secondary)
                    if search.datasetId == "stac.sentinel-2-c1-l2a-a7f9cdcd" {
                        CatalogSceneOverview(search: search, area: model.plan?.area.bounds)
                        if let read = model.sceneRead {
                            HStack {
                                ProgressView().controlSize(.small)
                                Text(read.purpose == .mask ? "Checking local coverage…" : "Reading RGB bands…")
                                Button("Stop") { model.stopPixelRead() }
                            }
                        }
                    }
                    ForEach(search.candidates.prefix(shown)) { candidate in
                        CatalogSceneRow(candidate: candidate,
                                        position: model.imagery.scenes.firstIndex(of: candidate.itemId),
                                        toggle: { model.toggleScene(candidate.itemId) })
                        if let id = search.searchId, search.datasetId == "stac.sentinel-2-c1-l2a-a7f9cdcd", candidate.problem == nil {
                            CatalogSceneActions(candidate: candidate, preview: model.scenePreviews[candidate.itemId],
                                                request: { purpose in
                                approval = CatalogSceneRead(searchId: id, itemId: candidate.itemId,
                                                            purpose: purpose, area: model.areaKind)
                            }, use: {
                                model.setStretch(.fixed(min: 0, max: 0.3))
                                model.setScenes([candidate.itemId])
                            })
                            .disabled(model.sceneRead != nil || model.isSearchingScenes)
                        }
                    }
                    if shown < search.candidates.count {
                        Button("Show More Scenes") { shown += 12 }
                    }
                } else if model.plan?.blockers.contains(.scenesNotChosen) == true {
                    Text("Use Find Scenes to review this area and choose at least one scene before Add to Map.")
                        .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                } else if model.plan != nil {
                    Text("Inspect scene coverage and band assignments before adding.")
                        .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading).padding(4)
        } label: {
            Label("Scenes", systemImage: "photo.on.rectangle.angled")
        }
        .onDisappear { model.stopPixelRead() }
        .alert(item: $approval) { read in
            let subject = read.purpose == .mask ? "20 m classification mask" : "10 m red, green and blue bands"
            return Alert(title: Text("Read the \(subject)?"),
                         message: Text(verbatim: "\(read.itemId)\nRange requests to e84-earth-search-sentinel-data.s3.us-west-2.amazonaws.com can reveal the area. Limit 64 MiB and 128 requests. No layer will be added."),
                         primaryButton: .default(Text("Read")) { model.readScene(read) },
                         secondaryButton: .cancel())
        }
    }
}

/// One scene, its place in the mosaic, the facts and the band assignments.
@MainActor
struct CatalogSceneRow: View {
    let candidate: CatalogSceneCandidate
    /// Its index in the chosen scenes, when chosen.
    let position: Int?
    let toggle: () -> Void

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Toggle(isOn: Binding(get: { position != nil }, set: { _ in toggle() })) { EmptyView() }
                .toggleStyle(.checkbox)
                .disabled(candidate.problem != nil)
                .accessibilityLabel(Self.accessibilityText(candidate, position: position))
                .labelsHidden()
            thumbnail
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text(candidate.itemId).font(.callout.monospaced()).lineLimit(1).truncationMode(.middle)
                    if let position { Text("#\(position + 1)").font(.caption.weight(.semibold)).foregroundStyle(.tint) }
                }
                Text(candidate.summary).font(.caption).foregroundStyle(.secondary)
                ForEach(Array(candidate.assets.enumerated()), id: \.offset) { _, asset in
                    Text("\(asset.role.capitalized) · \(asset.key)")
                        .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                }
                if let status = candidate.landsat {
                    Text("\(status.platform) · \(status.level) · processed \(String(status.processed.prefix(10)))")
                        .font(.caption).foregroundStyle(.secondary)
                    Text(status.productId).font(.caption.monospaced()).textSelection(.enabled)
                }
                if let problem = candidate.problem {
                    Text(problem).font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(Self.accessibilityText(candidate, position: position))
    }

    /// Never load an asset when a result scrolls into view.
    private var thumbnail: some View {
        Image(systemName: "photo").frame(width: 30, height: 30).foregroundStyle(.tertiary)
    }

    static func accessibilityText(_ c: CatalogSceneCandidate, position: Int?) -> String {
        var text = "Scene \(c.itemId), \(c.summary)"
        if let position { text += ", chosen, mosaic position \(position + 1)" }
        if let status = c.landsat {
            text += ", \(status.platform), product \(status.productId), processed \(String(status.processed.prefix(10)))"
        }
        if let problem = c.problem { text += ", cannot be used: \(problem)" }
        return text
    }
}

/// The plan inspector's Imagery section (#347): priority, cloud cap, scenes
/// chosen and the display stretch; every change plans again.
@MainActor
struct CatalogImagerySection: View {
    @Bindable var model: CatalogSearchModel

    var body: some View {
        Section("Imagery") {
            Picker("Priority", selection: Binding(get: { model.imagery.priority }, set: { model.setPriority($0) })) {
                ForEach(CatalogScenePriority.allCases, id: \.self) { Text($0.title).tag($0) }
            }
            LabeledContent("Most cloud") {
                Picker("Most cloud", selection: Binding(get: { model.imagery.maxCloud ?? -1 },
                                                        set: { model.setMaxCloud($0 < 0 ? nil : $0) })) {
                    Text("Any").tag(-1.0)
                    ForEach([5.0, 10.0, 20.0, 50.0], id: \.self) { Text("\(Int($0))%").tag($0) }
                }
                .labelsHidden().fixedSize()
            }
            LabeledContent("Scenes", value: Self.scenesText(model.imagery, plan: model.plan))
            Picker("Stretch", selection: Binding(get: { Self.stretchKind(model.imagery.stretch) },
                                                 set: { model.setStretch(Self.stretch($0)) })) {
                Text("Percentile 2–98").tag("percentile")
                Text("Fixed 0–0.3 reflectance").tag("fixed")
            }
            Text(model.selectedDatasetId == CatalogStac.landsatID
                 ? "First valid pixel wins. Each band uses its own scale and offset. QA_PIXEL excludes fill, clouds, cirrus, shadow and snow."
                 : "The first valid sample in the chosen order wins. The composite keeps each scene’s scale and offset and applies no cloud mask.")
                .font(.caption).foregroundStyle(.secondary)
        }
    }

    static func scenesText(_ r: CatalogImageryRequest, plan: CatalogAcquisitionPlan?) -> String {
        if r.scenes.isEmpty {
            guard let plan else { return "None chosen" }
            if plan.blockers.contains(.scenesNotChosen) { return "Choose in Find Scenes" }
            let n = r.maxScenes ?? 1
            return "Searched when added · \(n) scene\(n == 1 ? "" : "s")"
        }
        return r.scenes.joined(separator: ", ")
    }

    static func stretchKind(_ s: CatalogDisplayStretch) -> String {
        if case .fixed = s { "fixed" } else { "percentile" }
    }

    static func stretch(_ kind: String) -> CatalogDisplayStretch {
        kind == "fixed" ? .fixed(min: 0, max: 0.3) : .standard
    }
}

/// Why a catalog dataset cannot be added in this build. The notice is
/// shown in place of Find Scenes…, so nothing is offered that would send a
/// request for scenes the build cannot read.
@MainActor
struct CatalogUnavailableNote: View {
    let reason: String

    var body: some View {
        GroupBox("Availability") {
            Text("Not addable in this build · \(reason)")
                .font(.callout).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading).padding(4)
        }
    }
}
