// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI
import UniformTypeIdentifiers

struct LayoutSymbolDrag: Codable, Transferable {
    let id: String
    let incarnation: String
    let revision: UInt64

    static var transferRepresentation: some TransferRepresentation {
        CodableRepresentation(contentType: UTType(exportedAs: "com.bettercartography.layout-symbol"))
    }
}

struct LayoutLibrarySnapshot: Decodable {
    struct Entry: Decodable, Identifiable {
        let id: String
        let name: String
        let version: UInt64
        let users: [String]
        let pages: [String]
        let usedBy: [String]
        var inUse: Bool { !users.isEmpty || !usedBy.isEmpty }
    }

    let revision: UInt64
    let incarnation: String
    let symbols: [Entry]
    let graphicStyles: [Entry]

    func drag(_ entry: Entry) -> LayoutSymbolDrag {
        LayoutSymbolDrag(id: entry.id, incarnation: incarnation, revision: revision)
    }
}

struct LayoutLibraryReview: Decodable {
    let title: String
    let affectedPages: [String]
}

extension MapWindowController {
    @IBAction func showSymbols(_ sender: Any?) {
        showLayout()
        guard isLayoutVisible, let layoutWorkspace else { return }
        presentLayoutInspector()
        layoutWorkspace.model.openLayoutLibrary(symbols: true)
    }
}

extension LayoutWorkspaceModel {
    func artworkLibrary() -> LayoutLibrarySnapshot? {
        _ = document.state.refreshGeneration
        do {
            let json = try document.engine.artLibraryList()
            let decoder = JSONDecoder()
            decoder.keyDecodingStrategy = .convertFromSnakeCase
            return try decoder.decode(LayoutLibrarySnapshot.self, from: Data(json.utf8))
        } catch { return nil }
    }

    func previewLibraryEdit(_ edit: [String: Any], snapshot: LayoutLibrarySnapshot) -> LayoutLibraryReview? {
        do {
            let data = try JSONSerialization.data(withJSONObject: edit)
            let json = try document.engine.artLibraryPreview(incarnation: snapshot.incarnation, revision: snapshot.revision,
                                                            editJson: String(decoding: data, as: UTF8.self))
            let decoder = JSONDecoder()
            decoder.keyDecodingStrategy = .convertFromSnakeCase
            let review = try decoder.decode(LayoutLibraryReview.self, from: Data(json.utf8))
            clearError()
            return review
        } catch { fail(error); return nil }
    }

    /// The edit and revision belong to the same review or drag. A delayed
    /// confirmation cannot change newly opened artwork with a matching ID.
    @discardableResult
    func applyLibraryEdit(_ edit: [String: Any], _ action: String, snapshot: LayoutLibrarySnapshot) -> Bool {
        struct Result: Decodable { let selection: [String] }
        guard !document.isLocked, let origin = gestureOrigin(), origin.history.incarnationId() == snapshot.incarnation,
              origin.revision == snapshot.revision else {
            refuse("Unlock the document and review the current library before editing.")
            return false
        }
        guard drag == nil, nodeDrag == nil, shapeDrag == nil, penDraft == nil,
              textDraft == nil, !typographyDraftPending,
              crop == nil, frameContents == nil, frameAnchorEditor == nil else {
            refuse("Finish the current artwork edit first.")
            return false
        }
        var selected: [String] = []
        let changed = document.performScopedEngineEdit(action, expectedHistory: origin.history, onError: fail) { engine, admission in
            let data = try JSONSerialization.data(withJSONObject: edit)
            let json = try engine.artLibraryApply(admission: admission, incarnation: snapshot.incarnation,
                                                  revision: snapshot.revision, editJson: String(decoding: data, as: UTF8.self))
            // A successful command is an undo step even if selection decoding fails.
            selected = (try? JSONDecoder().decode(Result.self, from: Data(json.utf8)))?.selection ?? []
            return true
        }
        if changed {
            clearError()
            if !selected.isEmpty {
                isolatedGroupID = nil
                selectItems(selected)
                focusPageCanvas?()
            }
        }
        return changed
    }

    @discardableResult
    func placeSymbol(_ drag: LayoutSymbolDrag, on page: String, at point: CGPoint) -> Bool {
        guard selectedPage?.id == page, let library = artworkLibrary(),
              library.incarnation == drag.incarnation, library.revision == drag.revision,
              library.symbols.contains(where: { $0.id == drag.id }) else {
            refuse("The library changed. Drag the symbol again.")
            return false
        }
        return applyLibraryEdit(["type": "place", "id": drag.id, "page_id": page, "at_pt": [point.x, point.y]],
                                "Place Symbol", snapshot: library)
    }
}

