// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// The scenes of a STAC imagery dataset (#347), in the detail view's
/// grouped style (boards 04 and 14): nothing is sent until Find Scenes… is
/// clicked; then one row per scene (date, cloud cover, coverage of the
/// area, CRS, a thumbnail when the item has one) with a check to add it to
/// the mosaic, in the order checked. The plan inspector's Imagery section
/// shows what was chosen; the engine plans and composites.
@MainActor
struct CatalogStacScenePicker: View {
    @Bindable var model: CatalogSearchModel

    var body: some View {
        GroupBox {
            VStack(alignment: .leading, spacing: 10) {
                HStack {
                    Button {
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
                if let source = model.descriptor {
                    Label("Find Scenes sends the search area and filters to \(source.providerName) using the STAC API.",
                          systemImage: "network")
                        .font(.caption).foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if let error = model.sceneSearchError {
                    Label(error, systemImage: "exclamationmark.triangle")
                        .font(.caption).foregroundStyle(.orange)
                }
                if let search = model.sceneSearch {
                    Text(CatalogStac.searchSummary(search)).font(.caption).foregroundStyle(.secondary)
                    ForEach(search.candidates) { candidate in
                        CatalogSceneRow(candidate: candidate,
                                        position: model.imagery.scenes.firstIndex(of: candidate.itemId),
                                        toggle: { model.toggleScene(candidate.itemId) })
                    }
                } else {
                    Text("Without chosen scenes, Add to Map searches with the filters in the plan inspector and keeps the \(model.imagery.priority.title.lowercased()) scene.")
                        .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading).padding(4)
        } label: {
            Label("Scenes", systemImage: "photo.on.rectangle.angled")
        }
    }
}

/// One scene: a check (with its place in the mosaic), the facts and the
/// thumbnail.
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
                .labelsHidden()
            thumbnail
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text(candidate.itemId).font(.callout.monospaced()).lineLimit(1).truncationMode(.middle)
                    if let position { Text("#\(position + 1)").font(.caption.weight(.semibold)).foregroundStyle(.tint) }
                }
                Text(candidate.summary).font(.caption).foregroundStyle(.secondary)
                if let problem = candidate.problem {
                    Text(problem).font(.caption).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel(Self.accessibilityText(candidate, position: position))
    }

    /// The thumbnail, loaded by AsyncImage only after the search ran (the
    /// href has no query; it is the API's own host or the band host).
    @ViewBuilder private var thumbnail: some View {
        if let href = candidate.thumbnail, let url = URL(string: href), url.scheme == "https" {
            AsyncImage(url: url) { image in
                image.resizable().scaledToFill()
            } placeholder: {
                Color.secondary.opacity(0.15)
            }
            .frame(width: 44, height: 44).clipShape(.rect(cornerRadius: 4))
        } else {
            Image(systemName: "photo").frame(width: 44, height: 44).foregroundStyle(.tertiary)
        }
    }

    static func accessibilityText(_ c: CatalogSceneCandidate, position: Int?) -> String {
        var text = "Scene \(c.itemId), \(c.summary)"
        if let position { text += ", chosen, mosaic position \(position + 1)" }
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
            LabeledContent("Scenes", value: Self.scenesText(model.imagery))
            Picker("Stretch", selection: Binding(get: { Self.stretchKind(model.imagery.stretch) },
                                                 set: { model.setStretch(Self.stretch($0)) })) {
                Text("Percentile 2–98").tag("percentile")
                Text("Fixed 0–0.3 reflectance").tag("fixed")
            }
            Text("A composite of several scenes is not one observation; the first valid sample in the order above wins. No cloud masking; values are the scenes' declared scale and offset.")
                .font(.caption).foregroundStyle(.secondary)
        }
    }

    static func scenesText(_ r: CatalogImageryRequest) -> String {
        if r.scenes.isEmpty {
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

/// Why a catalog dataset cannot be added in this build (#835: Earth Search
/// Landsat's requester-pays bands), in the detail view's grouped style;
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
