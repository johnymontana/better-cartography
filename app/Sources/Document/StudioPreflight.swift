// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

/// One window's place in the engine's delivery report. Only the cursor
/// survives a change of evidence. The engine owns every warning receipt.
@MainActor @Observable
final class StudioPreflight {
    let review: PagePrintReview
    var choices = PageExportChoices()
    private(set) var index = 0
    private var anchor: (code: String, target: PrintFindingTarget)?
    private(set) var acting = false
    var notice: String?

    init(document: MapDocument) {
        review = PagePrintReview(engine: document.engine)
        review.document = document
        review.selected = review.names.first { $0.name == "Multipage PDF" }?.name ?? review.names.first?.name
    }

    var key: PagePrintKey { review.current(choices) }
    var report: PagePrintReport? {
        guard review.key == key, !review.owner.isClosed(),
              review.engine.revision() == key.documentRevision else { return nil }
        return review.report
    }
    var finding: PrintFinding? {
        guard let rows = report?.preflight.findings, rows.indices.contains(index) else { return nil }
        return rows[index]
    }

    func select(_ row: Int) {
        guard let rows = report?.preflight.findings, rows.indices.contains(row) else { return }
        index = row
        anchor = (rows[row].code, rows[row].target)
        notice = nil
    }

    func refresh(force: Bool = false) async {
        guard !review.owner.isClosed(), force || report == nil else { return }
        let wanted = key
        review.reloadNames()
        await review.read(wanted)
        guard !Task.isCancelled, wanted == key, let rows = report?.preflight.findings else { return }
        notice = nil
        guard !rows.isEmpty else { index = 0; return }
        if let anchor, let same = rows.firstIndex(where: { $0.code == anchor.code && $0.target == anchor.target }) {
            select(same)
        } else {
            let changed = anchor != nil
            select(min(index, rows.count - 1))
            if changed { notice = "The previous finding is no longer listed." }
        }
    }

    func repair(_ choice: Int, row: Int, key wanted: PagePrintKey, in model: LayoutWorkspaceModel) async {
        guard !acting, row == index, wanted == key, model.preflightCanChangeSelection,
              !model.document.isLocked, let finding, finding.remedies.indices.contains(choice),
              finding.remedies[choice].operationID != "asset.link.list" else { return }
        acting = true
        defer { acting = false }
        await review.apply(row, choice, at: wanted)
    }
}

extension LayoutWorkspaceModel {
    var studioPrintWindow: MapWindowController? {
        document.windowControllers.compactMap { $0 as? MapWindowController }
            .first { $0.layoutWorkspace?.model === self }
    }

    func locateForPrint(_ session: StudioProofSession, source: Bool) {
        guard let check = session.check, let finding = check.finding,
              let host = studioPrintWindow, host.studio.review === session else { return }
        let target = finding.target
        guard preflightCanChangeSelection, host.isLayoutAvailable,
              target.documentID == nil || target.documentID == document.engine.documentId(),
              target.pageID.map({ id in pages.contains { $0.id == id } }) ?? (target.type == "document"),
              host.switchStudio(to: .workbench) else {
            check.notice = "Check the page and finish or cancel pending edits before locating this finding."
            return
        }
        host.showLayout()
        guard host.isLayoutVisible else { return }
        returnToPrint = session
        if target.type == "document" {
            setSelection([])
        } else {
            locatePreflight(target)
        }
        if source { host.manageLinkedImages(nil) }
    }
}
struct StudioPrintInspector: View {
    let model: LayoutWorkspaceModel
    @Bindable var session: StudioProofSession

    var body: some View {
        VStack(spacing: 0) {
            Picker("Review", selection: $session.showPreflight) {
                Text("Proof & Inks").tag(false)
                Text("Preflight").tag(true)
            }.labelsHidden().pickerStyle(.segmented)
                .padding(.horizontal, 12).padding(.bottom, 8)
            if session.showPreflight {
                if let check = session.check {
                    StudioPreflightPanel(model: model, session: session, check: check)
                        .id(ObjectIdentifier(check))
                }
            } else {
                LayoutProofInspector(proof: model.document.proof, review: session)
            }
        }
        .onChange(of: session.showPreflight, initial: true) {
            if session.showPreflight, session.check?.review.owner.isClosed() != false {
                session.check = StudioPreflight(document: model.document)
            }
        }
    }
}

private struct StudioPreflightPanel: View {
    let model: LayoutWorkspaceModel
    let session: StudioProofSession
    let check: StudioPreflight

