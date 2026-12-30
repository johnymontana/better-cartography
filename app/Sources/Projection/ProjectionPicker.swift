// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI

/// Map › Projection…: search the CRS catalog, pick a suggestion or a
/// favourite, or build a custom projection, with a preview of the data in
/// the highlighted CRS. `ProjectionPickerModel` does the work.
struct ProjectionPicker: View {
    @Bindable var model: ProjectionPickerModel
    var document: MapDocument? = nil
    @State private var showCurrent = false

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text("Display Projection").font(.title2.weight(.semibold))
                Button {
                    showCurrent.toggle()
                } label: {
                    Label(model.currentCrs, systemImage: "info.circle")
                        .lineLimit(1).truncationMode(.middle).frame(maxWidth: 245, alignment: .leading)
                }.buttonStyle(.plain).help("Current map definition")
                .popover(isPresented: $showCurrent) {
                    VStack(alignment: .leading, spacing: 8) {
                        Text("Current display CRS").font(.headline)
                        ScrollView { Text(model.currentCrs).font(.body.monospaced()).textSelection(.enabled) }
                            .frame(maxHeight: 180)
                    }.padding().frame(width: 365)
                }
                Spacer()
                Picker("Mode", selection: $model.tab) {
                    Text("Browse").tag(ProjectionPickerModel.Tab.browse)
                    Text("Custom").tag(ProjectionPickerModel.Tab.custom)
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .fixedSize()
                .accessibilityLabel("Browse the catalog or build a custom projection")
            }
            Text("Changes the map view. Source coordinates and the measurement policy stay unchanged.")
                .foregroundStyle(.secondary)
            Divider()
            HStack(alignment: .top, spacing: 16) {
                Group {
                    switch model.tab {
                    case .browse: ProjectionBrowser(model: model)
                    case .custom: CustomProjectionForm(model: model)
                    }
                }
                .frame(width: 362, height: 358, alignment: .top)
                VStack(alignment: .leading, spacing: 10) {
                    ProjectionPreviewPane(model: model)
                    if let explanation = model.applyExplanation {
                        Text(explanation).foregroundStyle(.secondary).font(.callout)
                    }
                    HStack {
                        Spacer()
                        Button("Cancel", role: .cancel) { model.cancel() }
                            .keyboardShortcut(.cancelAction)
                            .accessibilityLabel("Cancel, keeping the current projection")
                        Button("Apply") { model.apply() }
                            .keyboardShortcut(.defaultAction)
                            .disabled(!model.canApply)
                            .accessibilityLabel("Apply the highlighted projection to the map")
                    }
                }
                .frame(width: 320, height: 358)
            }
        }
        .padding(20)
        .background {
            if let document {
                Color.clear.onReceive(document.publisher(for: \.isLocked, options: [.initial, .new])) { model.locked = $0 }
            }
        }
    }
}

// MARK: - Browse

private struct ProjectionBrowser: View {
    @Bindable var model: ProjectionPickerModel

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            PickerSearchField(
                text: $model.query,
                placeholder: "Search by name, code or area",
                onMove: { model.moveSelection(by: $0) },
                onSubmit: { model.apply() },
                onCancel: { model.cancel() })
                .frame(height: 24)
                .accessibilityLabel("Search projections")
            List(selection: $model.selection) {
                if !model.filtering {
                    Section {
                        if model.loadingSuggestions {
                            ProgressView().controlSize(.small)
                                .accessibilityLabel("Finding projections for the data")
                        }
                        ForEach(model.suggestions) { row in ProjectionRowView(model: model, row: row) }
                    } header: {
                        Text("Suggested")
                            .help("For the data's extent: equal-area or compromise projections for the world, "
                                  + "an azimuthal or conic one centred on a continent, the national grid "
                                  + "or UTM zone for a country or a city, polar stereographic near a pole")
                    }
                    if !model.favourites.crs.isEmpty {
                        Section("Favourites") {
                            ForEach(model.favouriteRows) { row in ProjectionRowView(model: model, row: row) }
                        }
                    }
                    Section("Map presets") {
                        ForEach(model.presetRows) { row in ProjectionRowView(model: model, row: row) }
                    }
                } else {
                    Section("Results") {
                        if model.searching { ProgressView("Searching…").controlSize(.small) }
                        if model.results.isEmpty, !model.searching {
                            Text("No projection matches “\(model.query)”.")
                                .foregroundStyle(.secondary)
                        }
                        ForEach(model.results) { row in ProjectionRowView(model: model, row: row) }
                    }
                }
            }
            .listStyle(.inset)
            .accessibilityLabel("Projections")
            .contextMenu(forSelectionType: String.self) { ids in
                if let id = ids.first, let row = model.allRows.first(where: { $0.id == id }) {
                    if model.selection == id && model.canApply {
                        Button("Apply") { model.apply() }
                    } else {
                        Button("Preview") { model.selection = id }
                    }
                    Button(model.isFavourite(row.crs) ? "Remove from Favourites" : "Add to Favourites") {
                        model.toggleFavourite(row)
                    }
                }
            } primaryAction: { ids in
                // Double-click applies only a completed preview.
                guard let id = ids.first else { return }
                model.selection = id
                model.apply()
            }
        }
    }
}

