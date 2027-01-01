// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

extension MapWindowController {
    @IBAction func showActivity(_ sender: Any?) {
        guard let window, window.attachedSheet == nil, let document = inspector?.document,
              !document.engine.documentLifecycleControl().isClosed(), let content = window.contentView else { return }
        if activityPopover.isShown { activityPopover.performClose(nil); return }
        let view = StudioActivityView(document: document, close: { [weak self] in
            self?.activityPopover.performClose(nil)
        }, open: { [weak self] item in self?.openActivity(item) })
        activityPopover.contentViewController = NSHostingController(rootView: view)
        activityPopover.behavior = .transient
        if let host = activityHost, host.window === window, !host.isHiddenOrHasHiddenAncestor {
            activityPopover.show(relativeTo: host.bounds, of: host, preferredEdge: .minY)
        } else {
            let point = NSRect(x: content.bounds.maxX - 60, y: content.isFlipped ? 2 : content.bounds.maxY - 2,
                               width: 2, height: 2)
            activityPopover.show(relativeTo: point, of: content, preferredEdge: .minY)
        }
    }

    func openActivity(_ job: StudioJob?) {
        guard let document = inspector?.document, !document.engine.documentLifecycleControl().isClosed(),
              window?.attachedSheet == nil else { return }
        activityPopover.performClose(nil)
        guard let job else { showAssistant(nil); return }
        guard document.studioActivity.contains(job) else { return }
        if let review = document.studioActivity.review(for: job.id) {
            guard canChangeStudioPresentation() else { return }
            switch review {
            case .source(let id):
                document.inspectStudioSource(id)
            case .dataset(let inputs):
                showCatalog()
                if isCatalogVisible {
                    catalogWorkspace?.model.review(inputs)
                    presentCatalogInspector()
                }
            case .recipe(let area, let keep):
                showCatalog()
                guard isCatalogVisible, let workspace = catalogWorkspace else { return }
                workspace.model.browse(.suggested)
                workspace.model.chooseArea(area)
                workspace.recipes.keepCompleted = keep
                workspace.recipes.refresh(area: area)
                workspace.recipes.reviewing = true
            }
            return
        }
        if job.offline || job.operation == "catalog.refresh.preview" { showStyle(nil); return }
        if job.catalogJob { showCatalog(); return }
        switch job.kind {
        case .terrain, .terrainRender:
            let target = TerrainWorkspaceRecipe.allCases.first { $0.tools.contains(job.operation ?? "") }
            if target == nil || target == processingWorkspace?.recipe { showProcessing() }
            else { showProcessing(target) }
        case .model: (NSApp.delegate as? AppDelegate)?.showModels(nil)
        case .export: if canExportMapOrPages { exportMap(nil) }
        case .import:
            if job.operation == "terrain.layer.import" { document.importTerrain(nil) }
            else { document.inspectLocalData(nil) }
        }
    }
}

private extension StudioJob {
    var routeTitle: String {
        if offline || operation == "catalog.refresh.preview" { return "Layer Source" }
        if catalogJob { return "Review in Catalog" }
        return switch kind {
        case .terrain, .terrainRender: "Geoprocessing"
        case .model: "Models…"
        case .export: "Export…"
        case .import: operation == "terrain.layer.import" ? "Import Terrain…" : "Inspect Data…"
        }
    }

    var symbol: String {
        if needsReview { return "exclamationmark.triangle" }
        if state == .cancelled { return "stop.circle" }
        if state == .completed { return "checkmark.circle" }
        if network { return "arrow.down.circle" }
        return switch kind {
        case .terrain, .terrainRender: "mountain.2"
        case .model: "cpu"
        case .export: "square.and.arrow.up"
        case .import: "square.and.arrow.down"
        }
    }
}

@MainActor
private struct StudioActivityView: View {
    let document: MapDocument
    let close: () -> Void
    let open: (StudioJob?) -> Void

