// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import Foundation
import Observation
import SwiftUI

/// Per-window presentation only. The document's AgentChatModel continues to own
/// the one draft, conversation, decisions and run when this surface is hidden.
@MainActor @Observable
final class AgentComposerPresentation {
    var isPresented = true
    var focusRequest: UInt64 = 0
    var expandedInSmallCanvas = false
    @ObservationIgnored var onAsk: (() -> Void)?
    /// Go to Place… among the suggestions (#56): the window opens the place
    /// search. It never reads or sends the composer's text.
    @ObservationIgnored var onGoToPlace: (() -> Void)?
    /// "Find …" or "Add data …" (#777, `CatalogComposerRoute`): the window
    /// opens the catalog with the rest of the draft as its query. The
    /// assistant is not involved. `false` when the window refused the switch
    /// (an unfinished field): the draft stays.
    @ObservationIgnored var onOpenCatalog: ((String) -> Bool)?
    @ObservationIgnored var onOpenDirectory: ((String) -> Bool)?

    /// A user draft may request an offline search. No page, pasted title
    /// or Assistant message can authorize a portal request.
    static func directoryTerms(_ draft: String) -> String? {
        let text = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let prefix = ["get public ", "search public catalogs for ", "find public "]
                .first(where: { text.lowercased().hasPrefix($0) }) else { return nil }
        if PhaseRouter.prefersCatalogAssistant(text) { return nil }
        var topic = String(text.dropFirst(prefix.count)).trimmingCharacters(in: .whitespaces)
        if topic.lowercased().hasSuffix(" here") { topic.removeLast(5) }
        guard !topic.isEmpty, topic.utf8.count <= 160,
              topic.allSatisfy({ $0.isLetter || $0.isNumber || " -_().,'’".contains($0) })
        else { return nil }
        return topic
    }

    @ObservationIgnored var onAddSource: ((String) -> Bool)?

    /// Only the trusted human draft can prefill a host review. Never parse
    /// tool output, quoted service titles, local paths or an Assistant reply.
    static func sourceCandidate(_ draft: String) -> String? {
        let message = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        let lower = message.lowercased()
        if ["add source", "add a source", "choose a file", "connect a folder"].contains(lower) {
            return ""
        }
        let prefixes = ["add source ", "add source: ", "inspect source ", "connect to ", "add data: "]
        let text = prefixes.first(where: { lower.hasPrefix($0) })
            .map { String(message.dropFirst($0.count)).trimmingCharacters(in: .whitespaces) } ?? message
        guard text.lowercased().hasPrefix("https://") || text.lowercased().hasPrefix("http://"),
              !text.contains(where: { $0.isWhitespace }) else { return nil }
        guard text.utf8.count <= 4096, !CatalogFirmsReport.containsKeyPath(text),
              let address = URLComponents(string: text),
              address.host != nil, address.user == nil, address.password == nil, address.fragment == nil,
              (address.queryItems ?? []).allSatisfy({
                  ["service", "request", "version", "acceptversions", "f", "typename", "typenames"].contains($0.name.lowercased())
              }) else { return "" }
        return text
    }
    /// Open in Catalog on the assistant's catalog plan card (#362): the window
    /// shows the catalog with the card's chips and area. `false` when refused.
    @ObservationIgnored var onOpenCatalogPlan: ((CatalogPlanProposal) -> Bool)?
    /// Raw SwiftUI frames, kept while hidden: hiding changes only opacity, so
    /// SwiftUI does not deliver them again on re-show. Hit testing filters by
    /// `isPresented` instead.
    fileprivate(set) var controlBounds: [CGRect] = []
    /// The catalog plan card's frame (#362), for hit testing over the canvas.
    fileprivate(set) var catalogPlanBounds: CGRect = .zero

    func showAndFocus() {
        isPresented = true
        expandedInSmallCanvas = true
        focusRequest &+= 1
    }

    func hide() { isPresented = false; expandedInSmallCanvas = false }

    /// The catalog query of a "Find …"/"Add data …" draft, only while no
    /// assistant question is pending and the window can open the catalog.
    func catalogQuery(_ model: AgentChatModel) -> String? {
        guard model.question == nil, onOpenCatalog != nil else { return nil }
        return CatalogComposerRoute.query(from: model.composer)
    }

