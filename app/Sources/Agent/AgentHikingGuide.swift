// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import CartoEngine
import SwiftUI

extension AgentMapBrief {
    var offersHikingGuide: Bool {
        let text = request.original.lowercased()
        let medium = Set(request.medium.uppercased().split { !$0.isLetter && !$0.isNumber }.map(String.init))
        // The guide's frame setup supports A4 only. Keep an explicit size
        // conflict in the editable brief instead of substituting another size.
        return medium.isDisjoint(with: ["A0", "A1", "A2", "A3", "A5", "A6"]) &&
            (request.planTarget == nil || request.planTarget == .pagePDF) &&
            (request.purpose == "Trail map" || text.contains("hiking map")) && text.contains("landmark") && text.contains("contour")
            && (text.contains("key") || text.contains("legend"))
            && (text.contains("page") || text.contains("print") || request.planTarget == .pagePDF)
    }

    var hikingReady: Bool {
        offersHikingGuide && request.planTarget == .pagePDF &&
            [request.area, request.audience].allSatisfy { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
    }
}

/// Transient, one-conversation checklist. Every action needs a separate click.
/// Only the native host supplies identities. A plan or file name cannot bind a role.
@MainActor @Observable
final class AgentHikingGuide {
    enum Role: String, CaseIterable, Sendable {
        case trails = "Trails", sites = "Landmarks", elevation = "Elevation", contours = "Contours"
    }

    enum Action: String {
        case catalog = "Compare sources for this view"
        case local = "Choose a local vector file"
        case projection = "Check projection"
        case terrain = "Choose a local DEM"
        case contours = "Review contours"
        case design = "Review trail symbols & landmark names"
        case layout = "Fit the view on A4"
        case credits = "Check credits"
        case proof = "Check page proof"
        case pdf = "Choose PDF destination…"
    }

    struct Input: Sendable, Equatable {
        let id: String
        let revision: UInt64
        let detail: String
    }

    /// Starting a new run clears the chat's previous page result. Keep the
    /// exact proof the user checked through provider preparation and approval.
    struct PDFProof {
        let runID: UUID
        let pageID: String
        let revision: UInt64

        func matches(confirmation: UUID?, page: String, revision: UInt64, format: String?) -> Bool {
            confirmation == runID && page == pageID && revision == self.revision && format == "pdf"
        }
    }

    let origin: MapWorkflowPlan.Origin
    let request: MapBriefRequest
    let pins: [AgentMapBrief.Label]
    private(set) var inputs: [Role: Input] = [:]
    private(set) var reading = false
    var message: String?
    var interval = ""
    var proofRun: UUID?
    private(set) var deliveryProof: PDFProof?
    private(set) var checkedRevision: UInt64?

    init(_ brief: AgentMapBrief) {
        origin = brief.origin
        request = brief.request
        pins = brief.pins
    }

    var complete: Bool { Role.allCases.allSatisfy { inputs[$0] != nil } }

    private nonisolated static func inspect(_ role: Role, layer: AgentMapBrief.Layer, engine: Engine,
                                            elevation: String?) throws -> Input {
        let id = layer.id
        let summary = engine.listLayers().first { $0.id == id }
        let attribution = summary?.attribution ?? summary?.source?.attribution ?? "Check local source terms"
        if let source = summary?.source, source.completeness != "complete" {
            throw EngineError.Failed(message: "The Catalog source has incomplete or unknown coverage.")
        }
        let description: String
        guard layer.visible else { throw EngineError.Failed(message: "Show this layer before reviewing it.") }
        if role == .elevation {
            guard layer.kind == "terrain" else { throw EngineError.Failed(message: "Choose a prepared DEM.") }
            description = try AgentImportReview.terrainDetail(id, engine: engine)
        } else {
            guard layer.kind == "vector" else { throw EngineError.Failed(message: "Choose a vector layer.") }
            let table = try engine.describeLayer(layerId: id)
            let shape = table.geometryType?.uppercased() ?? ""
            let lineage = try engine.terrainVectorLineage(layerId: id)
            guard table.rowCount > 0, !table.crs.isEmpty, table.crs.lowercased() != "unknown",
                  shape.contains(role == .sites ? "POINT" : "LINESTRING") else {
                throw EngineError.Failed(message: "Check geometry, row count and source CRS for \(role.rawValue).")
            }
            if role == .contours {
                guard let elevation, let lineage, lineage.contour, lineage.sourceLayerId == elevation,
                      lineage.featureCount > 0 else {
                    throw EngineError.Failed(message: "Choose contours derived from the confirmed elevation layer.")
                }
                let report = try CatalogJSON.decode(TerrainSourceConflicts.self,
                    from: engine.terrainSourceConflicts(layerId: elevation, sourcesJson: nil))
                guard report.layerId == elevation, report.currentDerivedLayerIDs.contains(id) else {
                    throw EngineError.Failed(message: "These contours use an earlier DEM. Hide them and generate contours from the current elevation source.")
                }
            } else if role == .trails, let source = summary?.source {
                guard WorkflowData.role(for: source.datasetId) == .trails,
                      WorkflowData.hasPaths(id, engine: engine) else {
                    throw EngineError.Failed(message: "No supported trail classification in this Catalog layer.")
                }
            } else if lineage != nil {
                throw EngineError.Failed(message: "Terrain derivatives cannot supply trails or landmarks.")
            }
            description = "\(table.rowCount) rows · \(shape) · \(table.crs)"
        }
        return Input(id: id, revision: layer.revision, detail: "\(layer.name) · \(description)\n\(attribution)")
    }

