// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

/// Native v0.2 board 22. Edits are document-wide, independent of proof settings.
@MainActor
struct LayoutSwatches: View {
    @Environment(\.dismiss) private var dismiss
    @State private var model: LayoutColorModel
    @State private var profiles = false
    @State private var removing = false
    @State private var replacingSpot = false
    @State private var replacingSlot = false
    @State private var showingUses = false
    @State private var replacement = ""

    init(layout: LayoutWorkspaceModel) {
        _model = State(initialValue: LayoutColorModel(layout: layout))
    }

    var body: some View {
        VStack(spacing: 12) {
            Picker("Document colors", selection: $profiles) {
                Text("Swatches").tag(false)
                Text("Color Settings").tag(true)
            }
            .labelsHidden().pickerStyle(.segmented).frame(width: 320)
            .disabled(model.changed)
            if profiles { settings }
            else {
                HStack(spacing: 0) {
                    palette.frame(width: 220)
                    Divider()
                    Form { editor; selection }.formStyle(.grouped)
                }
            }
            if let message = model.error {
                Label(message, systemImage: "exclamationmark.triangle").foregroundStyle(.red)
                    .lineLimit(3).help(message)
            }
            HStack {
                if model.changed {
                    Text("Unsaved swatch").foregroundStyle(.secondary)
                    Button("Discard Edit") { model.select(model.current) }
                }
                Spacer()
                Button(model.changed ? "Cancel" : "Done") { dismiss() }.keyboardShortcut(.cancelAction)
            }
        }
        .padding(16)
        .frame(minWidth: 640, idealWidth: 700, minHeight: 335, idealHeight: 575)
        .alert("Replace spot ink with \(model.ink.mode)?", isPresented: $replacingSpot) {
            Button("Replace Spot Ink") { model.save(confirmProcess: true) }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("\(model.name) will use process color in \(model.linked.count) linked slots. This removes its spot separation from those uses.")
        }
        .alert("Replace spot ink on this item?", isPresented: $replacingSlot) {
            Button("Replace Ink") { model.apply(confirmSpot: true) }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("\(model.targetName ?? "Selection") · \(model.slot?.kind.type ?? "paint") changes from \(model.slotInk?.label ?? "spot") to \(model.ink.mode) · \(model.ink.label). The original plate will no longer apply to this slot.")
        }
        .sheet(isPresented: $removing) { deletion }
    }

