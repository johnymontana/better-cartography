// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

struct CatalogSwissChoice: Codable, Equatable, Sendable {
    var year = 2024
    var spacing = "0.5"
    var fallback: Int?
}

struct CatalogSwissSurvey: Codable, Equatable, Sendable {
    static let dataset = "swisstopo.swissalti3d"
    static let matterhorn = CatalogAreaKind.place(name: "Matterhorn", provider: "manual",
        bounds: .init(west: 7.65793, south: 45.97658, east: 7.65804, north: 45.97666))
    struct Cell: Codable, Hashable, Sendable {
        let east: Int
        let north: Int
        var key: String { "\(east)-\(north)" }
    }
    struct Tile: Codable, Equatable, Sendable {
        let cell: Cell
        let year: Int
        let checksum: String
    }

    var choice: CatalogSwissChoice
    var tiles: [Tile] = []
    var gaps: [Cell] = []
    var searched = false
}

/// Review native production cells before allowing the host's Add to Map.
@MainActor
struct CatalogSwissReview: View {
    @Bindable var model: CatalogSearchModel
    @State private var confirm = false

    private func change(_ edit: (inout CatalogSwissChoice) -> Void) {
        var next = model.surveyChoice
        edit(&next)
        model.chooseSurvey(next)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Label("swissALTI3D", systemImage: "mountain.2").font(.title2.weight(.semibold))
            Text("Swiss terrain · LV95 grid · LN02 heights in metres").foregroundStyle(.secondary)
            Picker("Survey edition", selection: Binding(get: { model.surveyChoice.year }, set: { year in
                change { $0.year = year; $0.fallback = nil }
            })) {
                ForEach((2019...2026).reversed(), id: \.self) { year in Text(String(year)).tag(year) }
            }
            Picker("Grid spacing", selection: Binding(get: { model.surveyChoice.spacing }, set: { spacing in
                change { $0.spacing = spacing }
            })) {
                Text("0.5 m").tag("0.5")
                Text("2 m").tag("2")
            }
            .pickerStyle(.segmented)
            if model.surveyChoice.year > 2019 {
                Picker("If a tile is missing", selection: Binding(get: { model.surveyChoice.fallback ?? 0 }, set: { year in
                    change { $0.fallback = year == 0 ? nil : year }
                })) {
                    Text("Leave a gap").tag(0)
                    ForEach((2019..<model.surveyChoice.year).reversed(), id: \.self) { year in
                        Text("Use \(String(year)) at the same spacing").tag(year)
                    }
                }
            }
            HStack {
                Button("Matterhorn recipe") {
                    model.clip = true
                    model.layerName = nil
                    model.chooseArea(CatalogSwissSurvey.matterhorn)
                    model.chooseSurvey(.init())
                }
                if model.isFindingSwissSurveys {
                    ProgressView().controlSize(.small)
                    Button("Stop") { model.stopSwissSurveySearch(); model.replan() }
                } else {
                    Button("Find Surveys…") { confirm = true }
                        .disabled(model.isPlanning || !model.clip)
                }
            }
            if let survey = model.plan?.serviceOptions?.survey, !model.isPlanning {
                coverage(survey)
            }
            if let detail = model.plan?.requestedDetail, !model.isPlanning {
                Text(detail).font(.callout).foregroundStyle(.secondary)
            }
            let saved = model.document.state.layers.filter { $0.source?.datasetId == CatalogSwissSurvey.dataset }
            if !saved.isEmpty {
                Menu("Review a refresh…") {
                    ForEach(saved, id: \.id) { layer in
                        Button(layer.name) { model.reopenSurvey(layer: layer.id) }
                    }
                }
                Text("Reuse a saved area and survey, then choose Find Surveys for current coverage. Add creates a new layer and keeps your edits on the original.")
                    .font(.caption)
            }
        }
        .confirmationDialog("Find surveys at data.geo.admin.ch?", isPresented: $confirm, titleVisibility: .visible) {
            Button("Send Area and Find Surveys") { model.findSwissSurveys() }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("Send the selected area and a two-cell halo to the federal STAC catalog over HTTPS. Elevation downloads start only with Add to Map.")
        }
        .onDisappear { model.stopSwissSurveySearch() }
    }

    @ViewBuilder private func coverage(_ survey: CatalogSwissSurvey) -> some View {
        if !survey.tiles.isEmpty || !survey.gaps.isEmpty {
            Text(survey.searched ? "Federal STAC coverage" : "Matterhorn · cached production index").font(.headline)
            Text("Dates identify survey editions. Individual measurements may be older.").font(.caption)
            ForEach(survey.tiles, id: \.cell) { tile in
                HStack {
                    Text(tile.cell.key).monospacedDigit()
                    Spacer()
                    if tile.year != survey.choice.year {
                        Label("Earlier survey", systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
                    }
                    Text("\(String(tile.year))-01-01").monospacedDigit()
                }
            }
            ForEach(survey.gaps, id: \.self) { cell in
                Label("Gap at \(cell.key) · NoData", systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
            }
        }
    }
}