    /// Return in the ⌘K composer on a "Find …"/"Add data …" draft: the
    /// catalog opens with the query and the assistant is not invoked. The
    /// draft is cleared only once the catalog opened; a refused switch keeps
    /// it (pending drafts are preserved). `false` when the draft is not a
    /// catalog route and goes to the assistant.
    func submitCatalogRoute(_ model: AgentChatModel) -> Bool {
        // A private Area API link must never enter chat history or a source draft.
        if model.containsPrivateFeedKey { return true }
        if model.question == nil, let onOpenDirectory, let terms = Self.directoryTerms(model.composer) {
            if onOpenDirectory(terms) { model.composer = "" }
            return true
        }
        if model.question == nil, let onAddSource, let url = Self.sourceCandidate(model.composer) {
            if onAddSource(url) { model.composer = "" }
            return true
        }
        guard let query = catalogQuery(model), let open = onOpenCatalog else { return false }
        if open(query) { model.composer = "" }
        return true
    }
}

/// Board01 callout8 / board03 callout4, DB-15. One retained composer and the
/// existing proposal surface above the same Metal canvas; no runtime owner.
@MainActor
struct AgentCanvasOverlay: View {
    let document: MapDocument
    let presentation: AgentComposerPresentation
    @State private var focused = false
    private let suggestions = [
        "Inspect the selected layer",
        "Make the selected layer stand out",
        "Help improve label readability",
    ]

    init(document: MapDocument, presentation: AgentComposerPresentation) {
        self.document = document; self.presentation = presentation
    }

