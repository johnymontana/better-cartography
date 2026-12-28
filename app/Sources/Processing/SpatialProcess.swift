// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

struct SpatialInput: Codable, Equatable, Sendable {
    let layer, keyColumn: String
}

struct FieldFilterInput: Codable, Equatable, Sendable {
    let field, comparison: String
    let value: String?
}

struct SpatialAggregate: Codable, Equatable, Sendable, Identifiable {
    let id = UUID()
    var field: String?
    var function = "count"
    var output = "feature_count"

    private enum CodingKeys: String, CodingKey { case field, function, output }
}

struct SpatialOperationInput: Codable, Equatable, Sendable {
    let kind: String
    var other: SpatialInput?
    var filter: FieldFilterInput?
    var prefix: String?
    var settings: BufferInput?
    var method: String?
    var unit: String?
    var maximum: Double?
    var predicate: String?
    var output: LocationOutputInput?
    var keepUnmatched: Bool?
    var groupBy: [String]?
    var aggregates: [SpatialAggregate]?
}

struct SpatialProcessInput: Codable, Equatable, Sendable {
    let processingEpsg: UInt32
    let decimalPlaces: UInt8?
    let operation: SpatialOperationInput
}

struct SpatialReviewDetails: Decodable, Sendable {
    struct Field: Decodable, Sendable {
        let name, dataType: String
    }
    let leftRows, rightRows, emptyOmitted: UInt64
    let fields: [Field]
    let distance: DistanceDetails?
    let location: LocationDetails?
}

struct SpatialOptions: Equatable {
    var kind = "extract"
    var epsg = ""
    var decimals = -1
    var other = "" { didSet { if oldValue != other { otherKey = "" } } }
    var otherKey = ""
    var prefix = "right_"
    var filterField = ""
    var comparison = "equal"
    var literal = ""
    var groups: [String] = []
    var aggregates: [SpatialAggregate] = []
    var distance = DistanceOptions()
    var location = LocationOptions()
    var usesDistance: Bool { ["buffer", "nearest", "nearest_join", "measure"].contains(kind) }
    var needsOther: Bool { ["nearest", "nearest_join", "by_location", "merge", "clip", "intersect", "difference"].contains(kind) }
    var needsLiteral: Bool { !["is_null", "is_not_null"].contains(comparison) }

    var input: SpatialProcessInput? {
        guard let code = UInt32(epsg), code > 0 else { return nil }
        var op = SpatialOperationInput(kind: kind)
        if needsOther {
            guard !other.isEmpty && !otherKey.isEmpty else { return nil }
            op.other = SpatialInput(layer: other, keyColumn: otherKey)
        }
        if kind == "extract", !filterField.isEmpty {
            op.filter = FieldFilterInput(field: filterField, comparison: comparison, value: needsLiteral ? literal : nil)
        }
        if usesDistance && !distance.configure(&op) { return nil }
        if kind == "by_location" {
            op.predicate = location.predicate
            op.output = location.output
        }
        if kind == "nearest_join" {
            op.prefix = location.prefix
            op.keepUnmatched = location.keepUnmatched
        }
        if kind == "intersect" { op.prefix = prefix }
        if kind == "dissolve" {
            op.groupBy = groups
            op.aggregates = aggregates
        }
        return SpatialProcessInput(processingEpsg: code, decimalPlaces: usesDistance ? nil : UInt8(exactly: decimals), operation: op)
    }
}

struct SpatialProcessForm: View {
    let model: DerivedVectorRecipeModel
    @Binding var options: SpatialOptions

    private func fields(_ id: String) -> [String] {
        (model.document.state.schemas.columns[id] ?? []).map(\.name)
    }
    private var primary: [String] { fields(model.sourceID) }

    var body: some View {
        GroupBox("Spatial operation") {
            VStack(alignment: .leading, spacing: 9) {
                Picker("Operation", selection: $options.kind) {
                    Text("Extract by selection or field").tag("extract")
                    Text("Merge compatible layers").tag("merge")
                    Text("Clip to polygons").tag("clip")
                    Text("Intersect with polygons").tag("intersect")
                    Text("Difference from polygons").tag("difference")
                    Text("Dissolve by field").tag("dissolve")
                    Text("Buffer").tag("buffer")
                    Text("Measure length and area").tag("measure")
                    Text("Nearest distance").tag("nearest")
                    Section("Spatial joins") {
                        Text("Select or join by location").tag("by_location")
                        Text("Join nearest feature").tag("nearest_join")
                    }
                }
                LabeledContent("Projected EPSG code") {
                    TextField("Projected EPSG code", text: $options.epsg, prompt: Text("e.g. 32612"))
                }
                if options.usesDistance {
                    DistanceControls(model: model, options: $options, fields: primary)
                } else {
                    Picker("Coordinate precision", selection: $options.decimals) {
                        Text("Full precision").tag(-1)
                        ForEach(0...8, id: \.self) { digits in
                            Text("\(digits) decimal places").tag(digits)
                        }
                    }
                    Text("Precision is applied in the projected CRS before and after processing. Collapsed input features are refused.")
                        .font(.caption)
                }
                if options.needsOther { secondary }
                if options.kind == "extract" { fieldFilter }
                if options.kind == "dissolve" { grouping }
            }.padding(6)
        }
    }

