// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

struct LocalProjection: Decodable, Sendable {
    let targetCrs, reason: String
    let metresPerUnit, maxSampledScaleError: Double
    let suggested: Bool
}

struct DistanceDetails: Decodable, Sendable {
    struct Sample: Decodable, Sendable {
        let key: String
        let length, area, distance: Double?
        let nearest: String?
        let ties: UInt64?
    }
    let method, unit, sourceSnapshot: String
    let projection: LocalProjection?
    let maxChordError: Double?
    let collapsedKeys: [String]
    let unmatched, tied: UInt64
    let samples: [Sample]
}

struct BufferInput: Codable, Equatable, Sendable {
    struct Radius: Codable, Equatable, Sendable {
        let type: String
        var field, expression: String?
        var value: Double?
    }
    let radius: Radius
    let unit, cap, join: String
    let mitreLimit: Double
    let segments: UInt8
    let dissolve, allowErosion: Bool
}

struct DistanceOptions: Equatable {
    var unit = "metres"
    var method = "ellipsoidal"
    var radius = "10"
    var field = ""
    var expression = ""
    var mode = "fixed"
    var cap = "round"
    var join = "round"
    var limit = 5
    var segments = 16
    var dissolve = false
    var erosion = false
    var maximum = ""

    func configure(_ op: inout SpatialOperationInput) -> Bool {
        switch op.kind {
        case "buffer":
            var input = BufferInput.Radius(type: mode)
            switch mode {
            case "fixed":
                guard let value = Double(radius), value.isFinite else { return false }
                input.value = value
            case "expression":
                guard !expression.isEmpty else { return false }
                input.expression = expression
            case "field":
                guard !field.isEmpty else { return false }
                input.field = field
            default: return false
            }
            guard let count = UInt8(exactly: segments) else { return false }
            op.settings = BufferInput(radius: input, unit: unit, cap: cap, join: join,
                                      mitreLimit: Double(limit), segments: count,
                                      dissolve: dissolve, allowErosion: erosion)
        case "measure":
            op.method = method
            op.unit = unit
        case "nearest", "nearest_join":
            op.method = "planar"
            op.unit = unit
            if !maximum.isEmpty {
                guard let value = Double(maximum), value.isFinite else { return false }
                op.maximum = value
            }
        default: return false
        }
        return true
    }
}

struct DistanceControls: View {
    let model: DerivedVectorRecipeModel
    @Binding var options: SpatialOptions
    let fields: [String]

    var body: some View {
        Group {
            Button("Suggest Local CRS") { model.suggestProjection() }.disabled(!model.canSuggestProjection)
            if let projection = model.projection {
                Text("Full source extent · \(projection.reason)").font(.caption)
                Button("Use \(projection.targetCrs)") {
                    options.epsg = String(projection.targetCrs.dropFirst("EPSG:".count))
                }
            }
            Picker("Distance unit", selection: $options.distance.unit) {
                Text("Metres").tag("metres")
                Text("International feet").tag("feet")
                Text("US survey feet").tag("us_survey_feet")
            }
            switch options.kind {
            case "buffer":
                BufferControls(values: $options.distance, fields: fields)
            case "measure":
                Picker("Method", selection: $options.distance.method) {
                    Text("Ellipsoidal").tag("ellipsoidal")
                    Text("Planar").tag("planar")
                }
                Text("Adds bc_length and bc_area in the chosen unit and its square. Ellipsoidal measurement uses the original geometry. The EPSG code sets the output projection.")
                    .font(.caption)
            default:
                TextField("Maximum distance (optional)", text: $options.distance.maximum)
                Text("Planar distance. Equal nearest distances use the first key in sorted order. All tied keys are saved. Unmatched distances are empty.")
                    .font(.caption)
            }
            Text("Choose up to 256 primary features. Full precision uses source geometry independently of display changes.")
                .font(.caption)
        }
    }
}

private struct BufferControls: View {
    @Binding var values: DistanceOptions
    let fields: [String]

    var body: some View {
        Group {
            Picker("Planar radius", selection: $values.mode) {
                Text("Fixed distance").tag("fixed")
                Text("Numeric field").tag("field")
                Text("Arithmetic expression").tag("expression")
            }
            switch values.mode {
            case "field":
                Picker("Numeric field", selection: $values.field) {
                    Text("Choose a field").tag("")
                    ForEach(fields, id: \.self) { name in Text(name).tag(name) }
                }
            case "expression":
                TextField("Expression", text: $values.expression, prompt: Text("width / 2"))
                Text("Use numeric fields, constants, parentheses and + − * / %.").font(.caption)
            default:
                TextField("Radius", text: $values.radius)
            }
            Picker("Line cap", selection: $values.cap) {
                Text("Round").tag("round")
                Text("Flat").tag("flat")
                Text("Square").tag("square")
            }
            Picker("Corner join", selection: $values.join) {
                Text("Round").tag("round")
                Text("Mitre").tag("mitre")
                Text("Bevel").tag("bevel")
            }
            if values.join == "mitre" {
                Stepper("Mitre ratio limit \(values.limit)", value: $values.limit, in: 1...20)
            }
            Stepper("Segments per quadrant \(values.segments)", value: $values.segments, in: 2...64)
            Toggle("Dissolve all buffers into one feature", isOn: $values.dissolve)
            Toggle("Allow negative distances for polygon erosion", isOn: $values.erosion)
            Text("Zero or missing distances stop the run. Review collapsed shapes before adding a layer.")
                .font(.caption)
        }
    }
}

struct DistancePreview: View {
    let details: DistanceDetails

    var body: some View {
        Group {
            LabeledContent("Method", value: details.method.capitalized)
            LabeledContent("Units", value: details.unit.replacingOccurrences(of: "_", with: " "))
            if let p = details.projection { Text(p.reason).font(.caption) }
            if let error = details.maxChordError {
                LabeledContent("Maximum arc error", value: String(error))
                if !details.collapsedKeys.isEmpty {
                    Text("Collapsed keys · \(details.collapsedKeys.joined(separator: ", "))").textSelection(.enabled)
                }
            }
            if details.tied > 0 || details.unmatched > 0 {
                Text("\(details.tied) ties · \(details.unmatched) unmatched")
            }
            DisclosureGroup("Sample values (up to 64)") {
                ForEach(details.samples, id: \.key) { item in
                    Text(item.key).bold()
                    if let length = item.length { LabeledContent("Length", value: String(length)) }
                    if let area = item.area { LabeledContent("Area in square units", value: String(area)) }
                    if let value = item.distance { LabeledContent("Distance", value: String(value)) }
                    if let count = item.ties {
                        LabeledContent("Nearest", value: item.nearest ?? "No match")
                        LabeledContent("Nearest count", value: count.formatted())
                    }
                }.font(.caption)
                Text("Source snapshot · \(details.sourceSnapshot)").font(.caption).textSelection(.enabled)
            }
        }
    }
}
