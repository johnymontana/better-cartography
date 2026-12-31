// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

enum LayoutInspectorTab { case layout, preflight, proof }

extension LayoutWorkspaceModel {
    /// A library command can arrive from any tab. Switching the visible
    /// inspector must leave an unfinished field in its original view.
    @discardableResult
    func selectInspectorTab(_ requested: LayoutInspectorTab) -> Bool {
        guard !hasPreflightGesture, finishTextEditing(), preflightCanChangeSelection else {
            inspectorTabRefusal = "Finish or cancel the current edit before switching inspector tabs."
            return false
        }
        inspectorTabRefusal = nil
        inspectorTab = requested
        return true
    }

    func openLayoutLibrary(symbols: Bool) {
        guard selectInspectorTab(.layout) else { return }
        showSymbolLibrary = symbols
        showTypeLibrary = !symbols
    }
}

@MainActor
struct LayoutInspectorTabs: View {
    let model: LayoutWorkspaceModel

    var body: some View {
        VStack(spacing: 0) {
            Picker("Layout inspector", selection: Binding(get: { model.inspectorTab }, set: { requested in
                model.selectInspectorTab(requested)
            })) {
                Text("Layout").tag(LayoutInspectorTab.layout)
                Text("Preflight").tag(LayoutInspectorTab.preflight)
                Text("Proof").tag(LayoutInspectorTab.proof)
            }
            .pickerStyle(.segmented).labelsHidden().padding(8)
            if let tabRefusal = model.inspectorTabRefusal { Text(tabRefusal).font(.callout).padding(.horizontal, 8) }
            Divider()
            switch model.inspectorTab {
            case .proof:
                LayoutProofInspector(proof: model.document.proof)
            case .preflight:
                LayoutPreflightInspector(model: model, review: model.document.printReview)
            case .layout:
                LayoutPageInspector(model: model)
            }
        }
    }
}

@MainActor
struct LayoutPreflightInspector: View {
    let model: LayoutWorkspaceModel
    @Bindable var review: PrintPreflightReview
    @State private var refreshCount = 0
    @State private var documentLocation: PrintFinding?

    var body: some View {
        let key = review.key(model.document)
        Form {
            Section {
                Picker("Profile", selection: $review.request.profile) {
                    Text("PDF/X-4").tag("pdfx4")
                    Text("Proof").tag("proof")
                }
                if review.request.profile == "pdfx4" {
                    TextField("Output intent", text: $review.request.outputIntent, prompt: Text("Document press profile"))
                        .help("Leave empty to use the document’s working CMYK profile, or enter an ICC reference such as asset:press.icc.")
                }
                Picker("Scope", selection: $review.request.pageID) {
                    Text("Entire document").tag(String?.none)
                    ForEach(model.pages) { page in Text(page.name).tag(Optional(page.id)) }
                }
                Button("Run preflight again", systemImage: "arrow.clockwise") { refreshCount += 1 }
            }
            if let error = review.error {
                Section { Label(error, systemImage: "exclamationmark.triangle").foregroundStyle(.red) }
            }
            if let shown = review.result, shown.key == key {
                Section("Findings") {
                    if shown.report.hasTerrain { TerrainPreflightSummary() }
                    HStack {
                        ForEach(["error", "warning", "note"], id: \.self) { severity in
                            let count = shown.report.findings.filter { $0.severity == severity && !shown.report.isAccepted($0) }.count
                            Label("\(count)", systemImage: icon(severity))
                                .foregroundStyle(count == 0 ? Color.secondary : tint(severity))
                                .accessibilityLabel("\(count) \(severity) findings")
                        }
                    }
                    Text("Revision \(shown.report.revision)").font(.caption).foregroundStyle(.secondary)
                }
                Section {
                    if shown.report.findings.isEmpty { Text("No findings for this profile and scope.") }
                    ForEach(shown.report.findings.indices, id: \.self) { row in findingRow(row, shown) }
                }
            } else if review.error == nil {
                Section { ProgressView("Checking the document…").controlSize(.small) }
            }
        }
        .formStyle(.grouped)
        .task(id: Refresh(key: key, count: refreshCount)) { await review.refresh(model.document, for: key) }
        .onChange(of: model.pages.map(\.id)) { _, valid in
            if let page = review.request.pageID, !valid.contains(page) { review.request.pageID = nil }
        }
        .accessibilityLabel("Print preflight")
        .sheet(isPresented: Binding(get: { documentLocation != nil }, set: { if !$0 { documentLocation = nil } })) {
            if let location = documentLocation {
                Form {
                    Section("Document") {
                        LabeledContent("Name", value: model.document.displayName)
                        LabeledContent("Profile", value: review.request.profile == "pdfx4" ? "PDF/X-4" : "Proof")
                        LabeledContent("Requested output intent", value: review.request.outputIntent.isEmpty ? "Document press profile" : review.request.outputIntent)
                        if let current = review.result, current.key == review.key(model.document),
                           let live = current.report.findings.first(where: { $0.target == location.target && $0.code == location.code }) {
                            Text(live.message)
                        } else {
                            Text("This finding has changed. Check the current report.")
                        }
                    }
                }
                .formStyle(.grouped).frame(minWidth: 340, minHeight: 180)
                .toolbar { Button("Done") { documentLocation = nil }.keyboardShortcut(.defaultAction) }
            }
        }
    }

    private struct Refresh: Equatable { let key: PrintPreflightReview.Key; let count: Int }