/// The panel replaces the inspector while open. The canvas and pages stay
/// active for drag placement, choosing a replacement and checking edits.
@MainActor
struct LayoutSymbolLibrary: View {
    @Bindable var model: LayoutWorkspaceModel
    @State private var name = ""
    @State private var editID: String?
    @State private var removing = false
    @State private var fill = Color.indigo
    @State private var proposal: Proposal?

    private struct Proposal {
        let snapshot: LayoutLibrarySnapshot
        let edit: [String: Any]
        let impact: LayoutLibraryReview
    }

    private var selected: [String] { model.selection.items.map(\.id) }
    private var cleanName: String { name.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var fillHex: String {
        let rgb = NSColor(fill).usingColorSpace(.sRGB) ?? .black
        let components = [rgb.redComponent, rgb.greenComponent, rgb.blueComponent]
        return "#" + components.map { String(format: "%02x", Int((min(1, max(0, $0)) * 255).rounded())) }.joined()
    }

    var body: some View {
        Section {
            HStack {
                Text("Symbols & Graphic Styles").font(.headline)
                Spacer()
                Button("Done") { model.showSymbolLibrary = false }
            }
        }
        if let library = model.artworkLibrary() {
            if let proposal {
                review(proposal)
            } else if let id = editID,
                      let entry = (library.symbols + library.graphicStyles).first(where: { $0.id == id }) {
                definition(entry, library, symbol: library.symbols.contains(where: { $0.id == id }))
            } else {
                catalog(library)
            }
        } else {
            Text("The artwork library couldn’t be read.").foregroundStyle(.secondary)
        }
        if let message = model.errorMessage {
            Text(message).foregroundStyle(.red).textSelection(.enabled)
        }
    }

    @ViewBuilder private func catalog(_ library: LayoutLibrarySnapshot) -> some View {
        Section("From Selection") {
            Text("Copy keeps editable artwork. Copy as SVG exports the selection without native links.")
                .font(.caption).foregroundStyle(.secondary)
            Text("Paste offsets artwork by 12 pt. Paste in Place keeps page coordinates.")
                .font(.caption).foregroundStyle(.secondary)
            TextField("Name", text: $name)
            Button("New Symbol") {
                if model.applyLibraryEdit(["type": "new_symbol", "name": cleanName, "art_ids": selected],
                                          "New Symbol", snapshot: library) { name = "" }
            }.disabled(cleanName.isEmpty || selected.isEmpty)
            Button("New Graphic Style") {
                guard let id = selected.first else { return }
                if model.applyLibraryEdit(["type": "new_style", "name": cleanName, "art_id": id],
                                          "New Graphic Style", snapshot: library) { name = "" }
            }.disabled(cleanName.isEmpty || selected.count != 1)
        }
        Section("Symbols") {
            Text("Across documents, matching definitions can be reused. Different definitions with the same name get a numbered name.")
                .font(.caption).foregroundStyle(.secondary)
            if library.symbols.isEmpty { Text("Select artwork and give it a name to make a symbol.").foregroundStyle(.secondary) }
            else { Text("Drag a symbol onto the page or place it at the centre.").foregroundStyle(.secondary) }
            ForEach(library.symbols) { entry in
                VStack(alignment: .leading) {
                    Label(entry.name, systemImage: "square.stack.3d.up").draggable(library.drag(entry))
                    Text("Definition \(entry.version) · \(entry.users.count) users · \(entry.pages.count) pages")
                        .font(.caption).foregroundStyle(.secondary)
                    HStack {
                        Button("Place") {
                            if let page = model.selectedPage {
                                model.placeSymbol(library.drag(entry), on: page.id, at: CGPoint(x: page.width / 2, y: page.height / 2))
                            }
                        }
                        editButton(entry)
                    }
                }
            }
        }
        Section("Graphic Styles") {
            Text("\(selected.count) selected · Link follows future definition edits. Apply Copy removes the style link. Global swatches stay linked.")
                .font(.caption).foregroundStyle(.secondary)
            ForEach(library.graphicStyles) { entry in
                VStack(alignment: .leading) {
                    Label(entry.name, systemImage: "paintbrush")
                    Text("\(entry.users.count) users · \(entry.pages.count) pages")
                        .font(.caption).foregroundStyle(.secondary)
                    HStack {
                        Button("Link") { applyStyle(entry, library, linked: true) }
                        Button("Apply Copy") { applyStyle(entry, library, linked: false) }
                    }.disabled(selected.isEmpty)
                    editButton(entry)
                }
            }
        }
        if let item = model.selection.items.first, selected.count == 1,
           item.kind == .symbolInstance || item.graphicStyle != nil {
            Section("Selected Artwork") {
                if item.kind == .symbolInstance {
                    Text("Only \(StudioArtworkScope.name(item)) changes. Reset returns it to the symbol definition.")
                        .font(.caption).foregroundStyle(.secondary)
                    ColorPicker("Instance fill", selection: $fill, supportsOpacity: false)
                    HStack {
                        Button("Override Fill") { overrideFill(item.id, library, with: ["fill": fillHex]) }
                        Button("Reset") { overrideFill(item.id, library, with: [:]) }
                    }
                    Menu("Relink Symbol") {
                        ForEach(library.symbols) { symbol in
                            Button(symbol.name) {
                                model.applyLibraryEdit(["type": "relink", "id": symbol.id, "art_id": item.id], "Relink Symbol", snapshot: library)
                            }
                            .disabled(symbol.id == item.symbolID)
                        }
                    }
                }
                Button("Detach") {
                    model.applyLibraryEdit(["type": "detach", "art_id": item.id], "Detach Artwork", snapshot: library)
                }
            }
        }
    }

    private func editButton(_ entry: LayoutLibrarySnapshot.Entry) -> some View {
        Button("Edit Definition…") {
            name = entry.name
            editID = entry.id
        }.accessibilityLabel("Edit definition of \(entry.name)")
    }

    private func applyStyle(_ entry: LayoutLibrarySnapshot.Entry, _ library: LayoutLibrarySnapshot, linked: Bool) {
        model.applyLibraryEdit(["type": "apply_style", "id": entry.id, "art_ids": selected, "linked": linked],
                               "Apply Graphic Style", snapshot: library)
    }

    private func overrideFill(_ id: String, _ library: LayoutLibrarySnapshot, with values: [String: String]) {
        model.applyLibraryEdit(["type": "override", "art_id": id, "overrides": values], "Override Symbol", snapshot: library)
    }

    private func propose(_ edit: [String: Any], _ library: LayoutLibrarySnapshot) {
        guard let impact = model.previewLibraryEdit(edit, snapshot: library) else { return }
        proposal = Proposal(snapshot: library, edit: edit, impact: impact)
    }

    @ViewBuilder private func definition(_ entry: LayoutLibrarySnapshot.Entry, _ library: LayoutLibrarySnapshot, symbol: Bool) -> some View {
        Section("Edit Definition") {
            Button("Back to Library") { back() }
            Text(entry.name).font(.headline)
            Text("Version \(entry.version) · \(entry.users.count) users on \(entry.pages.count) pages")
                .foregroundStyle(.secondary)
            if !entry.usedBy.isEmpty { Text("Also used in \(entry.usedBy.count) symbol definitions.") }
            TextField("Name", text: $name)
            HStack {
                Button("Rename") { propose(["type": "rename", "id": entry.id, "name": cleanName], library) }
                Button("Duplicate") { propose(["type": "duplicate", "id": entry.id, "name": cleanName], library) }
            }.disabled(cleanName.isEmpty || cleanName == entry.name)
            if symbol {
                ColorPicker("Definition fill", selection: $fill, supportsOpacity: false)
                Button("Change Fill…") { propose(["type": "set_fill", "id": entry.id, "fill": fillHex], library) }
            }
            Button("Redefine from Selection…") {
                propose(["type": "redefine", "id": entry.id, "art_ids": selected], library)
            }.disabled(symbol ? selected.isEmpty : selected.count != 1)
            Button("Delete Definition…", role: .destructive) {
                if entry.inUse { removing = true }
                else { propose(["type": "remove", "id": entry.id], library) }
            }
        }
        if removing {
            Section("Existing Users") {
                Menu("Replace With") {
                    ForEach((symbol ? library.symbols : library.graphicStyles).filter { $0.id != entry.id }) { other in
                        Button(other.name) { propose(["type": "remove", "id": entry.id, "replacement": other.id], library) }
                    }
                }.disabled((symbol ? library.symbols : library.graphicStyles).count < 2)
                Button("Detach All Users…") { propose(["type": "remove", "id": entry.id, "detach": true], library) }
                Button("Cancel") { removing = false }
            }
        }
    }

    @ViewBuilder private func review(_ pending: Proposal) -> some View {
        Section("Review Changes") {
            Text(pending.impact.title).font(.headline)
            let affected = model.pages.filter { pending.impact.affectedPages.contains($0.id) }
            if affected.isEmpty { Text("Only the library changes.") }
            else { Text("Affected pages").foregroundStyle(.secondary) }
            ForEach(affected) { page in Text(page.name) }
            HStack {
                Button("Apply") {
                    if model.applyLibraryEdit(pending.edit, pending.impact.title, snapshot: pending.snapshot) { back() }
                }
                Button("Cancel") { proposal = nil }
            }
        }
    }

    private func back() {
        proposal = nil
        removing = false
        editID = nil
        name = ""
    }
}
