import SwiftUI

extension Reader {
    private func preview(_ index: Int = 0) -> some View {
        JuniperPass(angle: index == 0 ? 0 : 80, zoom: index == 0 ? 1 : 1.8, alternate: index > 0)
            .hueRotation(.degrees(Double(index) * 28))
            .frame(height: 102).clipShape(.rect(cornerRadius: 11))
    }

    func library(regular: Bool) -> some View {
        let state = board == .library ? variant : ""
        return VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text("Library").font(.largeTitle.bold())
                Spacer()
                icon("gearshape", "Settings", .settings)
                icon("plus", "Open file", .open, "new").foregroundStyle(.white)
                    .background(Color.pine, in: Circle())
            }
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    if state == "empty" {
                        row(
                            "folder", "Open a map",
                            "Tap + to choose a published map in Files, or open one from AirDrop.")
                        card {
                            preview()
                            Text("Explore Juniper Pass").font(.headline)
                            action("Open sample", "map", .map)
                        }
                    } else {
                        if state == "importing" {
                            card {
                                row("doc.badge.clock", "Checking Juniper Pass", "Edition 5 · 64% verified")
                                ProgressView(value: 0.64)
                            }
                        } else if state == "storage" {
                            card {
                                row(
                                    "exclamationmark.triangle", "Not enough storage",
                                    "Free 118 MB before adding this map.", tone: .amber)
                            }
                        }
                        Text("ON THIS DEVICE").font(.caption.weight(.semibold)).tracking(1.4)
                            .foregroundStyle(.secondary)
                        ForEach(0..<2, id: \.self) { i in
                            let missing = state == "missing" && i == 0
                            Button {
                                demo = Demo(missing ? .field : .map)
                            } label: {
                                card {
                                    if missing {
                                        row(
                                            "exclamationmark.triangle", "Map file missing",
                                            "Your field data is safe.", tone: .amber)
                                    } else {
                                        preview(i)
                                    }
                                    HStack {
                                        Text(i == 0 ? "Juniper Pass" : "Mirror Tarn").font(.title3.bold())
                                        Spacer()
                                        Image(systemName: "chevron.right").foregroundStyle(.secondary)
                                    }
                                    foot(
                                        i == 0
                                            ? "Edition 4 · Jun 12, 2026 · 84 MB"
                                            : "Edition 2 · May 3, 2026 · 63 MB")
                                    Label(
                                        i == 0 ? "2 notes · 1 track" : "No field data",
                                        systemImage: "mappin.and.ellipse"
                                    )
                                    .font(.subheadline.weight(.semibold)).foregroundStyle(Color.pine)
                                }
                                .overlay {
                                    if regular && i == 0 && !missing {
                                        RoundedRectangle(cornerRadius: 18).stroke(Color.pine, lineWidth: 2)
                                    }
                                }
                            }.buttonStyle(.plain)
                        }
                        foot("Maps are stored here for offline use. Open a new edition to update a map.")
                    }
                }.padding(3)
            }
        }.padding(.horizontal, 15).padding(.top, 10).background(Color.paper.ignoresSafeArea())
    }

    @ViewBuilder var openPrompt: some View {
        let prompt: (String, String, String?) =
            switch variant {
            case "new":
                ("Add Silver Bluff?", "Edition 1 · 31 MB. A copy will stay on this device.", "Add map")
            case "older":
                ("Keep edition 4?", "This is an older edition than the one you have.", "Keep current edition")
            case "present":
                ("Already in your library", "This copy of Juniper Pass matches edition 4.", "Open map")
            case "damaged":
                ("This file is damaged", "Ask the author for another copy. Your library is unchanged.", nil)
            case "newer": ("A newer Reader is needed", "Open this map with Reader 1.2 or later.", nil)
            case "wrong":
                ("This isn’t a published map", "Ask the author for a map published for Reader.", nil)
            default:
                (
                    "Update to edition 5?",
                    "Your notes and tracks stay. The new map replaces edition 4 on this device.", "Update map"
                )
            }
        card {
            if prompt.2 != nil {
                preview()
                row(
                    "map", variant == "new" ? "Silver Bluff" : "Juniper Pass",
                    variant == "new" ? "New map" : "On this device · Edition 4")
                Divider()
            } else {
                Image(systemName: "doc.badge.ellipsis").font(.largeTitle).foregroundStyle(Color.amber)
            }
            Text(prompt.0).font(.title2.bold())
            Text(prompt.1).foregroundStyle(.secondary)
            if variant == "" {
                row("arrow.down.doc", "Edition 5 · 87 MB", "Published Jul 16, 2026")
                row("checkmark.circle", "2 notes and 1 track", "Kept with the map")
            }
        }
        if let title = prompt.2 {
            action(
                title, "checkmark", variant == "present" || variant == "older" ? .map : .library,
                variant == "present" || variant == "older" ? "" : "importing")
        }
        Button(
            variant == "older" ? "Use edition 3 instead" : prompt.2 == nil ? "Return to Library" : "Cancel"
        ) {
            demo = Demo(.library)
        }.frame(maxWidth: .infinity, minHeight: 44)
    }

    @ViewBuilder var mapInfo: some View {
        if variant == "" || variant == "detail" {
            card {
                Text("Juniper Pass").font(.title2.bold())
                item("Edition 4", "Jun 12, 2026")
                item("Source document", "JP–2026–041")
                Divider()
                item("Sharp to", scale > 2 ? "4×" : "6×")
                item("Maximum zoom", scale > 2 ? "8×" : "12×")
                foot("Shown for this display. Terrain detail also depends on the elevation source.")
            }
        }
        switch variant {
        case "delete":
            card {
                row(
                    "trash", "Remove Juniper Pass?", "Choose what happens to 2 notes and 1 track.",
                    tone: .amber)
            }
            action("Keep field data", "tray", .library, "missing")
            action("Delete both", "trash", .library, "empty", destructive: true)
            Button("Cancel") { demo = Demo(.info) }.frame(minHeight: 44)
        case "advice", "share":
            card {
                row(
                    "person.crop.circle", "Sharing advice",
                    "Please share this edition with the trail team only.")
            }
            if variant == "share" {
                systemSheet("Juniper Pass.bcmap", "84 MB")
            } else {
                action("Share map file", "square.and.arrow.up", .info, "share")
            }
        default:
            if variant != "credits" {
                card {
                    row(
                        "checkmark.seal", "Accepted by the author",
                        "Historic labels appear in the image only. Find cannot search them.")
                }
            }
            card {
                Text("Credits & licences").font(.headline)
                foot("Landforms and water · © Juniper Field Office. Reproduction permitted with attribution.")
                foot("Trails · © Ridge Society. Permission granted for use by the field team.")
            }
            action("Share map file", "square.and.arrow.up", .info, "advice")
            Button("Delete map", role: .destructive) { demo = Demo(.info, "delete") }.frame(minHeight: 44)
        }
    }

    @ViewBuilder var settings: some View {
        switch variant {
        case "units", "format", "sampling":
            let names =
                variant == "units"
                ? ["Automatic", "Metric", "US customary"]
                : variant == "format"
                    ? ["Decimal degrees", "Degrees, minutes, seconds", "Map coordinates"]
                    : ["Every 5 m", "Every 10 m", "Every second"]
            card {
                Text(
                    variant == "format"
                        ? "Coordinate format" : variant == "units" ? "Units" : "Track sampling"
                )
                .font(.headline)
                ForEach(names, id: \.self) { name in
                    row(name == names.first ? "checkmark.circle.fill" : "circle", name)
                }
            }
        case "privacy":
            card {
                row("hand.raised", "Your privacy")
                Text(
                    "Reader collects nothing and has no accounts. Location is used while the app is in use, including while you record a track. Only files you share leave Reader."
                )
            }
        case "licences":
            card {
                row(
                    "doc.plaintext", "Licences",
                    "Better Cartography Reader · Proprietary. See Map info for each map’s source licences.")
            }
        case "versions":
            card {
                item("Reader", "1.0 · Concept")
                item("Published map", "1.0")
                item("Field data", "1.0")
            }
        default:
            card {
                setting("ruler", "Units", "Automatic", "units")
                Divider()
                setting("globe", "Coordinates", "Decimal degrees", "format")
                Divider()
                setting(
                    "point.topleft.down.to.point.bottomright.curvepath", "Track sampling", "Every 5 m",
                    "sampling")
            }
            card {
                setting("hand.raised", "Privacy", "No account or analytics", "privacy")
                Divider()
                setting("info.circle", "Versions", "Reader 1.0 · Concept", "versions")
                Divider()
                setting("doc.plaintext", "Licences", "About Reader", "licences")
            }
        }
    }

    private func setting(_ icon: String, _ name: String, _ value: String, _ state: String) -> some View {
        Button {
            demo = Demo(.settings, state)
        } label: {
            HStack {
                row(icon, name, value)
                Spacer()
                Image(systemName: "chevron.right").foregroundStyle(.secondary)
            }
        }.buttonStyle(.plain)
    }
}
