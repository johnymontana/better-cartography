// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

@MainActor
struct TerrainLetteringSheet: View {
    let model: LayoutWorkspaceModel
    @Bindable var editor: TerrainLettering
    @State private var pending: Choice?
    @State private var replacement = ""

    private enum Choice: String, Identifiable {
        case discard = "Discard Draft", reset = "Reset Placement", detach = "Detach as Page Text", relink = "Relink"
        var id: String { rawValue }
    }

    private var size: CGSize {
        let host = model.document.windowForSheet?.contentLayoutRect.size ?? CGSize(width: 800, height: 450)
        return CGSize(width: min(1044, max(680, host.width - 60)), height: min(650, max(320, host.height - 54)))
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Label("Label Review", systemImage: "textformat").font(.title2.bold())
                Spacer()
                if editor.loading {
                    ProgressView().controlSize(.small)
                    Text(editor.stopping ? "Stopping…" : "Checking placement…")
                    Button("Stop") { editor.stop() }.disabled(editor.stopping)
                } else if let report = editor.report, !report.labels.isEmpty {
                    Picker("Feature", selection: Binding(get: { editor.selection }, set: {
                        editor.select($0)
                        replacement = ""
                    })) {
                        if editor.selection.isEmpty { Text("Choose a feature…").tag("") }
                        ForEach(report.labels, id: \.selectionID) { item in
                            Text("\(item.key) · \(description(item))").tag(item.selectionID)
                        }
                    }.disabled(editor.changed || !editor.ready).frame(maxWidth: 385)
                }
            }
            Divider()
            if let label = editor.selected {
                HStack(alignment: .top, spacing: 16) {
                    VStack(alignment: .leading, spacing: 8) {
                        TerrainLetteringCanvas(model: model, editor: editor, label: label)
                        legend(label)
                    }
                    Divider()
                    ScrollView {
                        controls(label).padding(3)
                    }.frame(width: size.width < 820 ? 252 : 290)
                }
            } else if editor.loading || editor.error != nil {
                Spacer()
            } else {
                ContentUnavailableView("No label selected", systemImage: "text.badge.plus",
                    description: Text("Choose a feature above. To add ground markers or areas, open 3D Scenes → Scene Layers."))
            }
            if let error = editor.error {
                Label(error, systemImage: "exclamationmark.triangle")
                    .font(.callout).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            }
            Divider()
            footer
        }
        .padding(18).frame(width: size.width, height: size.height)
        .interactiveDismissDisabled(editor.changed || editor.drag != nil)
        .onChange(of: model.document.state.refreshGeneration) { _, _ in editor.validate(in: model) }
        .onChange(of: model.document.state.selectedArtIDs) { _, _ in editor.validate(in: model) }
        .onChange(of: model.selectedPage?.id) { _, _ in editor.validate(in: model) }
        .onDisappear { editor.stop() }
        .alert(item: $pending) { choice in confirmation(choice) }
    }

    private func description(_ item: TerrainLabelReview) -> String {
        if item.suppressed { return "Suppressed" }
        if item.visibility != .clear { return item.visibility.title }
        if item.problem != nil { return "Review" }
        if item.id == nil { return "Suggested" }
        if item.leader && !item.approved { return "Review endpoint" }
        return item.pinned ? "Pinned" : "Automatic"
    }

    private func legend(_ item: TerrainLabelReview) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            Label(description(item), systemImage: item.pinned ? "pin.fill" : "textformat")
                .fontWeight(.medium)
            if item.suppressed {
                Text("Hidden on this page. Restore the label to edit it.")
            } else if item.visibility != .clear {
                Text("The target is \(item.visibility.title.lowercased()). Its leader is withheld. Check the camera or relink the label.")
            } else if item.problem != nil {
                Text("Resolve the placement warning before approving the leader.")
            } else if editor.fields.leader && (!item.approved || editor.changed) {
                Text(item.canApprove && !editor.changed
                    ? "The dashed leader shows the proposal. Approve it to attach the leader to this visible point."
                    : "The dashed leader shows the proposal. Pin the text, then review the endpoint.")
            } else {
                Text("Drag the text or the square bend handle. All positions are local to this frame.")
            }
        }.font(.callout).fixedSize(horizontal: false, vertical: true)
    }

    @ViewBuilder private func controls(_ item: TerrainLabelReview) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Label("Anchor · \(item.visibility.title)", systemImage: item.visibility.symbol)
                .font(.headline)
            if let problem = item.problem {
                Text(problem).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
            }
            if let point = LetteringPoint.point(item.approvedAnchorPt) {
                position(item.approved ? "Approved" : "Previously approved", point: point)
            }
            if item.visibility == .clear, !item.approved, let point = LetteringPoint.point(item.anchorPt) {
                position("Proposed", point: point)
            }
            Divider()
            VStack(alignment: .leading, spacing: 10) {
                Text("Wording").font(.headline)
                TextField("Label text", text: $editor.fields.text).accessibilityLabel("Label wording")
                HStack {
                    Text("Priority")
                    Spacer()
                    TextField("Priority", text: $editor.fields.priority)
                        .multilineTextAlignment(.trailing).frame(width: 70)
                        .help("Whole number from −1000 to 1000")
                }
                coordinates("Text", point: $editor.fields.baseline)
                Toggle("Draw a leader", isOn: $editor.fields.leader)
                if editor.fields.leader {
                    Toggle("Add a bend", isOn: Binding(get: { editor.fields.elbow }, set: { editor.enableBend($0) }))
                    if editor.fields.elbow { coordinates("Bend", point: $editor.fields.bend) }
                }
                Text("Points from the frame’s top left. Text X and Y locate the start of its baseline.")
                    .font(.callout).foregroundStyle(.secondary)
                if let problem = editor.fields.problem { Text(problem).font(.callout) }
            }
            .disabled(editor.stale || item.suppressed || editor.drag != nil)
            if editor.stale || item.suppressed {
                Text(editor.fields.text).textSelection(.enabled).accessibilityLabel("Retained wording")
            }
            if item.id != nil {
                Divider()
                management(item).disabled(!editor.canManage)
            }
        }.fixedSize(horizontal: false, vertical: true)
    }

    private func coordinates(_ title: String, point: Binding<LetteringPoint>) -> some View {
        VStack(alignment: .leading, spacing: 5) {
            Text(title + " position (pt)").fontWeight(.medium)
            HStack {
                Text("X")
                TextField("X", text: point.x).accessibilityLabel("\(title) X in points")
                Text("Y")
                TextField("Y", text: point.y).accessibilityLabel("\(title) Y in points")
            }.monospacedDigit()
        }
    }

    private func position(_ name: String, point: CGPoint) -> some View {
        LabeledContent(name, value: "\(LetteringPoint.display(point.x)), \(LetteringPoint.display(point.y)) pt")
            .font(.callout).monospacedDigit()
    }

    private func management(_ label: TerrainLabelReview) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Button("Reset Placement…") { pending = .reset }.disabled(!label.pinned && label.bendPt == nil)
                Button(label.suppressed ? "Restore" : "Suppress") { editor.commit(.suppress, in: model) }
            }
            Button("Detach as Page Text…") { pending = .detach }
                .disabled(label.baselinePt == nil)
            if !editor.replacements.isEmpty {
                Picker("Relink to", selection: $replacement) {
                    Text("Choose a feature…").tag("")
                    ForEach(editor.replacements, id: \.featureId) { item in
                        Text("\(item.key) · \(item.featureId.prefix(8))").tag(item.featureId)
                    }
                }
                Button("Relink…") { pending = .relink }
                    .disabled(!editor.replacements.contains { $0.featureId == replacement })
            } else {
                Text("To relink, add another visible ground feature in Scene Layers.").font(.callout).foregroundStyle(.secondary)
            }
        }.controlSize(.small)
    }

    private var footer: some View {
        HStack {
            Button("Close") {
                if editor.drag != nil { editor.endMove(cancel: true) }
                else if editor.changed { pending = .discard }
                else { model.lettering = nil }
            }.keyboardShortcut(.cancelAction)
            if editor.changed {
                Button("Revert Draft") { editor.revertDraft() }.disabled(editor.drag != nil)
            }
            Spacer()
            if editor.report == nil && !editor.loading && !editor.stale {
                Button("Try Again") { editor.refresh(in: model) }
            }
            if let item = editor.selected {
                Button(item.pinned ? "Update Pin" : "Pin") { editor.commit(.pin, in: model) }
                    .disabled(!editor.canPin).keyboardShortcut(.return, modifiers: .command)
                if item.leader || editor.fields.leader {
                    Button("Approve Leader") { editor.commit(.approve, in: model) }
                        .disabled(!editor.canManage || !item.canApprove)
                        .help("Attach the leader to the reviewed, visible point. Text stays where you placed it.")
                }
            }
        }
    }

    private func confirmation(_ choice: Choice) -> Alert {
        let message: String
        switch choice {
        case .discard: message = "Close without saving the changes to this label?"
        case .reset: message = "Keep the wording and source. Release this pin and the bend so placement can be solved again. Review the new endpoint before using the leader."
        case .detach: message = "Make independent page text at the current baseline. The link, leader and halo will be removed."
        case .relink:
            let target = editor.replacements.first { $0.featureId == replacement }?.key ?? "the selected feature"
            message = "Keep this wording and placement, link to \(target), then review the new endpoint."
        }
        return Alert(title: Text(choice.rawValue + "?"), message: Text(message),
            primaryButton: .default(Text(choice.rawValue)) {
                switch choice {
                case .discard: model.lettering = nil
                case .reset: editor.commit(.reset, in: model)
                case .detach: editor.commit(.detach, in: model)
                case .relink: editor.commit(.relink(replacement), in: model)
                }
            }, secondaryButton: .cancel())
    }
}
