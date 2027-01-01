// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import Foundation
import Observation
import SwiftUI
import UniformTypeIdentifiers

/// Per-window presentation only. The document's AgentChatModel continues to own
/// the one draft, conversation, decisions and run when this surface is hidden.
@MainActor @Observable
final class AgentComposerPresentation {
    var isPresented = false
    var isPage = false
    var alignLeading = false
    private(set) var profile: LocalProfileStatus?
    @ObservationIgnored private var check = UUID()

    func checkProfile(for model: AgentChatModel) {
        guard isPresented, model.checksProfileBeforeSend else { return }
        let id = UUID()
        check = id
        profile = .checking
        Task { @MainActor [weak self] in
            let status = await LocalProfileStatus.read()
            guard let self, self.isPresented, self.check == id else { return }
            self.profile = status
        }
    }

    // A Catalog command belongs to the map workspace. Inspect the draft
    // only. The callbacks below start review after the user submits.
    private enum CatalogAction {
        case source(String)
        case directory(String)
        case search(String)
    }

    private func catalogAction(_ model: AgentChatModel) -> CatalogAction? {
        guard model.question == nil else { return nil }
        guard !model.containsPrivateFeedKey else { return nil }
        if let terms = Self.directoryTerms(model.composer) { return .directory(terms) }
        if let address = Self.sourceCandidate(model.composer) { return .source(address) }
        guard !isPage, let query = catalogQuery(model) else { return nil }
        return .search(query)
    }

    func needsMapForCatalog(_ model: AgentChatModel) -> Bool {
        isPage && catalogAction(model) != nil
    }

    func canOpenCatalog(_ model: AgentChatModel) -> Bool {
        guard !isPage, let action = catalogAction(model) else { return false }
        switch action {
        case .source: return onAddSource != nil
        case .directory: return onOpenDirectory != nil
        case .search: return onOpenCatalog != nil
        }
    }

    func allowsRequest(_ model: AgentChatModel) -> Bool {
        guard !model.containsPrivateFeedKey else { return false }
        if catalogAction(model) != nil { return canOpenCatalog(model) }
        return !model.checksProfileBeforeSend || !model.requiresInference || profile?.available == true
    }
    var subject: StudioAskSubject?
    @ObservationIgnored var onDismiss: (() -> Void)?
    @ObservationIgnored var onRefresh: (() -> Void)?
    @ObservationIgnored var onInspect: (() -> Void)?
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

    func hide() { isPresented = false; expandedInSmallCanvas = false; check = UUID(); profile = nil }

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
        if model.containsPrivateFeedKey { return true }
        guard !isPage, let action = catalogAction(model) else { return false }
        let accepted: Bool
        switch action {
        case .source(let address): accepted = onAddSource?(address) == true
        case .directory(let terms): accepted = onOpenDirectory?(terms) == true
        case .search(let query): accepted = onOpenCatalog?(query) == true
        }
        if accepted { model.composer = "" }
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
    @State private var showsConversation = false
    private let suggestions = [
        "Inspect the selected layer",
        "Make the selected layer stand out",
        "Help improve label readability",
    ]

    init(document: MapDocument, presentation: AgentComposerPresentation) {
        self.document = document; self.presentation = presentation
    }

    /// A visible comparison owns the canvas. Parking it restores access
    /// to a Catalog plan without discarding either review.
    var showsCatalogPlan: Bool {
        let design = document.proposalModel
        return !presentation.isPage && document.catalogPlanProposal.hasCard
            && !(design.hasCard && design.isCardVisible)
    }

    private func catalogReviews(_ incarnation: String) -> some View {
        VStack(alignment: .trailing, spacing: 8) {
            CatalogProposalCard(model: document.catalogPlanProposal) {
                guard showsCatalogPlan, isCurrent(incarnation) else { return }
                _ = presentation.onOpenCatalogPlan?(document.catalogPlanProposal)
            }
            .background(GeometryReader { proxy in
                Color.clear.preference(key: CatalogPlanCardBounds.self, value: proxy.frame(in: .named("assistantCanvas")))
            })
            if document.proposalModel.hasCard {
                AgentProposalResumeButton(model: document.proposalModel)
                    .fixedSize()
                    .onGeometryChange(for: CGRect.self, of: { $0.frame(in: .named("assistantCanvas")) }) { bounds in
                        document.proposalModel.interactionBounds = bounds
                    }
            }
        }
    }