    /// A hand edit invalidates only the affected choices. A terrain change
    /// also invalidates its derived lines. Proof is always revision-specific.
    func reconcile(_ context: AgentMapBrief.Context) {
        inputs = inputs.filter { _, input in
            context.layers.contains { $0.id == input.id && $0.visible && $0.revision == input.revision }
        }
        if inputs[.elevation] == nil { inputs[.contours] = nil }
        if !complete || context.revision != checkedRevision { proofRun = nil }
        checkedRevision = context.revision
    }

    func check(_ role: Role? = nil, document: MapDocument, chat: AgentChatModel) async {
        guard !reading, chat.ownsHike(self, document: document) else { return }
        let selected = document.state.selectedLayerID
        let engine = document.engine, documentID = origin.documentID
        reading = true
        defer { reading = false }
        do {
            try await document.synchronizeAgentContext(attachSelection: chat.includesSelection)
            let context = try await Task.detached { try AgentMapBrief.read(engine, documentID: documentID).0 }.value
            guard chat.ownsHike(self, document: document), engine.revision() == context.revision else { return }
            reconcile(context)
            guard let role else { return }
            guard let layer = context.layers.first(where: { $0.id == selected }) else {
                throw EngineError.Failed(message: "Select one visible layer in the map sidebar.")
            }
            let terrain = inputs[.elevation]?.id
            let input = try await Task.detached {
                try Self.inspect(role, layer: layer, engine: engine, elevation: terrain)
            }.value
            guard chat.ownsHike(self, document: document), engine.revision() == context.revision,
                  document.state.selectedLayerID == selected else { throw AgentMapBrief.BriefError.changed }
            if inputs[role] != input {
                proofRun = nil
                if role == .elevation { inputs[.contours] = nil }
            }
            inputs[role] = input
            message = nil
        } catch { message = tableErrorMessage(error) }
    }

    func goal(_ action: Action, document: MapDocument, chat: AgentChatModel) throws -> String {
        guard !reading else { throw AgentMapBrief.BriefError.changed }
        deliveryProof = nil
        let engine = document.engine
        let context = try AgentMapBrief.read(engine, documentID: origin.documentID).0
        reconcile(context)
        switch action {
        case .catalog:
            _ = try AgentProjectionReview.localBounds(engine.viewExtent(), display: engine.crs())
            return "Get trails and elevation for this map"
        case .local: return "Choose a local file to import"
        case .terrain: return "Import a local elevation GeoTIFF"
        case .projection: return "Which projection fits this map?"
        case .contours:
            let value = interval.trimmingCharacters(in: .whitespacesAndNewlines)
            guard let dem = inputs[.elevation], document.state.selectedLayerID == dem.id,
                  value.range(of: #"^[0-9]+(?:\.[0-9]+)?$"#, options: .regularExpression) != nil,
                  value.count <= 10, (Double(value) ?? 0) > 0 else {
                throw EngineError.Failed(message: "Select the confirmed DEM and enter one positive interval in metres.")
            }
            return "Add \(value) m contours with each fifth line emphasized"
        default: break
        }
        guard complete else { throw EngineError.Failed(message: "Confirm the current inputs before continuing.") }
        switch action {
        case .design:
            guard let line = inputs[.trails], let sites = inputs[.sites] else { throw AgentMapBrief.BriefError.changed }
            let goal = "Improve the style and labels for trail lines \(line.id) and landmark points \(sites.id). Propose readable trail strokes and sourced landmark names. Do not infer access or invent routes."
            return AgentMapBrief.designPrompt(goal, pins: pins)
        case .layout: return "Fit this map on an A4 \(request.orientation == "Landscape" ? "landscape" : "portrait") page"
        case .credits: return "Which sources should I credit?"
        case .proof: return "Check this page proof"
        case .pdf:
            guard let result = chat.pageResult, result.preflight?.profile == "proof", result.isCurrent(document),
                  result.runID == proofRun, context.revision == result.revision else {
                throw EngineError.Failed(message: "Check and confirm the current page proof before choosing a destination.")
            }
            let items = try JSONDecoder().decode([LayoutArtItem].self, from: Data(engine.artList(pageId: result.pageID).utf8))
            let frames = items.filter { $0.kind == .frame && $0.visible && $0.parentID == nil }
            guard frames.count == 1, let frame = frames.first, let sites = inputs[.sites],
                  try LayoutFrameOverrides.deliveryFrame(frame.id, pageID: result.pageID, engine: engine,
                      requiring: Set(inputs.values.map(\.id)), labels: Set(pins.map(\.layerID)).union([sites.id])) != nil,
                  items.contains(where: { item in
                      guard item.kind == .legend, item.visible, item.parentID == nil,
                            let data = try? JSONValue.parse(engine.pageLegendGet(artId: item.id)) else { return false }
                      let layers = Set(data["entries"]?.arrayValue?.compactMap { $0["id"]?["layer_id"]?.stringValue } ?? [])
                      let expected = [Role.trails, .sites, .contours].compactMap { inputs[$0]?.id }
                      return data["frame_id"] == .string(frame.id) && data["overflow"] == .array([]) &&
                          expected.allSatisfy(layers.contains)
                  }) else { throw EngineError.Failed(message: "Check the visible map frame, landmark labels and a linked key for trails, landmarks and contours.") }
            deliveryProof = PDFProof(runID: result.runID, pageID: result.pageID, revision: result.revision)
            return "Export this whole page as a PDF"
        default: throw AgentMapBrief.BriefError.changed
        }
    }
}

struct AgentHikingGuideView: View {
    @Bindable var guide: AgentHikingGuide
    let document: MapDocument
    let chat: AgentChatModel
    @State private var showing = false

