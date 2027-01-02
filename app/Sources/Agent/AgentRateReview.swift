// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import CartoEngine
import SwiftUI

/// Link the existing review cards in one live conversation. No path, file
/// grant, export approval or model suggestion is carried between reviews.
@MainActor @Observable
final class AgentRateReview {
    enum Step { case boundaries, key, join, joined, measure, classified, checking, colors, image, stopped }
    let conversation: UUID
    let firstRun: UUID
    private(set) var revision: UInt64
    private(set) var step = Step.boundaries
    private(set) var layer = ""
    private(set) var keys: [String] = []
    private(set) var fields = Set<String>()
    private(set) var key = ""
    private(set) var message = "Choose the district polygons first. Next, match a vacancy CSV and review the ratio before exporting a map image."
    private(set) var shades: [Double] = []
    private var initialFields = Set<String>()
    private var recipe: ThematicRecipe?
    private var counts: [Int] = []

    init(importing request: GuidedImport, conversation: UUID) {
        firstRun = request.id
        revision = request.revision
        self.conversation = conversation
    }

    func stop(_ explanation: String) {
        message = explanation
        step = .stopped
    }

    func imported(_ review: AgentImportReview, document: MapDocument) {
        guard step == .boundaries, firstRun == review.request.id else { return }
        guard review.layers.count == 1, let target = review.layers.first?.id, let result = review.resultRevision,
              result == revision + 1, document.engine.revision() == result,
              let info = try? document.engine.describeLayer(layerId: target),
              let geometry = info.geometryType?.uppercased(), ["POLYGON", "MULTIPOLYGON"].contains(geometry) else {
            stop("The boundaries were imported. Select a single polygon layer and check its key before joining.")
            return
        }
        layer = target
        revision = result
        initialFields = Set(info.columns.map(\.name))
        keys = info.columns.filter { $0.name != info.geometryColumn && RateMapRequest.join($0.name) != nil }.map(\.name)
        guard !keys.isEmpty else { stop("No supported district identifier found. Check the imported table."); return }
        message = "Choose the district identifier shared with the CSV. Keep leading zeros as text."
        step = .key
    }

    /// Called by the native Join Table button only after the engine publishes.
    /// A duplicate key throws before this point, leaving the CSV chooser active.
    func joined(_ review: AttributeJoin, document: MapDocument, result: JoinSummary) {
        guard step == .join, review.layer == layer, review.key == key, review.revision == revision else { return }
        guard document.engine.revision() == revision + 1, result.matched > 0, result.unconvertibleKeys == 0,
              result.matched + result.unmatchedLayerRows == Int64(review.rows),
              let info = try? document.engine.describeLayer(layerId: layer), info.rowCount == review.rows else {
            stop("The join was saved. Inspect unmatched keys and row counts before classifying, or undo the join.")
            return
        }
        fields = Set(info.columns.map(\.name)).subtracting(initialFields)
        guard fields.count >= 2 else { stop("Check the joined fields. You need vacant units and all units for the same period."); return }
        revision += 1
        message = "\(result.matched) matched, \(result.unmatchedLayerRows) missing. Compare vacant units divided by all units from the same period. Review the class cuts and palette."
        step = .joined
    }

    func allows(value: String, denominator: String?) -> Bool {
        guard step == .measure, fields.contains(value), let denominator, fields.contains(denominator) else { return false }
        return value != denominator
    }

    func classified(_ goal: ThematicGoal, recipe: ThematicRecipe, counts: [Int], document: MapDocument) {
        guard step == .measure, goal.layer == layer, goal.revision == revision, goal.measure == .rate,
              document.engine.revision() == revision + 1, recipe.denominatorSql != nil else {
            stop("Check the saved rate and classes before exporting.")
            return
        }
        revision += 1
        self.recipe = recipe
        self.counts = counts
        message = "\(recipe.valueSql) ÷ \(recipe.denominatorSql ?? "") · \(recipe.units). Review whether the classes keep their order without hue."
        step = .classified
    }