    var body: some View {
        let _ = document.state.refreshGeneration
        let incarnation = document.engine.documentLifecycleControl().incarnationId()
        GeometryReader { geometry in
            let compact = geometry.size.height < 290 && !focused && !presentation.expandedInSmallCanvas
                && document.chatModel.composer.isEmpty && document.chatModel.question == nil
                && !document.chatModel.busy && !document.chatModel.hasInFlightEffect
            let inset: CGFloat = presentation.isPresented ? (compact ? 48 : 148) : 0
            ZStack(alignment: .bottom) {
                if showsCatalogPlan {
                    catalogReviews(incarnation)
                        .padding(12).padding(.bottom, inset)
                        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottomTrailing)
                } else {
                    AgentProposalOverlay(model: document.proposalModel, bottomInset: inset)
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
                       document.chatModel.rows.isEmpty, !document.proposalModel.hasCard,
                       !document.chatModel.hasInFlightEffect, presentation.isPresented {
                        ScrollView(.horizontal, showsIndicators: false) {
                            HStack {
                                ForEach(presentation.isPage ? ["Inspect this page", "Check the selected artwork"] : suggestions, id: \.self) { suggestion in
                                    Button(suggestion) {
                                        guard presentation.isPresented, isCurrent(incarnation) else { return }
                                        document.chatModel.composer = suggestion
                                    }
                                        .buttonStyle(.bordered).controlSize(.small)
                                        .accessibilityHint("Fill the draft without sending")
                                }
                                if !presentation.isPage, let goToPlace = presentation.onGoToPlace {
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
                .frame(maxWidth: min(presentation.isPage ? 444 : 520, max(0, geometry.size.width - 24)))
                .padding(12)
                .padding(.bottom, presentation.isPage && geometry.size.height > 300 ? 38 : 0)
                .frame(maxWidth: .infinity, maxHeight: .infinity,
                       alignment: presentation.alignLeading ? .bottomLeading : .bottomTrailing)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom)
            .coordinateSpace(name: "assistantCanvas")
            .onReceive(NotificationCenter.default.publisher(for: NSWindow.didBecomeKeyNotification)) { event in
                guard let host = (event.object as? NSWindow)?.windowController as? MapWindowController,
                      host.composerPresentation === presentation else { return }
                presentation.checkProfile(for: document.chatModel)
            }
            .onReceive(NotificationCenter.default.publisher(for: .localProfilesUpdated)) { _ in
                presentation.checkProfile(for: document.chatModel)
            }
            .onChange(of: document.chatModel.busy) { _, busy in
                if !busy { presentation.checkProfile(for: document.chatModel) }
            }
            .onChange(of: presentation.isPresented) { _, visible in
                if visible { presentation.checkProfile(for: document.chatModel) }
                else { showsConversation = false }
            }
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
        let attached = model.includesSelection ? presentation.subject : nil
        let stale = attached?.matches(document) == false
        let proposalConflict = document.proposalModel.requiredTargetsMismatch
        let conflict = proposalConflict || model.targetWarning != nil
        let planDetail = model.displayedWorkflow.map { review in
            if model.hasInFlightEffect { return "Results pending · Check History" }
            if model.pausedWorkflow != nil { return "Saved workflow · Inspect before continuing" }
            return review.checkpoint(at: document.state.revision)
        } ?? model.mapBrief?.nextStep(at: document.state.revision,
                                      selection: model.includesSelection ? document.state.selectedLayerIDs : [])
        let reply = presentation.isPresented && planDetail == nil && model.composer.isEmpty && !conflict && !stale
            ? model.latestAskReply : nil
        let review = model.approval != nil || model.nativeInput != nil
        let canStart = model.question != nil || (!stale && !conflict && presentation.allowsRequest(model))
        return VStack(alignment: .leading, spacing: 4) {
            if presentation.isPresented {
                HStack(spacing: 8) {
                    Text("Ask on Mac").fontWeight(.medium).lineLimit(1)
                    if let attached {
                        Text("Revision " + String(attached.payload.revision)).monospacedDigit()
                            .foregroundStyle(.secondary).lineLimit(1)
                    }
                    Spacer(minLength: 0)
                    Button {
                        guard isCurrent(incarnation) else { return }
                        showsConversation = true
                    } label: {
                        Label(review ? "Review Request" : (planDetail == nil ? "Conversation" : "Review Plan"),
                              systemImage: planDetail == nil || review ? "text.bubble" : "checklist")
                    }
                    .controlSize(.small)
                    .popover(isPresented: $showsConversation) {
                        StudioPlanPanel(model: model, document: document, returnToAsk: {
                            showsConversation = false
                            presentation.showAndFocus()
                        })
                    }
                    Button { if isCurrent(incarnation) { presentation.onDismiss?() } } label: { Image(systemName: "xmark") }
                        .buttonStyle(.plain).accessibilityLabel("Dismiss Ask").help("Keep draft and return to the editor (Esc)")
                }.font(.callout).padding(.horizontal, 10).padding(.vertical, 5)
                    .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 8))
                if let planDetail, !model.busy, !conflict, !document.proposalModel.hasProposal, model.composer.isEmpty {
                    Button {
                        if isCurrent(incarnation) { showsConversation = true }
                    } label: {
                        HStack {
                            Label(planDetail, systemImage: "list.number")
                                .lineLimit(2).multilineTextAlignment(.leading)
                            Spacer()
                            Image(systemName: "chevron.right").foregroundStyle(.secondary)
                        }
                        .font(.callout).padding(8)
                        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 8))
                    }.buttonStyle(.plain).help(planDetail)
                } else if let profile = presentation.profile, !model.busy, !conflict, !stale, !document.proposalModel.hasProposal {
                    HStack(spacing: 8) {
                        LocalProfileSummary(status: profile, compact: true)
                        Spacer(minLength: 0)
                        HStack(spacing: 5) {
                            Button("Models…") {
                                NSApp.sendAction(#selector(AppDelegate.showModels(_:)), to: nil, from: nil)
                            }
                            if !profile.available {
                                Button(presentation.isPage ? "Page Inspector" :
                                        (document.state.selectedLayerIDs.isEmpty ? "Choose Layer" : "Edit Style")) {
                                    guard isCurrent(incarnation) else { return }
                                    presentation.onDismiss?()
                                    presentation.onInspect?()
                                }
                            }
                            Button { presentation.checkProfile(for: model) } label: { Image(systemName: "arrow.clockwise") }
                                .help("Check Again").accessibilityLabel("Check Again")
                        }.controlSize(.small)
                    }
                    .padding(8).background(.regularMaterial, in: RoundedRectangle(cornerRadius: 8))
                }
                if let reply {
                    Text(reply).font(.callout).lineLimit(2).help(reply)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(8).background(.regularMaterial, in: RoundedRectangle(cornerRadius: 8))
                }
            }
            if stale || conflict {
                HStack {
                    Label(model.targetWarning?.message ?? (conflict ? "The proposed targets differ from the request." : "Selection or document changed."),
                          systemImage: "exclamationmark.triangle").fixedSize(horizontal: false, vertical: true)
                    Spacer()
                    if !proposalConflict, !model.busy {
                        Button("Use Current Selection") {
                            guard isCurrent(incarnation), !document.proposalModel.requiredTargetsMismatch else { return }
                            model.acknowledgeTargetWarning()
                            presentation.onRefresh?()
                        }
                    }
                    if proposalConflict {
                        Button("Discard") {
                            guard isCurrent(incarnation), document.proposalModel.requiredTargetsMismatch else { return }
                            Task { await document.proposalModel.discard() }
                        }.disabled(document.proposalModel.isBusy)
                    }
                    Button("Inspect") { if isCurrent(incarnation) { presentation.onInspect?() } }
                }.font(.callout).padding(8).background(.regularMaterial, in: RoundedRectangle(cornerRadius: 8))
            }
            if !model.includesSelection, !model.busy, model.canChangeIncludesSelection {
                Button("Attach current selection") { if isCurrent(incarnation) { model.includesSelection = true; presentation.onRefresh?() } }
                    .buttonStyle(.plain).font(.caption)
            }
            CartoComposerField(text: draft, isFocused: $focused, focusRequest: presentation.focusRequest,
                context: contextChip,
                placeholder: model.question == nil ? (presentation.isPage ? "Ask about this page…" : "Ask about this map…") : "Your answer…",
                isBusy: model.busy, canSubmit: model.question?.pageDestination == nil && canStart && (model.canSubmitComposer || presentation.canOpenCatalog(model)),
                onSubmit: {
                    guard presentation.isPresented, isCurrent(incarnation) else { return }
                    if model.question != nil { model.submitComposer(); return }
                    guard !document.proposalModel.requiredTargetsMismatch, model.targetWarning == nil,
                          attached == (model.includesSelection ? presentation.subject : nil),
                          attached?.matches(document) != false else { return }
                    if !presentation.isPage, presentation.submitCatalogRoute(model) { return }
                    guard presentation.allowsRequest(model) else { return }
                    model.send(subject: attached)
                },
                onRemoveContext: model.canChangeIncludesSelection ? { if isCurrent(incarnation) { model.includesSelection = false } } : nil,
                onStop: model.busy ? { if isCurrent(incarnation), model.canStop { model.stop() } } : nil,
                isInputEnabled: model.question?.pageDestination == nil,
                isFocusable: presentation.isPresented && !compact && model.question?.pageDestination == nil,
                isStopEnabled: model.canStop)
                .frame(maxHeight: 68)
            if model.containsPrivateFeedKey {
                Text(CatalogFirmsReport.keyHint).font(.caption).foregroundStyle(.orange)
            }
            if presentation.needsMapForCatalog(model) {
                Text("Switch to the map to review this Catalog request.").font(.caption).foregroundStyle(.secondary)
            }
            if reply != activity {
                Text(activity)
                    .font(.caption2).foregroundStyle(.secondary).lineLimit(2)
                    .accessibilityLabel("Assistant activity: \(activity)")
            }
        }.id(incarnation)
    }
    private func isCurrent(_ incarnation: String) -> Bool {
        let current = document.engine.documentLifecycleControl()
        return !current.isClosed() && current.incarnationId() == incarnation
    }
    private var contextChip: CartoComposerContext? {
        let model = document.chatModel
        guard model.includesSelection else { return nil }
        guard let subject = presentation.subject else { return nil }
        return CartoComposerContext(title: subject.title, systemImage: subject.payload.activePageID == nil ? "map" : "doc")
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
            if question.pageDestination != nil {
                ScrollView {
                    Text(question.question).font(.callout).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                }.frame(maxHeight: 220)
            } else {
                Text(question.question).font(.callout).bold().fixedSize(horizontal: false, vertical: true)
            }
            ForEach(Array(question.options.enumerated()), id: \.offset) { _, option in
                Button(option) { choose(option) }
                    .disabled(model.stopping || model.question != question)
                    .accessibilityLabel(option)
            }
            if question.pageDestination == nil { Text("Or type an answer below.").font(.caption).foregroundStyle(.secondary) }
        }.accessibilityElement(children: .contain)
    }
    /// A retained button from a hidden surface or an earlier question never answers.
    func choose(_ option: String) {
        guard isPresented(), model.questionGeneration == generation, model.question == question,
              question.options.contains(option) else { return }
        guard let request = question.pageDestination, option != "Cancel" else { model.answer(option); return }
        guard let type = UTType(filenameExtension: request.format) else { model.answer("Cancel"); return }
        let panel = NSSavePanel()
        panel.title = "Choose a page destination"
        panel.prompt = "Choose"
        panel.allowedContentTypes = [type]
        panel.canCreateDirectories = false
        panel.nameFieldStringValue = "Map page." + request.format
        let url = panel.runModal() == .OK ? panel.url : nil
        guard model.questionGeneration == generation, model.question == question else { return }
        model.acceptPageDestination(url, for: request)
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
        let planCard = rootView.showsCatalogPlan && rootView.presentation.catalogPlanBounds.contains(local)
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