    var body: some View {
        let _ = document.state.refreshGeneration
        let incarnation = document.engine.documentLifecycleControl().incarnationId()
        GeometryReader { geometry in
            let compact = geometry.size.height < 290 && !focused && !presentation.expandedInSmallCanvas
                && document.chatModel.composer.isEmpty && document.chatModel.question == nil
                && !document.chatModel.busy && !document.chatModel.hasInFlightEffect
            let inset: CGFloat = presentation.isPresented ? (compact ? 48 : 94) : 0
            ZStack(alignment: .bottom) {
                AgentProposalOverlay(model: document.proposalModel, bottomInset: inset)
                if document.catalogPlanProposal.hasCard, !document.proposalModel.hasCard {
                    CatalogProposalCard(model: document.catalogPlanProposal) {
                        guard isCurrent(incarnation) else { return }
                        _ = presentation.onOpenCatalogPlan?(document.catalogPlanProposal)
                    }
                    .background(GeometryReader { proxy in
                        Color.clear.preference(key: CatalogPlanCardBounds.self, value: proxy.frame(in: .named("assistantCanvas")))
                    })
                    .padding(12).padding(.bottom, inset)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottomTrailing)
                }
                VStack(spacing: 8) {
                    if presentation.isPresented, let question = document.chatModel.question {
                        CartoFloatingCard(title: "Waiting for you") {
                            // Scroll only when the question does not fit the canvas.
                            ViewThatFits(in: .vertical) {
                                questionOptions(question)
                                ScrollView { questionOptions(question) }
                            }
                        }
                        .frame(maxWidth: 520, maxHeight: max(40, geometry.size.height - 150))
                        .background(boundsReader)
                    }
                    if focused, document.chatModel.composer.isEmpty, !document.chatModel.busy,
                       !document.chatModel.hasInFlightEffect, presentation.isPresented {
                        ScrollView(.horizontal, showsIndicators: false) {
                            HStack {
                                ForEach(suggestions, id: \.self) { suggestion in
                                    Button(suggestion) {
                                        guard presentation.isPresented, isCurrent(incarnation) else { return }
                                        document.chatModel.composer = suggestion
                                    }
                                        .buttonStyle(.bordered).controlSize(.small)
                                        .accessibilityHint("Fill the draft without sending")
                                }
                                if let goToPlace = presentation.onGoToPlace {
                                    Button { goToPlace() } label: { Label("Go to Place…", systemImage: "mappin.and.ellipse") }
                                        .buttonStyle(.bordered).controlSize(.small)
                                        .accessibilityHint("Find a place through Apple Maps; the assistant is not involved")
                                }
                            }
                        }.background(boundsReader)
                    }
                    composer(compact: compact)
                        .opacity(presentation.isPresented && !compact ? 1 : 0)
                        .allowsHitTesting(presentation.isPresented && !compact)
                        .accessibilityHidden(!presentation.isPresented || compact)
                        .frame(height: compact ? 0 : nil)
                        .background { if !compact { boundsReader } }
                    if compact && presentation.isPresented {
                        Button("Ask", systemImage: "sparkles") { presentation.onAsk?() }
                            .buttonStyle(.glass)
                            .help("Ask about this map (⌘K)")
                            .accessibilityLabel("Ask Assistant")
                            .background(boundsReader)
                    }
                }
                .frame(maxWidth: min(600, max(0, geometry.size.width - 24)))
                .padding(12)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom)
            .coordinateSpace(name: "assistantCanvas")
            .onChange(of: focused) { _, editing in
                if !editing { presentation.expandedInSmallCanvas = false }
            }
            .onPreferenceChange(AgentComposerBounds.self) { bounds in
                if presentation.controlBounds != bounds { presentation.controlBounds = bounds }
            }
            .onPreferenceChange(CatalogPlanCardBounds.self) { bounds in
                if presentation.catalogPlanBounds != bounds { presentation.catalogPlanBounds = bounds }
            }
        }
    }

    private func questionOptions(_ question: PendingQuestion) -> some View {
        AgentQuestionOptions(model: document.chatModel, question: question,
            isPresented: { presentation.isPresented })
    }

    private var boundsReader: some View {
        GeometryReader { proxy in
            Color.clear.preference(key: AgentComposerBounds.self,
                value: [proxy.frame(in: .named("assistantCanvas"))])
        }
    }

    private func composer(compact: Bool) -> some View {
        let model = document.chatModel
        let incarnation = document.engine.documentLifecycleControl().incarnationId()
        // A new incarnation mounts a new native field. Retained old delegates
        // still own only their original guarded binding, never a replacement.
        let draft = Binding(get: { model.composer }, set: { value in
            let current = document.engine.documentLifecycleControl()
            guard !current.isClosed(), current.incarnationId() == incarnation else { return }
            model.composer = value
        })
        let activity = AgentActivityPresentation(document: document).detail
        return VStack(alignment: .leading, spacing: 4) {
            if !model.includesSelection, !model.busy, model.canChangeIncludesSelection {
                Button("Attach current selection") { if isCurrent(incarnation) { model.includesSelection = true } }
                    .buttonStyle(.plain).font(.caption)
            }
            CartoComposerField(text: draft, isFocused: $focused, focusRequest: presentation.focusRequest,
                context: contextChip,
                placeholder: model.question == nil ? "Describe a change to your map…" : "Your answer…",
                isBusy: model.busy, canSubmit: model.canSubmitComposer || catalogQuery(model) != nil ||
                    (model.question == nil && presentation.onOpenDirectory != nil &&
                     AgentComposerPresentation.directoryTerms(model.composer) != nil) ||
                    (model.question == nil && presentation.onAddSource != nil &&
                     AgentComposerPresentation.sourceCandidate(model.composer) != nil),
                onSubmit: {
                    guard isCurrent(incarnation) else { return }
                    if presentation.submitCatalogRoute(model) { return }
                    model.submitComposer()
                },
                onRemoveContext: model.canChangeIncludesSelection ? { if isCurrent(incarnation) { model.includesSelection = false } } : nil,
                onStop: model.busy ? { if isCurrent(incarnation), model.canStop { model.stop() } } : nil,
                isInputEnabled: true, isFocusable: presentation.isPresented && !compact,
                isStopEnabled: model.canStop)
            if model.containsPrivateFeedKey {
                Text(CatalogFirmsReport.keyHint).font(.caption).foregroundStyle(.orange)
            }
            Text(activity)
                .font(.caption2).foregroundStyle(.secondary).lineLimit(2)
                .accessibilityLabel("Assistant activity: \(activity)")
        }.id(incarnation)
    }
    private func catalogQuery(_ model: AgentChatModel) -> String? { presentation.catalogQuery(model) }
    private func isCurrent(_ incarnation: String) -> Bool {
        let current = document.engine.documentLifecycleControl()
        return !current.isClosed() && current.incarnationId() == incarnation
    }
    private var contextChip: CartoComposerContext? {
        let model = document.chatModel
        guard model.includesSelection else { return nil }
        let state = document.state
        let count = state.selectedLayerIDs.count
        var parts: [String] = []
        if count == 1, let id = state.selectedLayerIDs.first {
            parts.append(state.layers.first(where: { $0.id == id })?.name ?? "Selected layer unavailable")
        } else if count > 1 { parts.append("\(count) layers") }
        if !state.selectedFeatureIDs.isEmpty {
            let count = state.selectedFeatureIDs.count
            parts.append(count == 1 ? "1 feature" : "\(count) features")
        }
        if state.selectedLabel != nil { parts.append("1 label") }
        switch state.selectedArtIDs.count {
        case 0: break
        case 1: parts.append("1 page item")
        case let n: parts.append("\(n) page items")
        }
        return parts.isEmpty ? nil : CartoComposerContext(title: String(parts.joined(separator: " · ").prefix(160)), systemImage: "paperclip")
    }
}

