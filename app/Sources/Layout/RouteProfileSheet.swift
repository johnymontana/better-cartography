// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

@MainActor
struct RouteProfileSheet: View {
    @Bindable var model: RouteProfileModel
    @Environment(\.dismiss) private var dismiss
    @State private var metadata = MetadataRequest()
    @State private var input: RasterGridInput?
    @State private var issue: String?
    @State private var numericDrafts: [String: String] = [:]

    private func number(_ title: String, _ path: WritableKeyPath<RouteProfileModel.Request, Double>) -> some View {
        TextField(title, text: Binding(
            get: { numericDrafts[title] ?? model.request[keyPath: path].formatted(.number.grouping(.never).precision(.fractionLength(0...12))) },
            set: { text in
                numericDrafts[title] = text
                model.editNumber(text, field: title, path: path)
            }
        )).monospacedDigit()
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Label(model.saved == nil ? "Add Route Profile" : "Edit Route Profile", systemImage: "chart.xyaxis.line")
                .font(.title3.bold()).padding()
            Divider()
            HStack(spacing: 0) {
                Form {
                    source
                    chart
                }.formStyle(.grouped).frame(width: 392)
                Divider()
                ScrollView {
                    VStack(alignment: .leading, spacing: 12) {
                        review
                    }.padding().frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            Divider()
            HStack {
                Button("Cancel") { model.stop(); close() }.keyboardShortcut(.cancelAction)
                if model.saved != nil {
                    Button("Detach & Keep Artwork") { if model.detach() { close() } }
                        .disabled(model.document.isLocked || !model.targetIsCurrent || model.preparing)
                }
                Spacer()
                if model.preparing {
                    ProgressView().controlSize(.small)
                    Button("Stop") { model.stop() }
                } else {
                    Button("Preview") { Task { await model.preview() } }.disabled(!model.canPreview)
                }
                Button(model.saved == nil ? "Add Profile" : "Refresh Profile") {
                    if model.apply() { close() }
                }
                .keyboardShortcut(.defaultAction).disabled(!model.canApply)
            }.padding()
        }
        .frame(width: 750, height: 600)
        .onChange(of: model.request.source.dem, initial: true) { loadBand() }
        .onDisappear { metadata.cancel(); model.stop() }
    }

    private func close() {
        if let host = model.host { host.dismiss(nil) } else { dismiss() }
    }

    private var source: some View {
        Section("Route and elevation") {
            Picker("Line layer", selection: $model.request.source.route) {
                if !model.routes.contains(where: { $0.id == model.request.source.route }) {
                    Text("Missing line layer").tag(model.request.source.route)
                }
                ForEach(model.routes, id: \.id) { layer in Text(layer.name).tag(layer.id) }
            }
            TextField("Unique field", text: $model.request.source.keyColumn)
            TextField("Feature key", text: $model.request.source.key)
            Text("For GPX Tracks use gpx_id and trk:1. For Routes try rte:1. Other lines need a unique text or integer field.")
                .font(.caption).foregroundStyle(.secondary)
            Picker("DEM", selection: $model.request.source.dem) {
                if !model.rasters.contains(where: { $0.id == model.request.source.dem }) {
                    Text("Missing GeoTIFF").tag(model.request.source.dem)
                }
                ForEach(model.rasters, id: \.id) { layer in Text(layer.name).tag(layer.id) }
            }
            band
            number("Interval (m)", \.source.intervalM)
            Picker("Interpolation", selection: $model.request.source.interpolation) {
                Text("Nearest").tag("nearest")
                Text("Bilinear").tag("bilinear")
            }
        }
    }

    @ViewBuilder private var band: some View {
        if let input {
            Picker("Band", selection: $model.request.source.band) {
                if !input.bands.contains(where: { !$0.alpha && Int($0.band) == model.request.source.band }) {
                    Text("Unavailable").tag(model.request.source.band)
                }
                ForEach(input.bands.filter { !$0.alpha }, id: \.band) { band in
                    Text("\(band.band) · \(band.datatype) \(band.unit)").tag(Int(band.band))
                }
            }
        } else if metadata.isLoading {
            ProgressView("Reading bands…").controlSize(.small)
        } else if let issue {
            Text(issue).foregroundStyle(.secondary)
        }
        Picker("Undeclared height unit", selection: $model.request.source.missingUnit) {
            Text("Require metadata").tag(String?.none)
            Text("Metres").tag(Optional("metres"))
            Text("Feet").tag(Optional("international_feet"))
            Text("US survey feet").tag(Optional("us_survey_feet"))
        }
    }

    private func loadBand() {
        metadata.cancel()
        input = nil
        issue = nil
        let layer = model.request.source.dem
        guard !layer.isEmpty, model.document.terrainRequests.register(metadata) else { return }
        let engine = model.document.engine
        metadata.start(prepare: {
            try CatalogJSON.decode(RasterGridInput.self, from: engine.rasterInputInfo(layerId: layer))
        }, apply: { input = $0 }, failure: { issue = tableErrorMessage($0) })
    }

    private var chart: some View {
        Section("Artwork") {
            TextField("Title", text: $model.request.chart.title)
            Picker("Labels", selection: $model.request.chart.units) {
                Text("Metric").tag("metric")
                Text("Imperial").tag("imperial")
            }
            Toggle("Raw ascent and descent", isOn: $model.request.chart.showTotals)
            number("Width (pt)", \.chart.sizePt[0])
            number("Height (pt)", \.chart.sizePt[1])
            number("Line width (pt)", \.chart.strokePt)
            ColorPicker("Line", selection: color($model.request.chart.strokeRgb), supportsOpacity: false)
            Toggle("Fill below line", isOn: $model.request.chart.showFill)
            if model.request.chart.showFill {
                ColorPicker("Fill", selection: color($model.request.chart.fillRgb), supportsOpacity: false)
            }
        }
    }

    private func color(_ values: Binding<[UInt8]>) -> Binding<Color> {
        Binding(get: {
            let c = values.wrappedValue
            return Color(.sRGB, red: Double(c[0]) / 255, green: Double(c[1]) / 255, blue: Double(c[2]) / 255)
        }, set: { color in
            guard let c = NSColor(color).usingColorSpace(.sRGB) else { return }
            values.wrappedValue = [c.redComponent, c.greenComponent, c.blueComponent].map {
                UInt8(clamping: Int(($0 * 255).rounded()))
            }
        })
    }

    @ViewBuilder private var review: some View {
        if !model.targetIsCurrent {
            Label(SpecialistSelection.stale, systemImage: "exclamationmark.triangle")
        } else if model.document.isLocked {
            Label(SpecialistSelection.locked, systemImage: "lock")
        } else if let field = model.invalidFields.sorted().first {
            Text("Enter a positive number for \(field).").foregroundStyle(.red)
        } else if let message = model.errorMessage {
            Text(message).foregroundStyle(.red).textSelection(.enabled)
        }
        if model.targetIsCurrent, let problem = model.placementProblem {
            Text(problem).foregroundStyle(.red)
        } else if model.targetIsCurrent {
            Text(model.placementNote).font(.callout)
        }
        if let preview = model.review, model.targetIsCurrent {
            let source = model.request.source
            let line = model.routes.first { $0.id == source.route }?.name ?? "Missing route"
            let dem = model.rasters.first { $0.id == source.dem }?.name ?? "Missing DEM"
            Text("Sampled elevation").font(.headline)
            Text("\(line) · \(source.keyColumn) = \(source.key)")
            Text("\(dem) · Band \(source.band) · \(source.interpolation)").foregroundStyle(.secondary)
            trace(preview)
            Text("Start \(height(preview.positions.first)) · End \(height(preview.positions.last))")
            Text("Every \(source.intervalM.formatted()) m · \(model.request.chart.units) chart").font(.callout)
            Text("Horizontal distance follows each part. Raw totals sum consecutive valid DEM heights within parts. GPX Z is ignored. Vertical datum unknown.")
                .font(.caption)
            metrics(preview.report.metrics, lineage: preview.report.lineage, units: model.request.chart.units)
            ForEach(preview.report.warnings, id: \.self) { warning in
                Text(warning).font(.callout).foregroundStyle(.secondary)
            }
        } else {
            Text("Sampling policy").font(.headline)
            Text("WGS84 geodesic length follows each part in stored order. The interval restarts at each part. Both endpoints are kept.")
            Text("Raw DEM samples only. Source Z and time are ignored. The vertical datum is unknown. Missing heights and separate parts break the trace and the totals.")
            Text("Preview up to 4,096 samples to check gaps and totals. Changing the interval or interpolation may change the ascent and descent.")
        }
        if let saved = model.saved {
            Divider()
            Text("Saved profile").font(.headline)
            Text("\(saved.request.source.intervalM.formatted()) m · \(saved.request.source.interpolation)")
            metrics(saved.metrics, lineage: saved.lineage, units: saved.request.chart.units)
            if saved.manualEdits {
                Text("Generated geometry or text was edited. Undo those edits to refresh, or detach to keep the current artwork.")
            } else {
                Text("Refresh replaces generated paths and labels. Compatible appearance changes and placement are kept. Detach to edit the artwork independently.")
            }
        }
    }

    private func height(_ position: RouteProfileModel.Position?) -> String {
        guard let value = position?.elevationM else { return "missing" }
        let unit = model.request.chart.units == "imperial" ? UnitLength.feet : .meters
        let height = Measurement(value: value, unit: UnitLength.meters).converted(to: unit)
        return height.value.formatted(.number.precision(.fractionLength(0...2))) + " " + unit.symbol
    }

    private func metrics(_ values: RouteProfileModel.Metrics, lineage: RouteProfileModel.Lineage, units: String) -> some View {
        let imperial = units == "imperial"
        let normal = imperial ? UnitLength.feet : .meters
        let long = imperial ? UnitLength.miles : .kilometers
        func distance(_ metres: Double, length: Bool = false) -> String {
            let value = Measurement(value: metres, unit: UnitLength.meters)
            let large = length && value.converted(to: long).value >= 1
            let measure = value.converted(to: large ? long : normal)
            return measure.value.formatted(.number.precision(.fractionLength(large ? 2 : 1))) + " " + measure.unit.symbol
        }
        return VStack(alignment: .leading, spacing: 4) {
            let parts = values.segments == 1 ? "1 part" : "\(values.segments) parts"
            Text("\(distance(values.lengthM, length: true)) · \(parts)")
            Text("\(distance(values.minM)) – \(distance(values.maxM)) elevation")
            if let up = values.ascentM, let down = values.descentM {
                Text("Ascent \(distance(up)) · Descent \(distance(down))")
            }
            Text("\(values.positions) positions · \(values.missing) missing")
            Text("Revision \(String(lineage.sourceRevision)) · \(lineage.routeCrs) → EPSG:\(String(lineage.rasterEpsg))")
            Text("Source heights in \(lineage.verticalUnit.replacingOccurrences(of: "_", with: " ")) \(lineage.bandUnit.isEmpty ? "(assumed)" : "(declared)")")
            Text("Scale \(String(lineage.scale)) · Offset \(String(lineage.offset))")
        }.font(.callout.monospacedDigit())
    }

    /// Plot the actual samples for review. The page itself uses the engine's
    /// stored, editable vector marks for every display and export backend.
    private func trace(_ preview: RouteProfileModel.Preview) -> some View {
        let m = preview.report.metrics
        return GeometryReader { box in
            Path { path in
                var part: Int?
                for p in preview.positions {
                    guard let v = p.elevationM else { part = nil; continue }
                    let y = m.maxM == m.minM ? 0.5 : (m.maxM - v) / (m.maxM - m.minM)
                    let at = CGPoint(x: box.size.width * p.distanceM / m.lengthM, y: box.size.height * y)
                    if part == p.segment { path.addLine(to: at) } else { path.move(to: at) }
                    part = p.segment
                }
            }.stroke(Color.accentColor, lineWidth: 1.5)
        }.frame(height: 82).padding(8).background(.quaternary, in: RoundedRectangle(cornerRadius: 6))
    }
}
