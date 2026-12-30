// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

/// Map › Visibility Analysis Settings. Until a calculation is implemented,
/// saving the declared inputs is the only action offered by this sheet.
struct VisibilitySettingsSheet: View {
    let document: MapDocument
    let incarnation: String
    let close: () -> Void
    @State var draft: VisibilitySettingsDraft
    @State private var error: String?
    @State private var locked = false
    @State private var showRecord = false
    @State private var tab = Tab.sightlines
    private enum Tab { case sightlines, grid, methods }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .top) {
                VStack(alignment: .leading, spacing: 4) {
                    Text("Visibility Analysis Settings").font(.title2.weight(.semibold))
                    Text(draft.saved ? "Saved settings · revision \(draft.settings.revision) · format v\(draft.settings.version)" :
                            "Montana Fire Lookout Viewshed Atlas · reference preset")
                        .foregroundStyle(.secondary)
                }
                Spacer()
                if locked { Label("Read only", systemImage: "lock") }
            }
            Picker("Settings section", selection: $tab) {
                Text("Sightlines").tag(Tab.sightlines)
                Text("Analysis grid").tag(Tab.grid)
                Text("Methods & sources").tag(Tab.methods)
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            if tab == .sightlines {
                Form { sightlines }.formStyle(.grouped)
            } else {
                // The grouped macOS form joins adjacent static values into
                // one AX element. Each declared setting needs its own stop.
                ScrollView {
                    VStack(alignment: .leading, spacing: 12) {
                        if tab == .grid {
                            readout("Display CRS", value: document.state.crs)
                            MapTerrainReadiness(state: document.state)
                            Text("Relief is for display. Check the elevation source and analysis grid before calculating sightlines.")
                                .foregroundStyle(.secondary)
                            Divider()
                            grid
                        } else { methods }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(4)
                    .accessibilityElement(children: .contain)
                }
                .scrollIndicators(.visible)
            }
            if let error {
                Label(error, systemImage: "exclamationmark.triangle").foregroundStyle(.red)
                    .textSelection(.enabled)
            }
            Divider()
            Label(draft.calculationAvailable ? "Saving settings does not run a viewshed." :
                    "Viewshed calculation is unavailable. You can review the grid and save the settings.",
                  systemImage: draft.calculationAvailable ? "info.circle" : "exclamationmark.triangle")
                .font(.callout).foregroundStyle(.secondary)
            HStack {
                Spacer()
                Button(locked ? "Done" : "Cancel", action: close).keyboardShortcut(.cancelAction)
                if !locked {
                    Button(draft.saved ? "Apply Changes" : "Add Settings to Map", action: apply)
                        .keyboardShortcut(.defaultAction)
                }
            }
        }
        .padding(18)
        .frame(width: 640, height: min(568, max(418, (document.windowForSheet?.contentLayoutRect.height ?? 516) - 18)))
        .onReceive(document.publisher(for: \.isLocked, options: [.initial, .new])) { locked = $0 }
    }

    private var sightlines: some View {
        Section("Sightline assumptions") {
            TextField("Fallback eye height above ground (m)", text: $draft.observerHeight,
                      prompt: Text("Require documented height"))
            Text("Leave empty to require evidence for every observer.")
                .font(.caption).foregroundStyle(.secondary)
            TextField("Target height above ground (m)", text: $draft.targetHeight)
            TextField("Maximum sight distance (m)", text: $draft.maxDistance)
            TextField("Curvature coefficient", text: $draft.curvature)
            Text("Use 0 for flat Earth or 1 for curvature without refraction.")
                .font(.caption).foregroundStyle(.secondary)
        }.disabled(locked)
    }

    private var grid: some View {
        readoutGroup("Analysis grid and poster") {
            if let code = draft.settings.processingCrs.code {
                readout("Candidate processing CRS", value: "EPSG:\(code)")
            }
            if let definition = draft.settings.processingCrs.definition {
                readout("Processing definition", value: definition)
            }
            Text("Suitability must be checked against the actual elevation and observer sources.")
                .font(.caption).foregroundStyle(.secondary)
            readout("Grid axes", value: draft.settings.axisOrder.replacingOccurrences(of: "_", with: ", "))
            readout("Horizontal / vertical units", value: "\(draft.settings.horizontalUnit) / \(draft.settings.verticalUnit)")
            readout("Vertical datum", value: draft.settings.verticalReference.name ?? "Unknown")
            ForEach(draft.settings.regions, id: \.name) { region in
                readout(region.name, value: "\(VisibilitySettingsDraft.entryText(region.resolutionM)) m")
            }
            readout("Sensitivity distances (m)",
                           value: draft.settings.sensitivityDistancesM.map(VisibilitySettingsDraft.entryText)
                            .joined(separator: ", "))
            readout("Reference poster (mm)", value: draft.settings.posterMm.map(VisibilitySettingsDraft.entryText)
                .joined(separator: " × "))
        }
    }

    @ViewBuilder private var methods: some View {
        let settings = draft.settings
        readoutGroup("Observer cohorts") {
            ForEach(settings.scenarios, id: \.id) { scenario in
                readout(scenario.claim.replacingOccurrences(of: "_", with: " ").capitalized,
                               value: scenario.membership == nil ? "Membership unknown" : "Source snapshot recorded")
            }
            Text("Historical and current operation require documented observation episodes. A standing tower alone does not establish operation.")
                .font(.caption).foregroundStyle(.secondary)
        }
        readoutGroup("Method and planning limits") {
            readout("Planned method",
                           value: settings.method == "gdal_viewshed_generate" ? "GDALViewshedGenerate" : settings.method)
            readout("Executed library version", value: settings.executedLibraryVersion ?? "No execution")
            readout("Pinned elevation sources",
                           value: "\(settings.regions.filter { $0.elevation != nil }.count) of \(settings.regions.count) regions")
            Text("A void in a sightline leaves visibility unknown. Cells outside the viewing range remain a separate class.")
                .font(.caption).foregroundStyle(.secondary)
            readout("Working memory ceiling",
                           value: VisibilitySettingsDraft.byteCount(settings.limits.maxWorkingBytes))
            readout("Staging disk ceiling",
                           value: VisibilitySettingsDraft.byteCount(settings.limits.maxStagingBytes))
            readout("Preview cell spacing", value: "\(settings.limits.previewResolutionFactor)× final grid spacing")
            Text("These are planning limits. Preview cells cannot supply final statistics.")
                .font(.caption).foregroundStyle(.secondary)
        }
        estimates
        DisclosureGroup("Full settings record", isExpanded: $showRecord) {
            if showRecord, let text = try? draft.formattedRecord() {
                Text(verbatim: text).font(.system(.caption, design: .monospaced))
                    .textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
            }
        }
    }

    private var estimates: some View {
        readoutGroup("Estimated resource use") {
            if draft.regionEstimates.allSatisfy({ $0 == nil }) {
                Text("Unknown until the elevation grids have dimensions.")
            } else {
                readout("Distance used for these estimates",
                               value: "\(VisibilitySettingsDraft.entryText(draft.settings.maxDistanceM)) m")
                ForEach(draft.settings.regions.indices, id: \.self) { index in
                    let name = draft.settings.regions[index].name
                    if let estimate = draft.regionEstimates[index] {
                        DisclosureGroup(name) {
                            if estimate.status == .estimated, let final = estimate.finalGrid, let preview = estimate.previewGrid {
                                payload("Final", grid: final)
                                payload("Preview", grid: preview)
                            } else {
                                Text("The payload exceeds the range of the resource estimator.")
                            }
                        }
                    } else {
                        readout(name, value: "Grid dimensions unknown")
                    }
                }
                Text("Estimates cover numeric buffers. Input downloads, library workspace and filesystem overhead need additional space.")
                    .font(.caption).foregroundStyle(.secondary)
            }
        }
    }

    private func payload(_ title: String, grid: VisibilitySettingsDraft.RegionEstimate.Grid) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text("\(title) · \(grid.width) × \(grid.height) cells").font(.subheadline.bold())
            Text("Observer window: \(grid.observerWindow.map { $0.formatted() }.joined(separator: " × ")) cells")
            readout("Working payload", value: VisibilitySettingsDraft.byteCount(grid.workingPayloadBytes))
            if grid.exceedsWorkingLimit { Label("Exceeds working memory ceiling", systemImage: "exclamationmark.triangle") }
            readout("Staging payload", value: VisibilitySettingsDraft.byteCount(grid.stagingPayloadBytes))
            if grid.exceedsStagingLimit { Label("Exceeds staging disk ceiling", systemImage: "exclamationmark.triangle") }
        }
    }

    private func readout(_ title: String, value: String) -> some View {
        VisibilityReadout(title: title, value: value)
            .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func readoutGroup<Content: View>(_ title: String, @ViewBuilder content: () -> Content) -> some View {
        GroupBox {
            VStack(alignment: .leading, spacing: 8, content: content)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(4)
                .accessibilityElement(children: .contain)
        } label: {
            Text(verbatim: title).font(.headline)
        }
    }

    private func apply() {
        error = nil
        document.applyVisibilitySettings(draft, incarnation: incarnation) { error = tableErrorMessage($0) }
        if error == nil { close() }
    }
}