    var body: some View {
        let jobs = document.studioActivity
        let assistant = AgentActivityPresentation(document: document)
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                Text("Activity").font(.headline).accessibilityAddTraits(.isHeader)
                Spacer()
                Text(document.displayName ?? "Untitled").foregroundStyle(.secondary).lineLimit(1)
                    .truncationMode(.middle)
                Button("Done", action: close).keyboardShortcut(.cancelAction)
            }.padding(14)
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if assistant.kind != .idle {
                        HStack {
                            Label("Assistant", systemImage: "sparkles").fontWeight(.medium)
                            Spacer()
                            Button("Show") { open(nil) }.accessibilityLabel("Show Assistant")
                            if assistant.showsStop {
                                Button("Stop") { if document.chatModel.canStop { document.chatModel.stop() } }
                                    .disabled(!assistant.canStop).accessibilityLabel("Stop Assistant")
                            }
                        }
                        Text(assistant.detail).font(.callout).foregroundStyle(.secondary)
                        Divider()
                    }
                    if jobs.active.isEmpty && assistant.kind == .idle {
                        Label("No jobs running", systemImage: "clock").foregroundStyle(.secondary)
                    }
                    ForEach(jobs.active) { row($0) }
                    if !jobs.recent.isEmpty {
                        Divider()
                        Text("Recent results").font(.subheadline.weight(.semibold)).accessibilityAddTraits(.isHeader)
                        ForEach(jobs.recent) { row($0) }
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(14)
            }
        }
        .controlSize(.small)
        .frame(width: 348, height: 340)
    }

    private func row(_ job: StudioJob) -> some View {
        let activity = document.studioActivity
        let preview = activity.hasPreview(job)
        let transfer = document.catalogJobs.transfers[job.id]
        let action = preview ? "Discard" : "Stop"
        return HStack(alignment: .top, spacing: 10) {
            Image(systemName: job.symbol)
                .foregroundStyle(job.needsReview ? Color.orange : .secondary)
                .frame(width: 18).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 5) {
                Text(job.title).font(.body.weight(.medium)).fixedSize(horizontal: false, vertical: true)
                Text(job.category + " · " + (preview ? "Prepared for review" : job.detail))
                    .font(.callout).foregroundStyle(.secondary).monospacedDigit()
                    .fixedSize(horizontal: false, vertical: true)
                if let transfer {
                    let plan = transfer.plan
                    VStack(alignment: .leading, spacing: 3) {
                        Text("\(plan.layerName) · \(CatalogText.release(plan.release))")
                        Text(CatalogText.bounds(plan.area.bounds))
                        Text("\(plan.destination.destinationHost) · \(CatalogText.credential(plan.credential))")
                        Text("Planned · " + CatalogText.estimate(plan.estimates.downloadBytes, unit: CatalogText.bytes))
                        Text(CatalogText.licence(plan.licence))
                        DisclosureGroup("Submitted Plan") {
                            VStack(alignment: .leading, spacing: 5) {
                                Text(transfer.offer.effects)
                                Text("Provider fees · \(transfer.offer.fees ?? "Unknown")")
                                if let credit = plan.attribution { Text("Credit · \(credit)") }
                                let lines = CatalogPlanForm.lines(plan,
                                    attributionRequired: transfer.offer.attributionRequired,
                                    isRaster: transfer.offer.raster)
                                ForEach(Array(lines.enumerated()), id: \.offset) { _, line in Text(line) }
                            }.frame(maxWidth: .infinity, alignment: .leading)
                        }
                        if let id = transfer.layerID {
                            if document.state.layers.contains(where: { $0.id == id }) {
                                Button("Inspect Added Source") {
                                    guard activity.contains(job) else { return }
                                    close()
                                    document.inspectStudioSource(id)
                                }.buttonStyle(.link)
                            } else {
                                Text("Layer unavailable in this map")
                            }
                        }
                    }.font(.caption).fixedSize(horizontal: false, vertical: true)
                }
                if job.needsReview {
                    ForEach(job.published, id: \.self) { path in
                        Text("Published · " + path).font(.caption).textSelection(.enabled)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    if let directory = job.recoveryDirectory {
                        Text("Recovery files · " + directory).font(.caption).textSelection(.enabled)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                if job.live && !preview, let progress = job.fraction {
                    ProgressView(value: progress).accessibilityLabel(job.title)
                }
                if let failure = activity.stopErrors[job.id] {
                    Text(failure).font(.callout).foregroundStyle(.red)
                }
                if job.canStop || job.needsReview || job.state == .cancelled || transfer != nil {
                    HStack {
                        if job.canStop {
                            Button(action) { activity.stop(job) }
                                .accessibilityLabel(action + " " + job.title)
                        }
                        if case .source(let id) = activity.review(for: job.id),
                           !document.state.layers.contains(where: { $0.id == id }) {
                            Text("Source layer no longer available").font(.caption)
                        } else if job.catalogJob || job.kind == .terrain || (!job.live && job.state != .unknownEffect) {
                            Button(job.routeTitle) { open(job) }.buttonStyle(.link)
                                .accessibilityLabel(job.routeTitle + " for " + job.title)
                        }
                    }
                }
            }
        }.accessibilityElement(children: .contain)
    }
}