/// Every option remains a distinct actual Button. Opening either surface never
/// answers it; only that button or the explicit shared Answer submission does.
@MainActor
struct AgentQuestionOptions: View {
    let model: AgentChatModel
    let question: PendingQuestion
    private let generation: UUID
    private let isPresented: () -> Bool
    init(model: AgentChatModel, question: PendingQuestion, isPresented: @escaping () -> Bool = { true }) {
        self.model = model; self.question = question
        self.generation = model.questionGeneration; self.isPresented = isPresented
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(question.question).font(.callout).bold().fixedSize(horizontal: false, vertical: true)
            ForEach(Array(question.options.enumerated()), id: \.offset) { _, option in
                Button(option) { choose(option) }
                    .disabled(model.stopping || model.question != question)
                    .accessibilityLabel(option)
            }
            Text("Or type an answer below.").font(.caption).foregroundStyle(.secondary)
        }.accessibilityElement(children: .contain)
    }
    /// A retained button from a hidden surface or an earlier question never answers.
    func choose(_ option: String) {
        guard isPresented(), model.questionGeneration == generation, model.question == question,
              question.options.contains(option) else { return }
        model.answer(option)
    }
}

@MainActor
final class AgentCanvasOverlayHostingView: NSHostingView<AgentCanvasOverlay> {
    var beforeFocusMove: (() -> Void)?
    /// `point` is in the superview's coordinates (the unflipped Metal canvas);
    /// the SwiftUI frames have a top-left origin in this flipped hosting view.
    override func hitTest(_ point: NSPoint) -> NSView? {
        let model = rootView.document.proposalModel
        let local = superview.map { convert(point, from: $0) } ?? point
        let composer = rootView.presentation.isPresented && rootView.presentation.controlBounds.contains { $0.contains(local) }
        let plan = rootView.document.catalogPlanProposal
        let planCard = plan.hasCard && !model.hasCard && rootView.presentation.catalogPlanBounds.contains(local)
        guard composer || planCard || model.hasComparison || (model.hasCard && model.interactionBounds.contains(local)) else { return nil }
        let hit = super.hitTest(point)
        if composer, NSApp.currentEvent?.type == .leftMouseDown,
           NSApp.currentEvent?.window === window,
           ((window?.firstResponder as? NSView).map({ !$0.isDescendant(of: self) }) ?? true) {
            beforeFocusMove?()
        }
        return hit
    }
}

/// The visible card's content frame; zero when no card is shown.
private struct CatalogPlanCardBounds: PreferenceKey {
    static let defaultValue = CGRect.zero
    static func reduce(value: inout CGRect, nextValue: () -> CGRect) {
        let next = nextValue(); if next != .zero { value = next }
    }
}

private struct AgentComposerBounds: PreferenceKey {
    static let defaultValue: [CGRect] = []
    static func reduce(value: inout [CGRect], nextValue: () -> [CGRect]) { value.append(contentsOf: nextValue()) }
}