    @ViewBuilder private func findingRow(_ row: Int, _ shown: PrintPreflightReview.Result) -> some View {
        let finding = shown.report.findings[row]
        let accepted = shown.report.isAccepted(finding)
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Label(finding.code, systemImage: icon(finding.severity))
                    .font(.caption.monospaced().weight(.semibold)).foregroundStyle(tint(finding.severity))
                    .accessibilityLabel("\(finding.code), \(finding.severity)")
                if accepted { Text("Accepted").font(.caption).foregroundStyle(.secondary) }
            }
            if finding.terrain {
                TerrainFindingDetail(finding: finding).font(.callout)
                if let link = finding.terrainLink {
                    Button(link.action.title) {
                        guard shown.key == review.key(model.document), shown.json == review.result?.json else { return }
                        model.followTerrainFinding(finding, revision: shown.report.revision, incarnation: shown.key.incarnation)
                    }
                    .disabled(review.acting || !model.canSwitchSheet)
                }
            } else {
                Text(finding.message).font(.callout).fixedSize(horizontal: false, vertical: true)
            }
            DisclosureGroup("Evidence") { Text(finding.evidence.jsonText).font(.caption.monospaced()).textSelection(.enabled) }
            Button("Locate") {
                guard shown.key == review.key(model.document) else { return }
                if finding.target.type == "document" {
                    guard review.beginNavigation(available: model.preflightCanChangeSelection) else { return }
                    guard finding.target.documentID == model.document.engine.documentId() else { return }
                    model.setSelection([])
                    documentLocation = finding
                } else {
                    model.locatePreflight(finding.target)
                }
            }
            .accessibilityLabel("Locate \(finding.code)")
            ForEach(finding.remedies.indices, id: \.self) { choice in
                if finding.remedies[choice].operationID == "asset.link.list" {
                    Button("Inspect linked sources…") {
                        guard shown.key == review.key(model.document),
                              review.beginNavigation(available: model.preflightCanChangeSelection) else { return }
                        let owner = model.document.windowControllers.compactMap { $0 as? MapWindowController }
                            .first { $0.layoutWorkspace?.model === model }
                        owner?.manageLinkedImages(nil)
                    }
                } else {
                    Button(finding.remedies[choice].title) {
                        Task { await review.apply(row: row, choice: choice, from: shown, in: model.document, canApply: { model.preflightCanChangeSelection }) }
                    }
                    .disabled(review.acting || model.document.isLocked)
                }
            }
            if finding.severity == "warning", !accepted {
                Button("Accept") { Task { await review.accept(row, from: shown, in: model.document) } }
                    .disabled(review.acting)
                    .accessibilityLabel("Accept \(finding.code)")
            }
        }
        .controlSize(.small).padding(.vertical, 3)
    }
    private func icon(_ severity: String) -> String {
        switch severity {
        case "error": "xmark.circle.fill"
        case "warning": "exclamationmark.triangle.fill"
        default: "info.circle"
        }
    }
    private func tint(_ severity: String) -> Color {
        switch severity {
        case "error": .red
        case "warning": .orange
        default: .secondary
        }
    }
}

extension LayoutWorkspaceModel {
    struct PreflightReveal: Equatable {
        let id: String
        let sequence = UUID()
    }

    /// Running canvas gestures have not entered document history yet. Preserve
    /// them until their owner commits or cancels, including when focus changes.
    var hasPreflightGesture: Bool {
        drag != nil || nodeDrag != nil || shapeDrag != nil || penDraft != nil || textPress != nil
            || crop?.gesture != nil || frameContents?.gesture != nil || terrainPlacement != nil || terrainPicker != nil
            || terrainReview != nil || lettering != nil
    }

    var preflightCanChangeSelection: Bool {
        !hasPreflightGesture && textDraft == nil && !document.hasRegisteredDrafts
    }

    /// Reveal in both the page tree and the pasteboard, including an item
    /// below a collapsed group or outside the current zoomed viewport.
    func locatePreflight(_ target: PrintFindingTarget) {
        guard document.printReview.beginNavigation(available: preflightCanChangeSelection) else { return }
        guard let pageID = target.pageID, pages.contains(where: { $0.id == pageID }) else { return }
        select(pageID)
        guard selectedPage?.id == pageID else { return }
        crop = nil
        frameContents = nil
        drag = nil
        guard let artID = target.artID, let item = pageItems.first(where: { $0.id == artID }) else {
            isolatedGroupID = nil
            setSelection([])
            pasteboard = .fit
            preflightReveal = PreflightReveal(id: pageID)
            return
        }
        isolatedGroupID = item.parentID
        var ancestor = item.parentID
        let parents = Dictionary(uniqueKeysWithValues: pageItems.map { ($0.id, $0.parentID) })
        while let id = ancestor {
            expandedItemGroups.insert(id)
            ancestor = parents[id] ?? nil
        }
        setSelection([artID])
        if let geometry = pageGeometry, let page = selectedPage, !item.bounds.isNull {
            let box = geometry.viewRect(item.bounds)
            let scale = min(1, 0.85 * canvasSize.width / max(box.width, 1), 0.85 * canvasSize.height / max(box.height, 1))
            let zoomed = pasteboard.zoomed(to: geometry.scale * scale, at: CGPoint(x: box.midX, y: box.midY), page: page, in: canvasSize)
            let centre = zoomed.geometry(page, in: canvasSize)?.viewRect(item.bounds) ?? box
            pasteboard = zoomed.panned(dx: canvasSize.width / 2 - centre.midX, dy: canvasSize.height / 2 - centre.midY, page: page, in: canvasSize)
        }
        preflightReveal = PreflightReveal(id: artID)
    }
}