/// Keep the complete setting in the native value. AX clients that flatten a
/// section to one text element still get every region, unit and assumption.
private struct VisibilityReadout: NSViewRepresentable {
    let title: String
    let value: String

    func makeNSView(context: Context) -> NSTextField {
        let field = NSTextField(wrappingLabelWithString: "")
        field.isSelectable = true
        field.refusesFirstResponder = false
        field.setAccessibilityElement(true)
        field.font = .preferredFont(forTextStyle: .body)
        return field
    }

    func updateNSView(_ field: NSTextField, context: Context) {
        let text = "\(title) — \(value)"
        if field.stringValue != text { field.stringValue = text }
    }

    func sizeThatFits(_ proposal: ProposedViewSize, nsView: NSTextField, context: Context) -> CGSize? {
        guard let width = proposal.width, let cell = nsView.cell else { return nil }
        let bounds = NSRect(x: 0, y: 0, width: width, height: .greatestFiniteMagnitude)
        return CGSize(width: width, height: ceil(cell.cellSize(forBounds: bounds).height))
    }
}

extension MapDocument {
    @discardableResult
    func applyVisibilitySettings(_ draft: VisibilitySettingsDraft, incarnation: String,
                                 onError: @escaping (Error) -> Void) -> Bool {
        // Admission, the identity check and installing the receipt all belong
        // to the same edit. A stale sheet must never retarget a replacement.
        performEngineEdit("Set Visibility Assumptions", onError: onError) { engine in
            guard !isLocked else { throw EngineError.Failed(message: "Unlock this document to change its settings.") }
            let current = engine.documentLifecycleControl()
            guard !current.isClosed(), current.incarnationId() == incarnation else {
                throw EngineError.Failed(message: "This document was replaced. Reopen its settings to edit the current map.")
            }
            return try engine.setVisibilitySettings(assumptionsJson: draft.editedJSON(),
                                                    expectedRevision: draft.documentRevision)
        }
    }

    @IBAction func showVisibilitySettings(_ sender: Any?) {
        guard let presenter = windowForSheet?.contentViewController else { return }
        do {
            let incarnation = engine.documentLifecycleControl().incarnationId()
            let draft = try VisibilitySettingsDraft(inspectionJSON: engine.visibilitySettings())
            weak var controller: NSViewController?
            let sheet = NSHostingController(rootView: VisibilitySettingsSheet(
                document: self, incarnation: incarnation, close: { controller?.dismiss(nil) }, draft: draft))
            controller = sheet
            sheet.sizingOptions = .preferredContentSize
            presenter.presentAsSheet(sheet)
        } catch {
            presentError(error)
        }
    }
}
