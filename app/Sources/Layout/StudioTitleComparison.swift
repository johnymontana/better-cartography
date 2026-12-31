// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import CartoEngine
import SwiftUI

struct ProofTitleTarget: Equatable {
    let id: String
    let pageID: String
    let owner: String
    let revision: UInt64
    let name: String
    let points: Double

    @MainActor init?(model: LayoutWorkspaceModel, pageID: String?) {
        guard let pageID, model.selectedPage?.id == pageID,
              let item = model.selectedText, item.isSelectable,
              let type = model.typographyTarget(), !type.fromEditor,
              let size = type.record.text.node.kind["font"]?["size_pt"]?.doubleValue else { return nil }
        self.pageID = pageID
        id = item.id
        owner = model.document.engine.documentLifecycleControl().incarnationId()
        revision = type.record.revision
        name = item.name
        points = size
    }
}

enum ProofTitleInk: String, CaseIterable {
    case charcoal = "#303436"
    case lake = "#155B71"
    case pine = "#28513E"
    case clay = "#97472C"

    var sample: Color {
        let rgb = UInt32(rawValue.dropFirst(), radix: 16) ?? 0
        return Color(.sRGB, red: Double(rgb >> 16) / 255,
                     green: Double(rgb >> 8 & 255) / 255, blue: Double(rgb & 255) / 255)
    }

    var name: String {
        switch self {
        case .charcoal: "Charcoal"
        case .lake: "Lake blue"
        case .pine: "Pine"
        case .clay: "Clay"
        }
    }
}

struct ProofTitlePair: Equatable {
    struct Treatment: Equatable {
        var points: Double
        var ink: ProofTitleInk
        func steps(_ id: String) -> JSONValue {
            .array([
                .object(["operation": .string("art.text.set"), "arguments": .object([
                    "art_id": .string(id), "font": .object(["size_pt": .number(points)])])]),
                .object(["operation": .string("art.node.set"), "arguments": .object([
                    "art_id": .string(id), "fill": .string(ink.rawValue)])])
            ])
        }
    }

    var a = Treatment(points: 24, ink: .charcoal)
    var b = Treatment(points: 32, ink: .lake)

    func request(for target: ProofTitleTarget, operation: String) -> JSONValue {
        .object(["operation_id": .string(operation), "title": .string("Compare title treatments"),
                 "rationale": .string("Review two sizes and inks for the selected title."),
                 "base_revision": .integer(Int64(clamping: target.revision)),
                 "steps": a.steps(target.id), "alternative_steps": b.steps(target.id)])
    }
}

extension AgentProposalRecord {
    /// Resolve every proposal path to a member of the exact reviewed sheet.
    /// A same-named heading elsewhere is never a match.
    @MainActor func belongs(to page: LayoutPageSummary, in model: LayoutWorkspaceModel) -> Bool {
        guard isLayout, alternativeSteps != nil || chosenVariant != nil, !allSteps.isEmpty,
              model.selectedPage?.id == page.id, documentID == model.document.engine.documentId() else { return false }
        let ids = Set(model.pageItems.map(\.id))
        return allSteps.allSatisfy { step in
            let parts = step.path.split(separator: "/")
            guard parts.count == 4, parts[0] == "pages" else { return false }
            switch parts[1] {
            case "art": return ids.contains(String(parts[2]))
            case "setup": return String(parts[2]) == page.id
            default: return false
            }
        }
    }
}

struct StudioTreatments: View {
    let model: LayoutWorkspaceModel
    let page: LayoutPageSummary
    @Bindable var session: StudioProofSession
    @State private var pair = ProofTitlePair()
    @State private var original = false
    private func focus(_ record: AgentProposalRecord) -> CGPoint? {
        guard let item = model.pageItems.first(where: { record.targets.contains("art:" + $0.id) }),
              !item.bounds.isNull else { return nil }
        return CGPoint(x: item.bounds.midX, y: item.bounds.midY)
    }
    @State private var dismissedReceipt: String?
    private func showsReceipt(_ candidate: AgentProposalModel) -> Bool {
        guard candidate.hasAppliedCard, let record = candidate.record,
              record.operationID != dismissedReceipt, record.belongs(to: page, in: model) else { return false }
        return record.committedRevision == UInt64(clamping: model.document.state.revision)
    }
    private var manual: AgentProposalModel { model.titlePreview }
    private var assistant: AgentProposalModel { model.document.proposalModel }
    private var proposal: AgentProposalModel {
        if manual.hasProposal || manual.isBusy { return manual }
        if assistant.hasProposal && assistant.comparesVariants { return assistant }
        if showsReceipt(assistant) { return assistant }
        return manual
    }
    private var attached: Bool { proposal.record?.belongs(to: page, in: model) == true }
    private var target: ProofTitleTarget? { ProofTitleTarget(model: model, pageID: page.id) }
    private var available: Bool { attached && proposal.hasComparison }
    private var visibleCandidate: Bool {
        guard available, !original, let record = proposal.record else { return false }
        return session.candidateVisible(record.operationID, proposal.selectedVariant)
    }

