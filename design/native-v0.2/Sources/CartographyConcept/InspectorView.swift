import AppKit
import SwiftUI

struct InspectorView: View {
    @Bindable var model: ConceptModel

    var body: some View {
        if model.workspace == .catalog {
            PlanInspector(model: model)
        } else if model.workspace == .processing {
            ProcessingInspector(model: model)
        } else if model.workspace == .layout {
            LayoutInspector(model: model)
        } else {
            VStack(spacing: 0) {
                Picker("", selection: $model.inspectorTab) {
                    Text("Style").tag(0)
                    Text("Data").tag(1)
                    Text("History").tag(2)
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .padding(.horizontal, 12)
                .padding(.vertical, 10)

                switch model.inspectorTab {
                case 0: styleTab
                case 1: dataTab
                default: historyTab
                }
            }
        }
    }

    // MARK: Style

    @ViewBuilder private var styleTab: some View {
        if let id = model.selection {
            Form {
                Section {
                    LabeledContent {
                        Text(id.kind).foregroundStyle(.secondary)
                    } label: {
                        Label(id.name, systemImage: id.symbol).font(.headline)
                    }
                    if model.locked.contains(id) {
                        HStack(alignment: .firstTextBaseline) {
                            Image(systemName: "lock.fill").foregroundStyle(.secondary)
                            Text(id.isSource ? "Source data is read-only. Edits apply to map artwork." : "Protected. You can edit it; the assistant asks first.")
                                .font(.callout).foregroundStyle(.secondary)
                            Spacer()
                            if !id.isSource { Button("Allow") { model.toggleLock(id) }.controlSize(.small) }
                        }
                    }
                }
                controls(for: id)
                if !id.isSource {
                    Section {
                        Button {
                            model.focusComposer()
                        } label: {
                            Label("Ask about \(id.name)…", systemImage: "sparkles")
                        }
                        .buttonStyle(.link)
                    }
                }
            }
            .formStyle(.grouped)
        } else {
            ContentUnavailableView("No Selection", systemImage: "cursorarrow.click",
                                   description: Text("Select artwork on the map or in the sidebar."))
        }
    }

    @ViewBuilder private func controls(for id: LayerID) -> some View {
        switch id {
        case .trail:
            if model.isEditingNodes {
                PathInspectorSections(model: model)
            } else {
                Section {
                    Button {
                        model.tool = .direct
                    } label: {
                        Label("Edit Anchors", systemImage: "cursorarrow.and.square.on.square.dashed")
                    }
                    .help("Switch to the anchor tool (A)")
                }
            }
            AppearanceStack(model: model)
            Section("Stroke") {
                ColorPicker("Color", selection: model.binding("Route color", \.trailColor), supportsOpacity: false)
                slider("Width", model.binding("Route width", \.trailWidth), 1...6, format: "%.1f pt")
                slider("Opacity", model.binding("Route opacity", \.trailOpacity), 0.2...1, percent: true)
                Toggle("Dashed", isOn: model.binding("Route dash", \.trailDashed))
                pending
            }
            Section("Casing") {
                Toggle("Casing", isOn: model.binding("Casing", \.trailCasing))
                slider("Side width", model.binding("Casing width", \.casingWidth), 0.5...3, format: "%.1f pt")
                    .disabled(!model.state.trailCasing)
            }
        case .contours:
            Section("Contours") {
                LabeledContent("Interval", value: "50 m")
                slider("Opacity", model.binding("Contour opacity", \.contourOpacity), 0...1, percent: true)
                Toggle("Emphasise index contours", isOn: model.binding("Index contours", \.indexContours))
            }
        case .hillshade:
            Section("Relief") {
                slider("Intensity", model.binding("Relief intensity", \.hillshade), 0...1, percent: true)
                LabeledContent("Light", value: "315° · 45°")
                LabeledContent("Vertical exaggeration", value: "1.0×")
            }
        case .lakes, .rivers:
            Section("Water") {
                ColorPicker("Fill", selection: model.binding("Water color", \.waterColor), supportsOpacity: false)
            }
        case .peakLabels, .waterLabels:
            Section("Type") {
                slider("Size", model.binding("Label size", \.labelSize), 7...16, format: "%.1f pt")
                Toggle("Halo", isOn: model.binding("Label halo", \.labelHalo))
                LabeledContent("Placement", value: "Manual · 4 labels")
            }
        case .overturePlaces:
            Section("Symbols") {
                Picker("Style", selection: model.binding("Symbol style", \.placeSymbols)) {
                    ForEach(SymbolStyle.allCases) { Text($0.name).tag($0) }
                }
                .pickerStyle(.segmented)
                Toggle("Labels", isOn: model.binding("Place labels", \.placeLabels))
            }
            Section("Categories") {
                ForEach(Overture.categories) { c in
                    let count = Overture.places.filter { $0.category == c.id }.count
                    if count > 0 {
                        HStack(spacing: 10) {
                            Image(systemName: c.symbol)
                                .font(.system(size: 10, weight: .bold))
                                .foregroundStyle(.white)
                                .frame(width: 22, height: 22)
                                .background(c.color, in: .circle)
                            Text(c.name)
                            Spacer()
                            Text("\(count)").foregroundStyle(.secondary).monospacedDigit()
                        }
                    }
                }
            }
            provenance(.placesSource)
        case .overtureBuildings:
            Section("Fill") {
                LabeledContent("Color", value: "Warm grey · 90%")
                LabeledContent("Outline", value: "0.3 pt")
            }
            provenance(.buildingsSource)
        case .overtureRoads:
            Section("Classes") {
                LabeledContent("secondary", value: "Cased, 3.4 pt")
                LabeledContent("residential", value: "Cased, 2.4 pt")
                LabeledContent("track · path", value: "Dashed, 0.9 pt")
            }
            provenance(.roadsSource)
        case .placesSource, .buildingsSource, .roadsSource:
            provenance(id)
        case .reliefV2, .slopeClasses, .viewshed, .steepness, .facilityCounts:
            if id == .reliefV2 {
                Section("Relief") {
                    slider("Intensity", model.binding("Relief intensity", \.hillshade), 0...1, percent: true)
                }
            }
            if let (recipe, params) = model.derivedRecipes[id] {
                Section("Lineage") {
                    LabeledContent("Recipe", value: recipe.title)
                    ForEach(recipe.steps(params, placesAvailable: true)) { s in
                        LabeledContent(s.title, value: s.detail)
                    }
                    LabeledContent("Computed", value: "On this Mac · no network")
                    Button("Open Recipe") {
                        model.recipe = recipe
                        model.params = params
                        model.draftedFrom = nil
                        model.workspace = .processing
                    }
                    .controlSize(.small)
                }
            }
        default:
            Section("Properties") {
                LabeledContent("Kind", value: id.kind)
                LabeledContent("Visible", value: model.hidden.contains(id) ? "No" : "Yes")
            }
        }
    }

    @ViewBuilder private func provenance(_ source: LayerID) -> some View {
        let d: Dataset? = switch source {
        case .placesSource: Catalog.dataset("overture.places")
        case .buildingsSource: Catalog.dataset("overture.buildings")
        default: Catalog.dataset("overture.transportation")
        }
        if let d {
            Section("Source") {
                LabeledContent("Provider", value: d.provider)
                LabeledContent("Dataset", value: d.path)
                LabeledContent("Release", value: "\(Overture.release) (pinned)")
                LabeledContent("Requested area", value: "Map extent · 6.4 × 4.8 km")
                LabeledContent("Delivered", value: d.estimate.replacingOccurrences(of: "≈ ", with: "") + " · complete")
                LabeledContent("Retrieved", value: "Today")
                LicenseBadge(dataset: d)
                Text(d.attribution).font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
                HStack {
                    Button("Copy Attribution") {
                        NSPasteboard.general.clearContents()
                        NSPasteboard.general.setString(d.attribution, forType: .string)
                        model.flash("Attribution copied")
                    }
                    Button("Preview Refresh…") { model.refreshSource = source }
                    Button("Show in Catalog") {
                        model.selectedDataset = d.id
                        model.collection = d.collection
                        model.workspace = .catalog
                    }
                }
                .controlSize(.small)
            }
        }
    }

    @ViewBuilder private var pending: some View {
        if let p = model.proposal, p.touches.contains(.trail), !model.isStale {
            HStack(spacing: 6) {
                Image(systemName: "sparkles").foregroundStyle(.tint)
                Text("Proposal pending: \(p.title)").font(.callout)
                Spacer()
                Button("Review") { model.showAfter = true }.controlSize(.small)
            }
        }
    }

    private func slider(_ title: String, _ value: Binding<Double>, _ range: ClosedRange<Double>,
                        format: String = "%.1f", percent: Bool = false) -> some View {
        LabeledContent(title) {
            HStack {
                Slider(value: value, in: range)
                Text(percent ? "\(Int((value.wrappedValue * 100).rounded()))%" : String(format: format, value.wrappedValue))
                    .monospacedDigit()
                    .foregroundStyle(.secondary)
                    .frame(width: 48, alignment: .trailing)
            }
        }
    }

    // MARK: Data

    @ViewBuilder private var dataTab: some View {
        Form {
            switch model.selection {
            case .trail:
                Section("Feature") {
                    LabeledContent("name", value: "Larkspur High Route")
                    LabeledContent("length", value: String(format: "%.2f km", model.state.route.lengthMetres / 1000))
                    LabeledContent("ascent", value: "1 240 m")
                    LabeledContent("surface", value: "alpine_path")
                    LabeledContent("difficulty", value: "T3")
                }
                Section("Lineage") {
                    LabeledContent("Source", value: "trails.gpkg · fid 112")
                    LabeledContent("Artwork", value: "Representation override · \(model.state.route.nodeCount) anchors")
                    LabeledContent("Max deviation", value: "\(Int(model.state.route.deviationMetres.rounded())) m from source")
                    LabeledContent("CRS", value: "WGS 84 / UTM 32N")
                }
            case .overturePlaces:
                Section("\(Overture.places.count) Features") {
                    ForEach(Overture.places) { p in
                        let c = Overture.category(p.category)
                        HStack {
                            Image(systemName: c.symbol).foregroundStyle(c.color).frame(width: 18)
                            VStack(alignment: .leading) {
                                Text(p.name)
                                Text("\(p.category) · \(String(format: "%.2f", p.confidence))").font(.caption).foregroundStyle(.secondary)
                            }
                        }
                    }
                }
            default:
                Section {
                    Text("Select the High Route or an imported layer to see attributes and lineage.")
                        .foregroundStyle(.secondary)
                }
            }
        }
        .formStyle(.grouped)
    }

    // MARK: History

    private var historyTab: some View {
        List {
            ForEach(model.history.reversed()) { e in
                HStack(alignment: .top, spacing: 10) {
                    let (icon, tint): (String, Color) = switch e.actor {
                    case .you: ("person.fill", .secondary)
                    case .assistant: ("sparkles", .accentColor)
                    case .network: ("arrow.down.circle.fill", .orange)
                    case .processing: ("gearshape.2.fill", .purple)
                    case .export: ("square.and.arrow.up.fill", .teal)
                    }
                    Image(systemName: icon)
                        .font(.caption)
                        .frame(width: 22, height: 22)
                        .background(tint.opacity(0.18), in: .circle)
                        .foregroundStyle(tint)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(e.title).font(.callout.weight(.medium))
                        Text(e.detail).font(.caption).foregroundStyle(.secondary).lineLimit(2)
                        Text(e.date, style: .relative).font(.caption2).foregroundStyle(.tertiary)
                    }
                }
                .padding(.vertical, 3)
            }
        }
        .listStyle(.inset)
        .scrollContentBackground(.hidden)
    }
}