    func next(key: String?) -> String? {
        switch step {
        case .key:
            guard let key, keys.contains(key), let goal = RateMapRequest.join(key) else { return nil }
            self.key = key
            step = .join
            message = "Choose the vacancy CSV. Join both numeric fields. A duplicate key needs a corrected table."
            return goal
        case .joined: step = .measure; return RateMapRequest.classify
        case .classified: step = .checking; return RateMapRequest.proof
        case .colors: step = .image; return RateMapRequest.image
        default: return nil
        }
    }

    func accepts(_ summary: AgentRunSummary, run: UUID, chat: AgentChatModel) -> Bool {
        guard summary.finalRevision == revision, chat.conversationID == conversation else { return false }
        switch step {
        case .boundaries: return run == firstRun
        case .join: return chat.joinReview?.layer == layer && chat.joinReview?.key == key
        case .measure: return chat.thematicReview?.layer == layer && chat.thematicReview?.measure == .rate
        case .checking:
            guard let binding = RateMapRequest.reviewedPalette(summary, run: run, layer: layer),
                  let spec = binding["spec"], let recipe,
                  (try? CatalogJSON.decode(ThematicRecipe.self, from: spec.jsonText)) == recipe,
                  binding["summary"]?["counts"] == .array(counts.map { .integer(Int64($0)) }),
                  let entries = binding["classes"]?.arrayValue, entries.count == counts.count else { return false }
            shades = entries.compactMap { $0["color"]?.stringValue.flatMap(Self.gray) }
            let pairs = zip(shades, shades.dropFirst())
            let ordered = shades.count > 1 && shades.count == counts.count &&
                (pairs.allSatisfy { $0 < $1 } || pairs.allSatisfy { $0 > $1 })
            let measure = "\(recipe.valueSql) ÷ \(recipe.denominatorSql ?? "") · \(recipe.units). "
            message = measure + (ordered ? "Class lightness is ordered. Check missing and invalid colors separately." :
                "Lightness order is unclear. Check class colors and missing values before export.")
            step = .colors
            return true
        case .image: return chat.imageReview?.request.format == "png"
        default: return false
        }
    }

    /// Approximate grayscale swatches from opaque sRGB. This says nothing
    /// about contrast against neighboring content at final output size.
    nonisolated static func gray(_ hex: String) -> Double? {
        guard hex.hasPrefix("#"), hex.count == 7, let rgb = UInt32(hex.dropFirst(), radix: 16) else { return nil }
        func linear(_ bits: UInt32) -> Double {
            let c = Double(bits & 255) / 255
            return c <= 0.04045 ? c / 12.92 : pow((c + 0.055) / 1.055, 2.4)
        }
        let y = 0.2126 * linear(rgb >> 16) + 0.7152 * linear(rgb >> 8) + 0.0722 * linear(rgb)
        return y <= 0.0031308 ? 12.92 * y : 1.055 * pow(y, 1 / 2.4) - 0.055
    }
}

struct AgentRateReviewView: View {
    let progress: AgentRateReview
    let model: AgentChatModel
    let document: MapDocument
    @State private var key = ""

    var body: some View {
        if progress.step != .image {
            VStack(alignment: .leading, spacing: 6) {
                Text("Vacancy rates · Map PNG").font(.headline)
                Text(verbatim: progress.message).font(.callout)
                if progress.step == .key {
                    Picker("District key", selection: $key) {
                        Text("Choose a field").tag("")
                        ForEach(progress.keys, id: \.self) { Text(verbatim: $0).tag($0) }
                    }
                    Button("Review join on selected key") {
                        model.advanceRateMap(progress, document: document, key: key)
                    }.disabled(key.isEmpty)
                } else if progress.step == .joined {
                    Button("Inspect rate fields") { model.advanceRateMap(progress, document: document) }
                } else if progress.step == .classified {
                    Button("Check saved colors in grayscale") { model.advanceRateMap(progress, document: document) }
                } else if progress.step == .colors {
                    HStack(spacing: 2) {
                        ForEach(progress.shades.indices, id: \.self) { i in
                            Color(white: progress.shades[i]).frame(height: 18)
                        }
                    }.accessibilityLabel("Saved classes in grayscale, low to high")
                    Button("Review PNG · All data · 1200 × 800") { model.advanceRateMap(progress, document: document) }
                }
            }
        }
    }
}
