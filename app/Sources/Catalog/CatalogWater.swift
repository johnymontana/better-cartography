// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

enum CatalogWater {
    static let stations = "usgs-water.monitoring-locations"
    static let observations = "usgs-water.continuous"
    static let watersheds = "usgs-hydro.wbd"
    static let flowlines = "usgs-hydro.flowlines"
    static let legacy = "usgs-hydro.legacy-nhd"
    static let wetlands = "fws-nwi.wetlands"
    static let imageDates = "fws-nwi.image-dates"

    static func isContext(_ id: String) -> Bool {
        [watersheds, flowlines, legacy, wetlands, imageDates].contains(id)
    }
}

struct CatalogWaterReview: Codable, Equatable, Sendable {
    var stationIds: [String]
    var collections: [String]
    var previousMonthStart: String
    var previousMonthEnd: String
    var previousReadings: String?
}

struct CatalogWaterSelection: Codable, Equatable, Sendable {
    var stationIds: [String]
    var parameterCode: String
    var start: String
    var end: String
}

@MainActor
struct CatalogWaterSection: View {
    let model: CatalogSearchModel
    let plan: CatalogAcquisitionPlan
    let review: CatalogWaterReview
    @State private var choosing = false

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Label(plan.title, systemImage: "drop").font(.title3.weight(.semibold))
            if plan.datasetId != CatalogWater.stations {
                Button("Monitoring locations") { model.browse(.water) }
            }
            if review.stationIds.isEmpty {
                Text("Choose an area up to 2° across and add monitoring locations first. Keep the same area to select stations.")
            } else {
                Text("\(review.stationIds.count) confirmed station IDs in this study area.")
                Button("Choose Measurement and Dates…") { choosing = true }
                    .disabled(model.isPlanning)
            }
            if plan.datasetId == CatalogWater.observations {
                if let detail = plan.requestedDetail { Text(detail).font(.callout).textSelection(.enabled) }
                Text("Readings retain their source units and approval status. A missing reading does not mean zero flow.")
                if let saved = review.previousReadings {
                    Text("Previous month · \(review.previousMonthStart) to \(review.previousMonthEnd) UTC").bold()
                    Text(saved)
                }
            }
            Divider()
            Text("Watershed context").font(.headline)
            Text("Review each layer separately. Add clips it to the study area.")
            ViewThatFits(in: .horizontal) {
                HStack { hydrography }.fixedSize()
                VStack(alignment: .leading) { hydrography }
            }
            Text("3DHP project coverage has gaps. Retired NHD is excluded.")
            ViewThatFits(in: .horizontal) {
                HStack { wetlands }.fixedSize()
                VStack(alignment: .leading) { wetlands }
            }
            Text("Wetlands reflect imagery of varying dates and survey coverage. Verify in the field before making site decisions.")
            DisclosureGroup("Legacy hydrography") {
                context("Retired NHD · separate layer", CatalogWater.legacy)
            }
            DisclosureGroup("USGS Water Data · \(review.collections.count) collections") {
                VStack(alignment: .leading, spacing: 4) {
                    Text("This edition supports monitoring locations and continuous observations. Other entries are listed for reference.")
                    ForEach(review.collections.indices, id: \.self) { i in
                        Text("\(i + 1) · \(review.collections[i])").textSelection(.enabled)
                    }
                }
            }
        }
        .font(.callout)
        .sheet(isPresented: $choosing) {
            WaterMeasurementPicker(review: review, selection: plan.serviceOptions?.water) {
                model.chooseWater($0)
            }
        }
    }

    @ViewBuilder private var hydrography: some View {
        context("WBD · HUC12", CatalogWater.watersheds)
        context("Current 3DHP", CatalogWater.flowlines)
    }

    @ViewBuilder private var wetlands: some View {
        context("NWI wetlands", CatalogWater.wetlands)
        context("Image dates", CatalogWater.imageDates)
    }

    private func context(_ title: String, _ id: String) -> some View {
        Button(title) { model.reviewSavedSource(id) }
            .disabled(plan.datasetId == id)
    }
}

@MainActor
private struct WaterMeasurementPicker: View {
    let review: CatalogWaterReview
    let submit: (CatalogWaterSelection) -> Void
    @State private var draft: CatalogWaterSelection
    @State private var query = ""
    @Environment(\.dismiss) private var dismiss

    init(review: CatalogWaterReview, selection: CatalogWaterSelection?, submit: @escaping (CatalogWaterSelection) -> Void) {
        self.review = review
        self.submit = submit
        let selected = selection?.stationIds.filter { review.stationIds.contains($0) } ?? []
        _draft = State(initialValue: CatalogWaterSelection(stationIds: selected, parameterCode: selection?.parameterCode ?? "00060",
                                                         start: selection?.start ?? review.previousMonthStart,
                                                         end: selection?.end ?? review.previousMonthEnd))
    }

    private var validDates: Bool {
        var calendar = Calendar(identifier: .gregorian)
        guard let utc = TimeZone(secondsFromGMT: 0) else { return false }
        calendar.timeZone = utc
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.calendar = calendar
        formatter.timeZone = utc
        formatter.dateFormat = "yyyy-MM-dd"
        guard let start = formatter.date(from: draft.start), formatter.string(from: start) == draft.start,
              let end = formatter.date(from: draft.end), formatter.string(from: end) == draft.end,
              let days = calendar.dateComponents([.day], from: start, to: end).day else { return false }
        return draft.start >= "1800-01-01" && (0..<31).contains(days)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Choose measurement and dates").font(.title2.bold())
            Picker("Measurement", selection: $draft.parameterCode) {
                Text("Discharge · 00060 · ft³/s or m³/s").tag("00060")
                Text("Gage height · 00065 · ft or m").tag("00065")
            }
            HStack {
                TextField("Start", text: $draft.start)
                TextField("End", text: $draft.end)
            }
            Text(validDates ? "Dates are inclusive in UTC." : "Enter YYYY-MM-DD dates in order, spanning 1–31 days.")
                .foregroundStyle(validDates ? Color.secondary : Color.orange)
            Text("Confirmed station IDs · \(draft.stationIds.count) of 8 selected").bold()
            TextField("Filter by station ID", text: $query)
            ScrollView {
                LazyVStack(alignment: .leading) {
                    ForEach(review.stationIds.filter { query.isEmpty || $0.localizedCaseInsensitiveContains(query) }, id: \.self) { id in
                        Toggle(id, isOn: binding(for: id))
                            .disabled(draft.stationIds.count >= 8 && !draft.stationIds.contains(id))
                    }
                }.frame(maxWidth: .infinity, alignment: .leading)
            }.frame(height: 150)
            HStack {
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
                Spacer()
                Button("Review Observations") {
                    dismiss()
                    submit(draft)
                }
                .keyboardShortcut(.defaultAction)
                .disabled(!validDates || draft.stationIds.isEmpty)
            }
        }.padding(22).frame(width: 480)
    }

    private func binding(for id: String) -> Binding<Bool> {
        Binding(get: { draft.stationIds.contains(id) }, set: { value in
            draft.stationIds.removeAll { $0 == id }
            if value && draft.stationIds.count < 8 {
                draft.stationIds.append(id)
                draft.stationIds.sort()
            }
        })
    }
}
