// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

struct LocationOutputInput: Codable, Equatable, Sendable {
    let mode: String
    var prefix: String?
    var aggregates: [SpatialAggregate]?
    var keepUnmatched: Bool?
}

struct LocationDetails: Decodable, Sendable {
    struct Nulls: Decodable, Sendable {
        let field: String
        let excluded: UInt64
    }
    let pairs, matched, multiple, unmatched, unusedSecondary: UInt64
    let nulls: [Nulls]
    let selectedKeys: [String]
    let selectedRowIds: [Int64]
}

struct LocationOptions: Equatable {
    var predicate = "intersects"
    var mode = "extract"
    var prefix = "right_"
    var keepUnmatched = true
    var aggregates: [SpatialAggregate] = []

    var output: LocationOutputInput {
        var result = LocationOutputInput(mode: mode)
        if mode == "one_to_many" { result.prefix = prefix }
        if mode == "summary" { result.aggregates = aggregates }
        if mode != "extract" { result.keepUnmatched = keepUnmatched }
        return result
    }
}

struct LocationForm: View {
    @Binding var options: LocationOptions
    let fields: [String]
    let nearest: Bool

    var body: some View {
        Group {
            if !nearest {
                Picker("Primary feature", selection: $options.predicate) {
                    Text("Intersects second feature").tag("intersects")
                    Text("Is within second feature").tag("within")
                    Text("Is covered by second feature").tag("covered_by")
                    Text("Contains second feature").tag("contains")
                    Text("Covers second feature").tag("covers")
                    Text("Touches second feature").tag("touches")
                    Text("Overlaps second feature").tag("overlaps")
                    Text("Crosses second feature").tag("crosses")
                    Text("Equals second feature").tag("equals")
                }
                Text("A point on a polygon boundary is covered by the polygon. Within excludes such points.")
                    .font(.caption)
                Picker("Output", selection: $options.mode) {
                    Text("Select or extract matches").tag("extract")
                    Text("One feature per pair").tag("one_to_many")
                    Text("Summarize on primary features").tag("summary")
                }
            }
            if nearest || options.mode != "extract" {
                Toggle("Keep unmatched primary features", isOn: $options.keepUnmatched)
            } else {
                Text("Select the matched features on the map after review, or add a separate layer.")
                    .font(.caption)
            }
            if nearest || options.mode == "one_to_many" {
                LabeledContent("Second field prefix") {
                    TextField("Second field prefix", text: $options.prefix)
                }
            } else if options.mode == "summary" {
                Text("bc_match_count includes every match. Summaries skip null values. An unmatched row has count zero and empty numeric summaries.")
                    .font(.caption)
                AggregateFields(fields: fields, aggregates: $options.aggregates)
            }
        }
    }
}

struct LocationPreview: View {
    let details: LocationDetails

    var body: some View {
        Group {
            LabeledContent("Matching pairs", value: details.pairs.formatted())
            LabeledContent("Matched features", value: details.matched.formatted())
            LabeledContent("Multiple matches", value: details.multiple.formatted())
            LabeledContent("Unmatched features", value: details.unmatched.formatted())
            LabeledContent("Unused secondary features", value: details.unusedSecondary.formatted())
            ForEach(details.nulls, id: \.field) { item in
                LabeledContent("Nulls excluded in \(item.field)", value: item.excluded.formatted())
            }
            DisclosureGroup("Matched source keys") {
                Text(details.selectedKeys.joined(separator: "\n")).textSelection(.enabled)
            }
        }
    }
}