private struct ProjectionRowView: View {
    let model: ProjectionPickerModel
    let row: ProjectionPickerModel.Row

    private var isCurrent: Bool { row.crs.caseInsensitiveCompare(model.currentCrs) == .orderedSame }
    private var isCode: Bool { ProjectionGeometry.isAuthorityCode(row.crs) }

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 6) {
            Image(systemName: "checkmark")
                .opacity(isCurrent ? 1 : 0)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(isCode && row.name != row.crs ? "\(row.name) (\(row.crs))" : row.name)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Text(secondary)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
            }
            Spacer(minLength: 4)
            Button {
                model.toggleFavourite(row)
            } label: {
                Image(systemName: model.isFavourite(row.crs) ? "star.fill" : "star")
                    .foregroundStyle(model.isFavourite(row.crs) ? Color.yellow : Color.secondary)
            }
            .buttonStyle(.borderless)
            .help(model.isFavourite(row.crs) ? "Remove from Favourites" : "Add to Favourites")
            .accessibilityLabel(model.isFavourite(row.crs)
                                ? "Remove \(row.name) from Favourites" : "Add \(row.name) to Favourites")
        }
        .foregroundStyle(row.deprecated ? .secondary : .primary)
        .tag(row.id)
        .accessibilityElement(children: .combine)
        .accessibilityLabel(accessibilityText)
    }

    private var secondary: String {
        var parts: [String] = []
        if !row.detail.isEmpty { parts.append(row.detail) }
        if row.section != .suggested, let area = row.area { parts.append(area) }
        if row.deprecated { parts.append("deprecated") }
        return parts.joined(separator: " · ")
    }

    private var accessibilityText: String {
        var text = "\(row.name), \(row.crs)"
        if isCurrent { text += ", current projection" }
        if row.deprecated { text += ", deprecated" }
        return text
    }
}

/// An `NSSearchField` that keeps ↑/↓ for the list below it, and takes the
/// first responder when the sheet opens.
private struct PickerSearchField: NSViewRepresentable {
    @Binding var text: String
    let placeholder: String
    let onMove: (Int) -> Void
    let onSubmit: () -> Void
    let onCancel: () -> Void

    func makeNSView(context: Context) -> NSSearchField {
        let field = FirstResponderSearchField()
        field.placeholderString = placeholder
        field.delegate = context.coordinator
        field.sendsSearchStringImmediately = true
        field.setAccessibilityLabel("Search projections")
        return field
    }

    func updateNSView(_ field: NSSearchField, context: Context) {
        context.coordinator.parent = self
        if field.stringValue != text { field.stringValue = text }
    }

    func makeCoordinator() -> Coordinator { Coordinator(parent: self) }

    @MainActor
    final class Coordinator: NSObject, NSSearchFieldDelegate {
        var parent: PickerSearchField

        init(parent: PickerSearchField) { self.parent = parent }

        func controlTextDidChange(_ notification: Notification) {
            guard let field = notification.object as? NSSearchField else { return }
            parent.text = field.stringValue
        }

        func control(_ control: NSControl, textView: NSTextView, doCommandBy selector: Selector) -> Bool {
            switch selector {
            case #selector(NSResponder.moveUp(_:)): parent.onMove(-1)
            case #selector(NSResponder.moveDown(_:)): parent.onMove(1)
            case #selector(NSResponder.insertNewline(_:)): parent.onSubmit()
            case #selector(NSResponder.cancelOperation(_:)): parent.onCancel()
            default: return false
            }
            return true
        }
    }
}

private final class FirstResponderSearchField: NSSearchField {
    private var focused = false

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        guard !focused, window != nil else { return }
        focused = true
        DispatchQueue.main.async { [weak self] in
            guard let self, let window = self.window else { return }
            window.makeFirstResponder(self)
        }
    }
}

// MARK: - Custom

private struct CustomProjectionForm: View {
    @Bindable var model: ProjectionPickerModel