    @ViewBuilder private var secondary: some View {
        Picker("Second layer", selection: $options.other) {
            Text("Choose a layer").tag("")
            ForEach(model.sources.filter { $0.id != model.sourceID }, id: \.id) { layer in
                Text(layer.name).tag(layer.id)
            }
        }.onChange(of: options.other, initial: true) { loadOther() }
            .onChange(of: model.document.state.schemas.generation) { loadOther() }
        Picker("Second key", selection: $options.otherKey) {
            Text("Choose a column").tag("")
            ForEach(fields(options.other), id: \.self) { name in Text(name).tag(name) }
        }
        if options.kind == "intersect" {
            LabeledContent("Field prefix") { TextField("Field prefix", text: $options.prefix) }
        }
        if options.kind == "by_location" || options.kind == "nearest_join" {
            LocationForm(options: $options.location, fields: fields(options.other), nearest: options.kind == "nearest_join")
        } else if options.kind == "nearest" {
            Text("Choose any geometry family. Distance is measured to the closest point on each feature.").font(.caption)
        } else {
            Text(options.kind == "merge"
                ? "Choose the same geometry family and identical field names and types."
                : "Use a polygon mask. Intersect includes both sets of attributes. Clip and Difference keep the primary attributes.")
                .font(.caption)
        }
    }

    private func loadOther() {
        guard !options.other.isEmpty else { return }
        model.document.state.schemas.load(options.other, engine: model.document.engine)
    }

    @ViewBuilder private var fieldFilter: some View {
        Picker("Filter field", selection: $options.filterField) {
            Text("No additional filter").tag("")
            ForEach(primary, id: \.self) { field in Text(field).tag(field) }
        }
        if !options.filterField.isEmpty {
            Picker("Comparison", selection: $options.comparison) {
                Text("Equals exact text").tag("equal")
                Text("Does not equal text").tag("not_equal")
                Text("Less than").tag("less")
                Text("At most").tag("at_most")
                Text("Greater than").tag("greater")
                Text("At least").tag("at_least")
                Text("Is null").tag("is_null")
                Text("Is not null").tag("is_not_null")
            }
            if options.needsLiteral { TextField("Comparison value", text: $options.literal) }
        }
    }

    @ViewBuilder private var grouping: some View {
        Text("Group by up to eight fields. Select none to dissolve everything. Null values group together.")
        ForEach(primary, id: \.self) { field in
            Toggle(field, isOn: Binding(get: { options.groups.contains(field) }, set: { selected in
                if selected { options.groups.append(field) }
                else { options.groups.removeAll { $0 == field } }
            }))
        }
        AggregateFields(fields: primary, aggregates: $options.aggregates)
    }
}

struct AggregateFields: View {
    let fields: [String]
    @Binding var aggregates: [SpatialAggregate]

    var body: some View {
        ForEach($aggregates) { $aggregate in
            Divider()
            Picker("Summary", selection: $aggregate.function) {
                ForEach(["count", "sum", "min", "max", "mean"], id: \.self) { name in
                    Text(name.capitalized).tag(name)
                }
            }
            Picker("Summarize", selection: $aggregate.field) {
                Text(aggregate.function == "count" ? "All rows" : "Choose a numeric field").tag(String?.none)
                ForEach(fields, id: \.self) { field in Text(field).tag(Optional(field)) }
            }
            TextField("Output field", text: $aggregate.output)
            Button("Remove Summary") {
                let id = aggregate.id
                aggregates.removeAll { $0.id == id }
            }
        }
        Button("Add Summary") {
            aggregates.append(SpatialAggregate(output: "count_\(aggregates.count + 1)"))
        }.disabled(aggregates.count >= 16)
    }
}

struct SpatialReviewView: View {
    let details: SpatialReviewDetails
    var body: some View {
        Group {
            if let distance = details.distance { DistancePreview(details: distance) }
            LabeledContent("Primary rows", value: details.leftRows.formatted())
            LabeledContent("Secondary rows", value: details.rightRows.formatted())
            LabeledContent("Empty results omitted", value: details.emptyOmitted.formatted())
            DisclosureGroup("Output fields") {
                ForEach(details.fields, id: \.name) { field in
                    LabeledContent(field.name, value: field.dataType).font(.caption)
                }
            }
            Text("The attribute table retains both sets of parent keys in bc_left_ids and bc_right_ids.")
                .font(.caption).textSelection(.enabled)
        }
    }
}
