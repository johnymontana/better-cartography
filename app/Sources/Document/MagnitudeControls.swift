// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

struct MagnitudeRecipe: Codable, Equatable {
    var mapping: String
    var measure: String
    var referenceValue, referencePt, minimumPt, maximumPt: Double
    var outside, zero, negative, missing: String
    var samples, graduatedPt: [Double]?
    var decimals: Int
}

struct MagnitudeEntry: Decodable, Equatable {
    let classId: String
    let value: Double?
    let diameterPt: Double
    let label, status: String
}

struct MagnitudeReport: Decodable {
    let omitted, minimum, capped, zero: Int
    let entries: [MagnitudeEntry]
    let warnings: [String]
}

struct MagnitudeDraft: Equatable {
    var enabled = false
    var mapping = "area"
    var measure = "radius"
    var referenceValue = "4"
    var reference = "6"
    var minimum = "1"
    var maximum = "18"
    var outside = "clamp"
    var zero = "omit"
    var negative = "omit"
    var missing = "omit"
    var samples = ""
    var lengths = ""
    var decimals = 2

    init(_ recipe: MagnitudeRecipe? = nil) {
        guard let recipe else { return }
        enabled = true
        mapping = recipe.mapping
        measure = recipe.measure
        referenceValue = String(recipe.referenceValue)
        reference = String(recipe.referencePt)
        minimum = String(recipe.minimumPt)
        maximum = String(recipe.maximumPt)
        outside = recipe.outside
        zero = recipe.zero
        negative = recipe.negative
        missing = recipe.missing
        samples = (recipe.samples ?? []).map { String($0) }.joined(separator: ", ")
        lengths = (recipe.graduatedPt ?? []).map { String($0) }.joined(separator: ", ")
        decimals = recipe.decimals
    }

    static func number(_ text: String) throws -> Double {
        guard let n = Double(text.trimmingCharacters(in: .whitespacesAndNewlines)), n.isFinite else {
            throw EngineError.Failed(message: "Enter finite numbers. Separate multiple values with commas.")
        }
        return n
    }

    func payload() throws -> MagnitudeRecipe? {
        guard enabled else { return nil }
        func numbers(_ text: String) throws -> [Double]? {
            if text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return nil }
            return try text.split(separator: ",", omittingEmptySubsequences: false).map { try Self.number(String($0)) }
        }
        return try MagnitudeRecipe(mapping: mapping, measure: measure,
            referenceValue: Self.number(referenceValue), referencePt: Self.number(reference),
            minimumPt: Self.number(minimum), maximumPt: Self.number(maximum),
            outside: outside, zero: zero, negative: negative, missing: missing,
            samples: numbers(samples), graduatedPt: mapping == "graduated" ? numbers(lengths) : nil, decimals: decimals)
    }
}

struct MagnitudeControls: View {
    @Binding var draft: MagnitudeDraft

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Toggle("Size circles by magnitude", isOn: $draft.enabled)
            if draft.enabled {
                Form {
                    Picker("Scale", selection: $draft.mapping) {
                        Text("Area proportional").tag("area")
                        Text("Linear length").tag("linear")
                        Text("Graduated by class").tag("graduated")
                    }
                    Picker("All lengths in points", selection: $draft.measure) {
                        Text("Radius").tag("radius")
                        Text("Diameter").tag("diameter")
                    }.pickerStyle(.segmented)
                    if draft.mapping == "graduated" {
                        TextField("Class lengths", text: $draft.lengths, prompt: Text("One per class, separated by commas"))
                    } else {
                        HStack {
                            TextField("Reference value", text: $draft.referenceValue)
                            TextField("Length (pt)", text: $draft.reference)
                        }
                    }
                    HStack {
                        TextField("Minimum (pt)", text: $draft.minimum)
                        TextField("Maximum (pt)", text: $draft.maximum)
                    }
                    Picker("Outside limits", selection: $draft.outside) {
                        Text("Clamp to the nearest limit").tag("clamp")
                        Text("Omit").tag("omit")
                    }
                    policy("Zero", selection: $draft.zero)
                    policy("Negative", selection: $draft.negative)
                    policy("Missing or invalid", selection: $draft.missing)
                    TextField("Legend values", text: $draft.samples, prompt: Text("Optional, one per class"))
                    Stepper("Decimal places · \(draft.decimals)", value: $draft.decimals, in: 0...8)
                }
                Text("Legend values use the classification units. Leave blank to sample the highest observed value in each class.")
                    .foregroundStyle(.secondary)
            }
        }
    }

    private func policy(_ title: String, selection: Binding<String>) -> some View {
        Picker(title, selection: selection) {
            Text("Omit").tag("omit")
            Text("Use minimum").tag("minimum")
        }
    }
}

struct MagnitudeReadout: View {
    let report: MagnitudeReport
    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Circle size samples").font(.headline)
            Text("\(report.omitted) omitted · \(report.minimum) at minimum · \(report.capped) capped · \(report.zero) zeros")
            MagnitudeEntries(entries: report.entries)
            ForEach(report.warnings, id: \.self) { warning in
                Text(warning).foregroundStyle(.orange)
            }
        }
    }
}

struct MagnitudeEntries: View {
    let entries: [MagnitudeEntry]
    var body: some View {
        ForEach(entries.indices, id: \.self) { index in
            let item = entries[index]
            Text("\(item.label) · diameter \(item.diameterPt, format: .number.precision(.fractionLength(0...4))) pt")
                .textSelection(.enabled)
        }
    }
}