    var body: some View {
        @Bindable var review = check.review
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Picker("Preset", selection: $review.selected) {
                    ForEach(review.names) { Text($0.title).tag(Optional($0.name)) }
                    if review.chosen == nil { Text(review.selected ?? "Custom settings").tag(review.selected) }
                }
                Button { Task { await check.refresh(force: true) } } label: {
                    Label("Recheck", systemImage: "arrow.clockwise").labelStyle(.iconOnly)
                }.disabled(review.loading || check.acting)
            }.padding(.horizontal, 12)
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if let problem = review.error {
                        Label(problem, systemImage: "exclamationmark.triangle").foregroundStyle(.red)
                    }
                    if let report = check.report {
                        summary(report)
                        if let finding = check.finding {
                            findings(report, finding, row: check.index, key: check.key)
                        }
                    } else if review.error == nil {
                        ProgressView("Checking pages…").frame(maxWidth: .infinity)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading).padding(12)
            }
        }
        .task(id: check.key) { await check.refresh() }
    }

    @ViewBuilder private func summary(_ report: PagePrintReport) -> some View {
        let rows = report.preflight.findings
        let errors = rows.filter { $0.severity == "error" }.count
        let warnings = rows.filter { $0.severity == "warning" }.count
        let scope = report.page_ids.map(pageName).joined(separator: ", ")
        VStack(alignment: .leading, spacing: 5) {
            Text("\(report.page_ids.count) pages · Rev. \(report.preflight.revision)").font(.headline)
            Text(scope).foregroundStyle(.secondary).textSelection(.enabled)
            if let profile = report.settings.preset.profile {
                Text("Output intent · " + (profile.reference ?? profile.type.replacingOccurrences(of: "_", with: " ")))
            }
            HStack {
                Label("\(errors) blocking", systemImage: "xmark.octagon")
                Label("\(warnings) warnings", systemImage: "exclamationmark.triangle")
            }.monospacedDigit()
            if let gate = report.gate {
                Text(gate).foregroundStyle(.secondary)
            } else {
                Label("No unresolved blockers or warnings", systemImage: "checkmark.circle")
            }
        }
    }

    private func pageName(_ id: String) -> String {
        model.pages.first { $0.id == id }.map { "\($0.index + 1) · \($0.name)" } ?? "Page unavailable"
    }

    @ViewBuilder private func findings(_ report: PagePrintReport, _ finding: PrintFinding, row: Int, key: PagePrintKey) -> some View {
        let rows = report.preflight.findings
        let error = finding.severity == "error"
        let accepted = report.isAccepted(row)
        let color: Color = error ? .red : (accepted ? .secondary : .orange)
        HStack {
            Button { check.select(row - 1) } label: {
                Label("Previous finding", systemImage: "chevron.left").labelStyle(.iconOnly)
            }.keyboardShortcut("[", modifiers: [.command, .option]).disabled(row == 0)
            Picker("Finding", selection: Binding(get: { row }, set: { check.select($0) })) {
                ForEach(rows.indices, id: \.self) { i in
                    Text("\(i + 1) of \(rows.count) · \(rows[i].code)").tag(i)
                }
            }.labelsHidden()
            Button { check.select(row + 1) } label: {
                Label("Next finding", systemImage: "chevron.right").labelStyle(.iconOnly)
            }.keyboardShortcut("]", modifiers: [.command, .option]).disabled(row + 1 == rows.count)
        }
        if let notice = check.notice { Text(notice).foregroundStyle(.secondary) }
        VStack(alignment: .leading, spacing: 8) {
            Label(accepted ? "Accepted" : finding.severity.capitalized, systemImage: error ? "xmark.octagon" : (accepted ? "checkmark.circle" : "exclamationmark.triangle"))
                .font(.headline)
            Text(finding.target.pageID.map(pageName) ?? model.document.displayName).fontWeight(.medium)
            Text(finding.message).fixedSize(horizontal: false, vertical: true)
            if finding.code == "ATTR-01" {
                let records = finding.evidence["current"]?.arrayValue ?? finding.evidence["credits"]?.arrayValue
                if let credits = records?.compactMap(\.stringValue), !credits.isEmpty {
                    Text("Current source credits").fontWeight(.medium)
                    Text(credits.joined(separator: "\n")).textSelection(.enabled)
                } else if finding.remedies.contains(where: { $0.operationID == "page.attribution.apply" }) {
                    Text("The current source list is empty. Updating clears the stored credits.")
                }
            }
            HStack {
                Button("Locate") { model.locateForPrint(session, source: false) }
                if let id = finding.target.pageID, id != session.pageID {
                    Button("Preview page") { session.choose(id) }
                }
            }
            ForEach(finding.remedies.indices, id: \.self) { i in
                let remedy = finding.remedies[i]
                if remedy.operationID == "asset.link.list" {
                    Button("Inspect linked sources…") { model.locateForPrint(session, source: true) }
                } else {
                    Button(remedy.title) {
                        Task { await check.repair(i, row: row, key: key, in: model) }
                    }.disabled(model.document.isLocked || !model.preflightCanChangeSelection)
                }
            }
            if finding.severity == "warning", !accepted {
                Button("Accept warning") { check.review.accept(row, at: key) }
            }
            DisclosureGroup("Evidence") {
                Text(finding.evidence.jsonText).font(.caption.monospaced()).textSelection(.enabled)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading).padding(10)
        .background(color.opacity(0.09), in: RoundedRectangle(cornerRadius: 8))
        .overlay(RoundedRectangle(cornerRadius: 8).stroke(color.opacity(0.5)))
        .disabled(check.acting)
        .id(row)
    }
}
