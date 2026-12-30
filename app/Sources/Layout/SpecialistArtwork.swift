// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// Specialist sheets are bound to the originating window's page and the
/// document selections that supplied their source. Selection-only changes
/// do not advance the engine revision.
struct SpecialistSelection: Equatable {
    let page: String?
    let artwork: [String]
    let layers: Set<String>
    let featureLayer: String?
    let features: Set<Int64>

    @MainActor init(_ layout: LayoutWorkspaceModel) {
        let state = layout.document.state
        page = layout.selectedPage?.id
        artwork = state.selectedArtIDs
        layers = state.selectedLayerIDs
        featureLayer = state.selectedFeatureLayerID
        features = state.selectedFeatureIDs
    }

    @MainActor func matches(_ layout: LayoutWorkspaceModel, history: DocumentLifecycleControl, revision: UInt64) -> Bool {
        let engine = layout.document.engine
        return !history.isClosed() &&
            history.incarnationId() == engine.documentLifecycleControl().incarnationId() &&
            revision == engine.revision() && self == SpecialistSelection(layout)
    }

    static let locked = "Unlock the document before changing artwork."
    static let stale = "The document or selection changed. Close and reopen this sheet to review the current target."
}

struct FireFinderPlacementDraft: Equatable, Sendable {
    let left: String
    let top: String
    let width: String

    func json(unit: LayoutLengthUnit) throws -> String {
        var placement: [String: Any] = [:]
        if !left.isEmpty || !top.isEmpty {
            guard let x = unit.parse(left), let y = unit.parse(top) else {
                throw EngineError.Failed(message: "Enter both Left and Top, or leave both empty.")
            }
            placement["at_pt"] = [x, y]
        }
        if !width.isEmpty {
            guard let w = unit.parse(width), w > 0 else {
                throw EngineError.Failed(message: "Enter a positive panel width.")
            }
            placement["width_pt"] = w
        }
        return String(decoding: try JSONSerialization.data(withJSONObject: placement), as: UTF8.self)
    }
}

/// Use a private in-memory engine to run the same placement command and
/// display-list renderer as insertion. It contains only the dial and trim.
/// No document history, source layers or user data enter this preview.
struct FireFinderPreview: Sendable {
    let engine: Engine
    let page: LayoutPageSummary
    let target: String
    let draft: FireFinderPlacementDraft
    let json: String
    let unit: LayoutLengthUnit

    nonisolated static func prepare(_ draft: FireFinderPlacementDraft, unit: LayoutLengthUnit,
                                    page: LayoutPageSummary) async throws -> Self {
        let json = try draft.json(unit: unit)
        let spec = LayoutPageSpec(name: page.name, sizePt: page.sizePt)
        let engine = Engine()
        try engine.newProject(name: "Placement")
        let added = try engine.pageAdd(specJson: spec.jsonText)
        let blank = try JSONDecoder().decode(LayoutPageSummary.self, from: Data(added.utf8))
        let admission = try engine.documentLifecycleControl().beginNativeEdit()
        defer { admission.finish() }
        try Task.checkCancellation()
        _ = try engine.artAddFireFinder(admission: admission, expectedRevision: engine.revision(),
                                         pageId: blank.id, placementJson: json)
        return Self(engine: engine, page: blank, target: page.id, draft: draft, json: json, unit: unit)
    }
}

struct FireFinderPlacementView: View {
    let page: LayoutPageSummary
    let draft: FireFinderPlacementDraft
    let unit: LayoutLengthUnit
    @Binding var preview: FireFinderPreview?
    @State private var failure: String?

    var body: some View {
        ZStack {
            if let preview, preview.draft == draft {
                StudioPagePreview(engine: preview.engine, request: .init(page: preview.page, pasteboard: .fit,
                    generation: 1, mapGeneration: nil))
                    .id(preview.page.id)
            } else if let failure {
                Label(failure, systemImage: "exclamationmark.triangle")
                    .foregroundStyle(.secondary).padding()
            } else {
                ProgressView("Checking placement…")
            }
        }
        .frame(maxWidth: .infinity).frame(height: 202)
        .background(.quaternary, in: RoundedRectangle(cornerRadius: 6))
        .task(id: draft) {
            preview = nil
            failure = nil
            do {
                try await Task.sleep(for: .milliseconds(170))
                let result = try await FireFinderPreview.prepare(draft, unit: unit, page: page)
                if !Task.isCancelled { preview = result }
            } catch {
                guard !Task.isCancelled else { return }
                if case let EngineError.Failed(message) = error { failure = message }
                else { failure = error.localizedDescription }
            }
        }
    }
}