    var body: some View {
        VStack(alignment: .leading) {
            Button("Hiking map · \(guide.inputs.count)/4 inputs", systemImage: "figure.hiking") { showing = true }
                .popover(isPresented: $showing) {
                    ScrollView {
                        VStack(alignment: .leading, spacing: 9) {
                            HStack {
                                Text("Hiking map").font(.headline)
                                Spacer()
                                Button("End guide") { chat.endHike(guide) }
                            }
                            Text(guide.request.area + " · " + guide.request.audience).bold()
                            if !guide.pins.isEmpty { BriefPinReminder(pins: guide.pins) }
                            Text("Compare the current view with the intended valley. Check source terms, coverage and trail access separately. This map cannot establish safe passage.")
                            action(.catalog)
                            Text("Declined a download? Inspect your files instead. Check projection before adding terrain.")
                            HStack { action(.local); action(.projection) }
                            action(.terrain)
                            Divider()
                            Text("Inspect each source, then select the matching layer in the sidebar. Confirm its identity and coverage.").font(.callout)
                            ForEach(AgentHikingGuide.Role.allCases, id: \.self) { role in
                                Button("Use selected layer for \(role.rawValue)") {
                                    Task { await guide.check(role, document: document, chat: chat) }
                                }
                                if let input = guide.inputs[role] {
                                    Text(input.detail).font(.caption).textSelection(.enabled)
                                }
                            }
                            if guide.reading { ProgressView().controlSize(.small) }
                            HStack {
                                TextField("Interval (m)", text: $guide.interval)
                                action(.contours)
                            }
                            Text("Use the selected elevation layer. Every fifth line is an index contour.")
                            Divider()
                            Group {
                                action(.design)
                                Text("After edits, confirm changed inputs. Review symbols, sourced labels and the trail line above contours at print size.")
                                action(.layout)
                                Text("Open Layout. Add a title, linked key and source lines. Check distance units against the frame scale.")
                                HStack { action(.credits); action(.proof) }
                                if let result = chat.pageResult, result.preflight?.profile == "proof", result.isCurrent(document) {
                                    Toggle("I checked the proof, key, credits and print legibility", isOn: Binding(
                                        get: { guide.proofRun == result.runID },
                                        set: { guide.proofRun = $0 ? result.runID : nil }))
                                    action(.pdf).disabled(guide.proofRun != result.runID)
                                }
                            }.disabled(!guide.complete)
                            if let message = guide.message { Text(message).foregroundStyle(.secondary) }
                        }.padding().frame(width: 360, alignment: .leading)
                    }.frame(height: 570).controlSize(.small)
                }
            if let message = guide.message { Text(message).font(.caption).foregroundStyle(.secondary) }
        }
        .disabled(!chat.ownsHike(guide, document: document))
        .task(id: document.state.revision) {
            if !guide.inputs.isEmpty, guide.checkedRevision != UInt64(clamping: document.state.revision) {
                await guide.check(document: document, chat: chat)
            }
        }
    }

    private func action(_ step: AgentHikingGuide.Action) -> some View {
        Button(step.rawValue) {
            showing = false
            Task { await chat.hikingStep(step, guide: guide, document: document) }
        }.disabled(guide.reading)
    }
}
