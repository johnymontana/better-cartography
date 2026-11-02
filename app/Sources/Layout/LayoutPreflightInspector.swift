// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

@MainActor
struct LayoutInspectorTabs: View {
    let model: LayoutWorkspaceModel
    @State private var showingPreflight = false
    @State private var tabRefusal: String?

    var body: some View {
        VStack(spacing: 0) {
            Picker("Layout inspector", selection: Binding(get: { showingPreflight }, set: { requested in
                guard !model.document.pendingEdits.hasPendingEdits, model.penDraft == nil else {
                    tabRefusal = "Finish or cancel the current edit before switching inspector tabs."
                    return
                }
                tabRefusal = nil
                showingPreflight = requested
            })) {
                Text("Layout").tag(false)
                Text("Preflight").tag(true)
            }
            .pickerStyle(.segmented).labelsHidden().padding(8)
            if let tabRefusal { Text(tabRefusal).font(.callout).padding(.horizontal, 8) }
            Divider()
            if showingPreflight {
                LayoutPreflightInspector(model: model, review: model.document.printReview)
            } else {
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

    var body: some View {
        let key = review.key(model.document)
        Form {
            Section {
                Picker("Profile", selection: $review.request.profile) {
                    Text("PDF/X-4").tag("pdfx4")
                    Text("Proof").tag("proof")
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
            Text(finding.message).font(.callout).fixedSize(horizontal: false, vertical: true)
            DisclosureGroup("Evidence") { Text(finding.evidence.jsonText).font(.caption.monospaced()).textSelection(.enabled) }
            if finding.target.type != "document" {
                Button("Locate") { model.locatePreflight(finding.target) }
                    .accessibilityLabel("Locate \(finding.code)")
            } else {
                Text("Document settings").font(.caption).foregroundStyle(.secondary)
            }
            ForEach(finding.remedies.indices, id: \.self) { choice in
                Button(finding.remedies[choice].title) {
                    Task { await review.apply(row: row, choice: choice, from: shown, in: model.document) }
                }
                .disabled(review.acting || model.document.isLocked)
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

    /// Reveal in both the page tree and the pasteboard, including an item
    /// below a collapsed group or outside the current zoomed viewport.
    func locatePreflight(_ target: PrintFindingTarget) {
        guard !document.pendingEdits.hasPendingEdits, penDraft == nil else {
            document.printReview.refuseNavigation()
            return
        }
        guard let pageID = target.pageID, pages.contains(where: { $0.id == pageID }) else { return }
        select(pageID)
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