    var body: some View {
        // Applying verifies the original inputs against Final pixels on a
        // worker. Avoid asking the session for comparison state while it owns
        // the edit, and keep a second Apply out of the accessibility tree.
        if proposal.applying {
            ProgressView("Checking the selected treatment…")
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            comparisonContent
        }
    }

    private var comparisonContent: some View {
        HStack(spacing: 0) {
            ZStack {
                Color(white: 0.28)
                if available, session.detail, let record = proposal.record {
                    StudioProofDetail(engine: model.document.engine, page: page, record: record, session: session,
                        owner: model.document.engine.documentLifecycleControl().incarnationId(),
                        focus: focus(record),
                        variant: Binding(get: { proposal.selectedVariant }, set: { proposal.selectedVariant = $0 }),
                        original: $original)
                        .id(record.operationID)
                        .id(session.detailVisit)
                } else if available {
                    overview
                } else if proposal.isBusy {
                    VStack(spacing: 12) {
                        ProgressView(proposal.stoppingTitle ? "Stopping preview…" : "Preparing treatments…")
                        if proposal.canStopTitle {
                            Button("Stop Preview") { proposal.stopTitlePreview() }
                                .help("Stop preparing this title comparison without changing the page")
                        }
                    }
                } else if proposal.hasProposal {
                    ContentUnavailableView("Comparison unavailable", systemImage: "doc.on.doc",
                        description: Text(attached ? proposal.message ?? "Check the revision or resume the comparison."
                                                   : "The proposal belongs to a different selection. Return to its page."))
                } else {
                    StudioPagePreview(engine: model.document.engine,
                                      request: model.proofRequest(page: page, camera: .fit, plates: session.plates))
                        .id(model.document.state.refreshGeneration)
                }
            }
            .environment(\.colorScheme, .dark)
            Divider()
            VStack(alignment: .leading, spacing: 10) {
                Label(proposal === assistant ? "Assistant treatments" : "Title treatments",
                      systemImage: "textformat.size").font(.headline)
                if let record = proposal.record, attached, proposal.hasProposal {
                    Text("\(page.name) · Rev. \(record.baseRevision)").foregroundStyle(.secondary)
                }
                Divider()
                ScrollView {
                    VStack(alignment: .leading, spacing: 10) {
                        if proposal.hasProposal {
                            if attached {
                                Text(proposal.record?.title ?? "Compare").fontWeight(.medium)
                                if let title = proposal.manualTitle { Text(title.name) }
                                if available {
                                    choices
                                    Toggle("Linked detail", isOn: $session.detail).toggleStyle(.switch)
                                    if session.detail {
                                        Text("Drag or use arrow keys to pan. Flip between treatments at this position.")
                                            .foregroundStyle(.secondary)
                                    }
                                    if !original {
                                        Divider()
                                        Text("Changes from original").font(.subheadline.weight(.semibold))
                                        ForEach(changes) { change in
                                            Text(change.label).foregroundStyle(.secondary)
                                            Text("\(change.before) → \(change.after)").textSelection(.enabled)
                                        }
                                    }
                                }
                            }
                        } else if showsReceipt(proposal) {
                            Label("Applied \(proposal.record?.chosenVariant ?? "")", systemImage: "checkmark.circle")
                            if let title = proposal.manualTitle {
                                Text(title.name)
                                Text("Return to the editor and choose Undo Apply Title Treatment " + (proposal.record?.chosenVariant ?? "") + ".")
                            } else if let record = proposal.record {
                                Text(record.title)
                                ForEach(changes) { change in Text(change.label) }
                                Text("Return to the editor and choose Undo Assistant: " + record.title + ".")
                            }
                        } else if assistant.hasProposal {
                            Text("Finish or discard the current assistant proposal before comparing another title.")
                        } else if let target {
                            Text(target.name).fontWeight(.medium)
                            Text("Original · \(target.points.formatted()) pt").foregroundStyle(.secondary)
                            treatment("A", $pair.a)
                            treatment("B", $pair.b)
                            if model.document.isLocked {
                                Text("Unlock the document to compare titles.")
                            } else if model.document.hasRegisteredDrafts {
                                Text("Finish the current edit before comparing titles.")
                            } else if pair.a == pair.b {
                                Text("Choose a different size or ink for B.")
                            } else {
                                Text("Only this text object changes. Locked or pinned targets cannot be applied.")
                                    .foregroundStyle(.secondary)
                            }
                        } else {
                            Text("Select one visible, unlocked text object on this page in Layout, then return to compare.")
                        }
                        if let problem = proposal.message {
                            Label(problem, systemImage: "exclamationmark.triangle").foregroundStyle(.secondary)
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .font(.callout)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.trailing, 4)
                }
                Divider()
                actions
            }
            .padding(14).frame(width: 246).background(.bar)
        }
        .onAppear { manual.refreshBinding(); assistant.refreshBinding() }
        .onChange(of: model.document.state.refreshGeneration) { manual.refreshBinding() }
        .onChange(of: proposal.record?.operationID) { original = false }
    }

    private func treatment(_ label: String, _ value: Binding<ProofTitlePair.Treatment>) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Treatment " + label).fontWeight(.medium)
            Stepper(value: value.points, in: 4...288) {
                Text("\(value.wrappedValue.points.formatted()) pt").monospacedDigit()
            }.accessibilityLabel("Treatment \(label) size in points")
            HStack {
                RoundedRectangle(cornerRadius: 3)
                    .fill(value.wrappedValue.ink.sample).frame(width: 14, height: 14)
                    .accessibilityHidden(true)
                Picker("Ink", selection: value.ink) {
                    ForEach(ProofTitleInk.allCases, id: \.self) { ink in Text(ink.name).tag(ink) }
                }.accessibilityLabel("Treatment \(label) ink")
            }
        }.padding(10).background(.quaternary.opacity(0.4), in: RoundedRectangle(cornerRadius: 8))
    }

    private var changes: [AgentProposalDisplayChange] {
        guard let record = proposal.record else { return [] }
        let names = Dictionary(model.pageItems.map { ($0.id, $0.name) }, uniquingKeysWith: { first, _ in first })
        return AgentProposalRecord.differences(in: record.displayedSteps(proposal.selectedVariant), names: names)
    }

    private func caption(_ variant: String) -> String {
        guard variant != "Original", let record = proposal.record, record.targets.count == 1 else { return variant }
        let steps = record.displayedSteps(variant)
        guard steps.count == 2, steps[0].operation == "art.text.set", steps[1].operation == "art.node.set",
              let size = steps[0].arguments?["font"]?["size_pt"]?.doubleValue,
              let ink = steps[1].arguments?["fill"]?.stringValue else { return variant }
        let color = ProofTitleInk(rawValue: ink.uppercased())?.name ?? ink
        return variant + "    " + size.formatted() + " pt · " + color
    }

    private var choices: some View {
        Picker("View", selection: Binding(get: { original ? "Original" : proposal.selectedVariant },
                                           set: { choice in
            original = choice == "Original"
            if !original { proposal.selectedVariant = choice }
        })) {
            Text("Original").tag("Original")
            Text("A").tag("A")
            Text("B").tag("B")
        }.pickerStyle(.segmented).labelsHidden().accessibilityLabel("Review treatment")
    }

    @ViewBuilder private var actions: some View {
        let shown = proposal
        if shown.hasProposal {
            let review = shown.review
            HStack {
                Button("Discard") { Task { await shown.discard() } }
                Spacer()
                if attached && !shown.isCardVisible {
                    Button("Resume") { shown.showCard() }
                } else if attached && !available && shown.manualTitle != nil && !shown.isOutOfDate {
                    Button("Retry Preview") { shown.refreshStatus() }
                } else if attached && original {
                    Button("Keep Original") { Task { await shown.discard() } }
                } else if attached {
                    Button(shown.applyTitle) {
                        Task {
                            guard visibleCandidate, session.pageID == page.id else { return }
                            await shown.apply(review: review)
                        }
                    }.buttonStyle(.borderedProminent).disabled(!visibleCandidate || review == nil)
                }
            }.disabled(shown.isBusy)
        } else if showsReceipt(shown) {
            Button("New Comparison") { dismissedReceipt = shown.record?.operationID }
        } else if let title = target, !assistant.hasProposal {
            Button("Compare Treatments") {
                let treatments = pair
                Task { await manual.compareTitle(title, pair: treatments) }
            }.buttonStyle(.borderedProminent)
                .disabled(shown.isBusy || pair.a == pair.b || model.document.isLocked || model.document.hasRegisteredDrafts)
        }
    }

    private var overview: some View {
        GeometryReader { geometry in
            VStack(spacing: 8) {
                HStack(spacing: 16) {
                    if original {
                        pane("Original", proposal.beforeImage)
                    } else if geometry.size.width > 690 {
                        pane("A", proposal.afterImage)
                        pane("B", proposal.alternativeImage)
                    } else {
                        pane(proposal.selectedVariant, proposal.selectedVariant == "B" ? proposal.alternativeImage : proposal.afterImage)
                    }
                }
                Text("Page overview · Composite RGB · Preview only").font(.caption).foregroundStyle(.secondary)
            }.padding(20)
        }
    }

    private func pane(_ title: String, _ image: NSImage?) -> some View {
        let selected = original || proposal.selectedVariant == title
        return Button {
            if !original { proposal.selectedVariant = title }
        } label: {
            VStack(alignment: .leading, spacing: 8) {
                Label(caption(title), systemImage: selected ? "checkmark.circle.fill" : "circle")
                    .font(.callout.weight(.medium))
                if let image {
                    Image(nsImage: image).resizable().scaledToFit()
                        .overlay { if selected { Rectangle().stroke(.tint, lineWidth: 2) } }
                        .shadow(radius: 6, y: 2)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            }
        }.buttonStyle(.plain).accessibilityLabel("Treatment \(title)")
            .accessibilityAddTraits(selected ? .isSelected : [])
    }
}
