// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

struct KMLTarget: Codable {
    let group, batch, digest: String
}

struct KMLMapping: Decodable {
    struct Folder: Decodable {
        let name: String
        let originalId: String?
    }
    struct Style: Decodable {
        let line, fill, point: String?
        let widthPt, diameterPt: Double?
    }
    let folders: [Folder]
    let family: String
    let style: Style
    let ignoredAssets: Int
    var title: String { (folders.map(\.name) + [family]).joined(separator: " › ") }
}

struct KMLImport: Decodable {
    struct Layer: Decodable {
        struct Choice: Decodable {
            struct Field: Decodable { let name, policy: String }
            let fields: [Field]
        }
        let mapping: KMLMapping
        let choice: Choice
        let warnings: [String]
        let rows: UInt64
    }
    let target: KMLTarget
    let name, file: String
    let layers: [Layer]
}

struct KMLDetails: View {
    let mapping: KMLMapping

    var body: some View {
        let style = mapping.style
        VStack(alignment: .leading, spacing: 4) {
            Text("Source IDs and keys are retained as text.").font(.caption)
            if mapping.family == "Points" {
                LabeledContent("Circle color", value: style.point ?? "Default")
                if let diameter = style.diameterPt { LabeledContent("Circle diameter", value: "\(diameter.formatted()) pt") }
            } else {
                LabeledContent("Line color", value: style.line ?? "Default")
                if let width = style.widthPt { LabeledContent("Line width", value: "\(width.formatted()) pt") }
                if mapping.family == "Polygons" { LabeledContent("Fill color", value: style.fill ?? "Default") }
            }
        }.font(.caption).textSelection(.enabled)
    }
}

struct KMLRefreshPicker: View {
    @Bindable var model: LocalIntakeModel
    let report: LocalInspection

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("New file digest · \(report.digest)").font(.caption).textSelection(.enabled)
            Picker("Destination", selection: $model.refreshGroup) {
                Text("New import group").tag("")
                ForEach(model.imports, id: \.target.group) { saved in
                    Text("Refresh \(saved.name) · \(saved.target.group.prefix(8))").tag(saved.target.group)
                }
            }
            if let prior = model.prior {
                Text("A new version will appear in this group. The previous version and its edits stay in a hidden subgroup. Review any changes to folders, fields and styles below.")
                Text("Current file · \(prior.file) · \(prior.target.digest)").font(.caption).textSelection(.enabled)
                DisclosureGroup("Current folders and fields (\(prior.layers.count))") {
                    ForEach(prior.layers.indices, id: \.self) { index in
                        let layer = prior.layers[index]
                        VStack(alignment: .leading, spacing: 4) {
                            Text("\(layer.mapping.title) · \(layer.rows) rows").bold()
                            Text(layer.choice.fields.map { "\($0.name) (\($0.policy))" }.joined(separator: ", "))
                            KMLDetails(mapping: layer.mapping)
                            ForEach(layer.warnings, id: \.self) { warning in Text(warning) }
                        }.font(.caption).textSelection(.enabled)
                    }
                }
            }
        }
    }
}