    private var palette: some View {
        VStack(alignment: .leading, spacing: 8) {
            List(model.swatches) { swatch in
                let ink = LayoutInk(swatch.value)
                Button {
                    model.select(swatch)
                } label: {
                    HStack {
                        chip(ink)
                        VStack(alignment: .leading) {
                            Text(swatch.name).lineLimit(1)
                            Text(ink.mode + (swatch.global ? " · Global" : " · Local"))
                                .font(.caption).foregroundStyle(.secondary)
                        }
                        Spacer()
                        if swatch.id == model.selected { Image(systemName: "checkmark") }
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(model.changed)
            }
            HStack {
                Button("New", systemImage: "plus") { model.select(nil) }
                Button("Delete", systemImage: "minus") { replacement = ""; removing = true }
                    .disabled(model.current == nil)
            }
            .disabled(model.changed)
            Button("New from Selection") { model.fromSelection() }
                .disabled(model.changed || (model.slot?.paint.color == nil && model.stops.isEmpty))
        }
    }

    private func chip(_ ink: LayoutInk) -> some View {
        RoundedRectangle(cornerRadius: 5).fill(ink.chip)
            .overlay(RoundedRectangle(cornerRadius: 5).stroke(.secondary.opacity(0.4)))
            .frame(width: 30, height: 30).help(ink.label)
    }
    private func percent(_ title: String, _ field: Binding<Double>) -> some View {
        HStack {
            TextField(title, value: field, format: .number).multilineTextAlignment(.trailing)
            Text("%").foregroundStyle(.secondary)
        }
    }
    @ViewBuilder private var editor: some View {
        @Bindable var edit = model
        Section(model.current == nil ? "New Swatch" : "Document definition") {
            if let current = model.current {
                let existing = LayoutInk(current.value)
                LabeledContent(current.name, value: existing.mode + " · " + existing.label)
                if !model.linked.isEmpty {
                    let count = model.linked.count
                    Button {
                        showingUses.toggle()
                    } label: {
                        Label(count == 1 ? "1 linked paint slot" : "\(count) linked paint slots",
                              systemImage: showingUses ? "chevron.down" : "chevron.right")
                            .frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityValue(showingUses ? "Expanded" : "Collapsed")
                    if showingUses {
                        ForEach(Array(model.linked.enumerated()), id: \.offset) { _, name in
                            Text(name).font(.callout).textSelection(.enabled)
                        }
                    }
                    Text(model.global ? "Saving updates every linked slot." : "Saving applies the new color to every linked slot, then unlinks them.")
                        .font(.caption).foregroundStyle(.secondary)
                } else {
                    Text("No linked paint slots.").font(.caption).foregroundStyle(.secondary)
                }
            }
            TextField("Name", text: $edit.name)
            Picker("Model", selection: $edit.ink.mode) {
                Text("RGB").tag("RGB")
                Text("CMYK").tag("CMYK")
                Text("Spot").tag("Spot")
            }
            .onChange(of: model.ink.mode) { _, mode in
                if mode == "Spot" { model.global = true }
            }
            if model.ink.mode == "Spot" {
                TextField("Ink name", text: $edit.ink.ink, prompt: Text("Use swatch name"))
                percent("Tint", $edit.ink.tint)
                Picker("Alternate", selection: $edit.ink.alternate) {
                    Text("RGB").tag("RGB")
                    Text("CMYK").tag("CMYK")
                }
            } else { Toggle("Global", isOn: $edit.global) }
            if model.ink.process == "CMYK" {
                percent("Cyan", $edit.ink.c)
                percent("Magenta", $edit.ink.m)
                percent("Yellow", $edit.ink.y)
                percent("Black", $edit.ink.k)
            } else {
                TextField("RGB Hex", text: $edit.ink.hex)
            }
            if let profile = model.ink.profile {
                LabeledContent("Embedded reference", value: profile)
                Button("Use Document Profile") { model.ink.profile = nil }
            }
            HStack {
                if let current = model.current {
                    chip(LayoutInk(current.value))
                    Image(systemName: "arrow.right").foregroundStyle(.secondary)
                }
                chip(model.ink)
                Text("Approximate").font(.caption).foregroundStyle(.secondary)
                Spacer()
                Button(model.current == nil ? "Add Swatch" : "Save Definition") {
                    if model.replacesSpot { replacingSpot = true } else { model.save() }
                }
                    .disabled(!model.changed || model.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        }
    }

    @ViewBuilder private var selection: some View {
        @Bindable var edit = model
        Section("Selected Artwork") {
            if model.styleLinked {
                Text("This object follows a graphic style. Detach it in Symbols before applying local paint.")
            } else if model.artID != nil {
                Label(model.targetName ?? "Selected artwork", systemImage: "cursorarrow.click")
                Text(model.global ? "Apply a linked swatch to this slot." : "Apply an independent copy to this slot.")
                    .font(.caption).foregroundStyle(.secondary)
                if !model.slots.isEmpty {
                    Picker("Paint", selection: $edit.slotID) {
                        ForEach(Array(model.slots.enumerated()), id: \.element.id) { index, slot in
                            Text("\(index + 1) · \(slot.kind.type.capitalized)").tag(slot.id)
                        }
                    }.onChange(of: model.slotID) { _, _ in model.stop = 0 }
                }
                if !model.stops.isEmpty {
                    Picker("Gradient stop", selection: $edit.stop) {
                        ForEach(model.stops.indices, id: \.self) { index in
                            Text("Stop \(index + 1) · \(model.stops[index].color)").tag(index)
                        }
                    }
                    Text("Gradient stops use sRGB colors.").font(.caption)
                }
                if let current = model.slotInk {
                    Text("\(current.mode) · \(current.label) → \(model.ink.mode) · \(model.ink.label)")
                        .font(.caption).textSelection(.enabled)
                }
                Button(model.slot == nil ? "Add Fill" : "Apply Swatch") {
                    if model.replacesSlotSpot { replacingSlot = true } else { model.apply() }
                }
                    .disabled(model.changed || model.current == nil)
            } else { Text("Select a single object in Layout to apply a swatch.").foregroundStyle(.secondary) }
        }
    }

    private var deletion: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Delete \(model.current?.name ?? "swatch")?").font(.headline)
            if !model.linked.isEmpty {
                Text("\(model.ink.mode) · \(model.ink.label)")
                Text("Choose a replacement for \(model.linked.count) linked slots. Local colors unlink the slots.")
                ScrollView {
                    VStack(alignment: .leading) {
                        ForEach(Array(model.linked.enumerated()), id: \.offset) { _, label in
                            Text(label).font(.caption)
                        }
                    }
                }.frame(maxHeight: 86)
                Picker("Replace with", selection: $replacement) {
                    Text("Choose a swatch").tag("")
                    ForEach(model.swatches.filter { $0.id != model.selected }) { swatch in
                        let value = LayoutInk(swatch.value)
                        Text("\(swatch.name) · \(value.mode) · \(value.label) · \(swatch.global ? "Linked" : "Local")").tag(swatch.id)
                    }
                }
            }
            HStack {
                Spacer()
                Button("Cancel") { removing = false }.keyboardShortcut(.cancelAction)
                let changesPlate = model.removalReplacesSpot(with: replacement)
                Button(changesPlate ? "Replace Spot Ink and Delete" : "Delete", role: .destructive) {
                    model.remove(replaceWith: replacement.isEmpty ? nil : replacement, confirmSpot: changesPlate)
                    removing = false
                }.disabled(!model.linked.isEmpty && replacement.isEmpty)
            }
        }.padding(20).frame(width: 440)
    }

    private var settings: some View {
        @Bindable var edit = model
        return Form {
            if let profiles = model.profiles {
                Section("Working Profiles") {
                    LabeledContent("RGB", value: profiles.working_rgb.profile)
                    LabeledContent("CMYK", value: profiles.working_cmyk?.profile ?? "Unassigned")
                    if let cmyk = profiles.working_cmyk, cmyk.state != "ok" {
                        Text("Profile unavailable · \(cmyk.state)").foregroundStyle(.orange)
                    }
                    Picker("Action", selection: $edit.operation) {
                        Text("Assign").tag("assign")
                        Text("Convert").tag("convert")
                    }.pickerStyle(.segmented)
                    Picker("Destination", selection: $edit.target) {
                        Text("Unassigned").tag("none")
                        ForEach(profiles.icc_assets.filter { $0.state == "ok" && $0.color_space == "cmyk" }, id: \.profile) { item in
                            Text(item.description ?? item.profile).tag(item.profile)
                        }
                    }
                    Text(model.operation == "assign" ? "Keep the CMYK numbers and change how they are interpreted." :
                         "Rewrite CMYK numbers to preserve appearance. Colors with their own profiles stay unchanged.")
                    Text("Destinations come from CMYK ICC files in the document.").font(.caption).foregroundStyle(.secondary)
                    Button("Preview Changes") { model.preview() }
                        .disabled(model.operation == "convert" && model.target == "none")
                }
            }
            if let preview = model.review {
                Section("\(preview.values.count) affected · \(preview.skipped.count) skipped") {
                    Button(model.operation == "assign" ? "Assign Profile" : "Convert Colors") { model.applyProfile() }
                    ForEach(preview.values.indices, id: \.self) { index in
                        let row = preview.values[index]
                        LabeledContent(row.name + " · " + row.what,
                                       value: LayoutInk(row.before).label + " → " + LayoutInk(row.after).label)
                    }
                    ForEach(preview.skipped.indices, id: \.self) { index in
                        let row = preview.skipped[index]
                        LabeledContent(row.name, value: row.reason)
                    }
                }
            }
        }.formStyle(.grouped)
    }
}