    var body: some View {
        Form {
            Section {
                TextField("Code or definition", text: model.customTextBinding,
                          prompt: Text("EPSG:3035, ESRI:54009, +proj=… or WKT"), axis: .vertical)
                    .lineLimit(1...4)
                    .font(.body.monospaced())
                    .accessibilityLabel("Any EPSG or ESRI code, PROJ string or WKT")
            } footer: {
                Text(model.customSource == .text
                     ? "Preview and Apply use this definition. Edit a parameter below to switch."
                     : "Using the parameters below. Enter a definition here to switch.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Section {
                Picker("Projection", selection: $model.customProjection) {
                    ForEach(CustomProjection.allCases) { projection in
                        Text(projection.title).tag(projection)
                    }
                }
                .accessibilityLabel("Custom projection")
                if model.customProjection.usesCentreLatitude {
                    numberField("Centre latitude", \.centreLatitude, unit: "°")
                }
                numberField("Centre longitude", \.centreLongitude, unit: "°")
                if model.customProjection.usesStandardParallels {
                    numberField("Standard parallel 1", \.parallel1, unit: "°")
                    numberField("Standard parallel 2", \.parallel2, unit: "°")
                }
                numberField("False easting", \.falseEasting, unit: "m")
                numberField("False northing", \.falseNorthing, unit: "m")
                LabeledContent("PROJ string") {
                    Text(builtText)
                        .font(.caption.monospaced())
                        .textSelection(.enabled)
                        .foregroundStyle(model.customSource == .parameters ? .primary : .secondary)
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityLabel("PROJ string built from the fields: \(builtText)")
                }
            } footer: {
                Text("Prefilled from the data: centred on it, standard parallels at 1/6 and 5/6 of its latitudes.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        .formStyle(.grouped)
        .scrollContentBackground(.hidden)
    }

    private var builtText: String {
        switch model.builtProjString {
        case let .success(text): text
        case let .failure(error): error.message
        }
    }

    private func numberField(_ title: String, _ keyPath: WritableKeyPath<ProjectionParameters, String>,
                             unit: String) -> some View {
        LabeledContent(title) {
            HStack(spacing: 4) {
                TextField(title, text: model.parameter(keyPath))
                    .labelsHidden()
                    .multilineTextAlignment(.trailing)
                    .monospacedDigit()
                    .frame(width: 110)
                    .accessibilityLabel("\(title) in \(unit == "°" ? "degrees" : "metres")")
                Text(unit).foregroundStyle(.secondary).frame(width: 14, alignment: .leading)
            }
        }
    }
}

// MARK: - Preview

private struct ProjectionPreviewPane: View {
    let model: ProjectionPickerModel

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            ZStack {
                Rectangle().fill(Color(nsColor: .textBackgroundColor))
                switch model.preview {
                case .none:
                    Text("Choose a projection to preview it.")
                        .foregroundStyle(.secondary)
                case .loading:
                    ProgressView().controlSize(.small)
                        .accessibilityLabel("Rendering the preview")
                case let .image(image):
                    Image(nsImage: image)
                        .resizable()
                        .aspectRatio(contentMode: .fit)
                        .accessibilityLabel("Preview of the map in the highlighted projection")
                case let .failed(message):
                    // A selectable Label with an accessibility-label override
                    // recurses through AppKit's attribute bridge on macOS 27.
                    // Keep one ordinary text node with the full spoken error.
                    ScrollView {
                        HStack(alignment: .top, spacing: 8) {
                            Image(systemName: "exclamationmark.triangle")
                                .accessibilityHidden(true)
                            Text(model.needsHiddenTerrain
                                 ? "This preview can’t prepare visible terrain. The current map is unchanged."
                                 : "Preview unavailable: \(message)")
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .padding(10)
                    }
                }
            }
            .frame(width: CGFloat(ProjectionPickerModel.previewSize.width),
                   height: CGFloat(ProjectionPickerModel.previewSize.height))
            .clipShape(RoundedRectangle(cornerRadius: 6))
            .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(.separator))
            ScrollView {
                VStack(alignment: .leading, spacing: 6) {
                    details
                    if let state = model.state { MapTerrainReadiness(state: state) }
                }.frame(maxWidth: .infinity, alignment: .leading).padding(.trailing, 6)
            }
        }
    }

    @ViewBuilder
    private var details: some View {
        switch model.tab {
        case .browse:
            if let row = model.selectedRow {
                VStack(alignment: .leading, spacing: 4) {
                    Text(row.name).font(.callout.weight(.medium))
                    Text(row.crs).font(.caption.monospaced())
                    if row.section == .suggested, !row.detail.isEmpty {
                        Text(row.detail).font(.caption).foregroundStyle(.secondary)
                    }
                    if let area = row.area {
                        Text("Area of use · \(area)").font(.caption)
                    }
                    if let bounds = row.bounds {
                        Text(Self.describe(bounds)).font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                    }
                }
                .textSelection(.enabled)
                .accessibilityElement(children: .combine)
            }
        case .custom:
            if case let .success(crs) = model.candidate {
                Text(crs)
                    .font(.caption.monospaced())
                    .foregroundStyle(.secondary)
                    .textSelection(.enabled)
            }
        }
    }

    static func describe(_ b: GeoBounds) -> String {
        let f = ProjectionParameters.format
        return "W \(f(b.west))°  S \(f(b.south))°  E \(f(b.east))°  N \(f(b.north))°"
    }
}
