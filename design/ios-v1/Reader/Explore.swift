import SwiftUI

extension Reader {
    @ViewBuilder var sheets: some View {
        if variant == "frame" {
            card {
                row("rectangle.inset.filled", "North Fork", "Detail frame on the overview page")
                action("Open this map", "arrow.up.right", .map)
            }
        } else {
            card {
                sheet("Alder Lake", "Current view · 1 of 3", 0)
                Divider()
                sheet("Pass overview", "Page · 2 of 3", 1)
                Divider()
                sheet("North Fork", "Detail view · 3 of 3", 2)
            }
        }
    }

    private func sheet(_ title: String, _ sub: String, _ index: Int) -> some View {
        Button {
            demo = index == 1 ? Demo(.sheets, "frame") : Demo(.map)
        } label: {
            HStack {
                JuniperPass(angle: Double(index) * 35, zoom: Double(index + 1))
                    .frame(width: 66, height: 62).clipShape(.rect(cornerRadius: 8))
                VStack(alignment: .leading, spacing: 3) {
                    Text(title).font(.headline)
                    foot(sub)
                }
                Spacer()
                if index == 0 { Image(systemName: "checkmark.circle.fill").foregroundStyle(Color.pine) }
            }
        }.buttonStyle(.plain)
    }

    @ViewBuilder var layers: some View {
        card {
            layer("Walking trails", .amber, "North Fork Trail", !["labels", "hidden"].contains(variant))
            Divider()
            layer("Water", .cyan, "Lake and streams", !["dry", "hidden"].contains(variant))
            if variant == "zoom" {
                Divider()
                foot("Not shown at this zoom")
                row("tent", "Campsites", "Zoom in for individual sites", tone: .secondary)
                row("signpost.right", "Trail markers", "Zoom in to show signs", tone: .secondary)
            } else if variant == "" {
                Divider()
                foot("Not shown at this zoom")
                row("tent", "Campsites", "Zoom in for individual sites", tone: .secondary)
            }
        }
        foot("Labels keep the positions chosen with all layers shown.")
        if variant != "legend" {
            if variant == "reset" {
                row("checkmark.circle.fill", "Author’s defaults restored")
            } else {
                action("Reset to author’s defaults", "arrow.counterclockwise", .layers, "reset")
            }
        }
    }

    private func toggleLayer(_ tint: Color) {
        let showTrails = !["labels", "hidden"].contains(variant)
        let showWater = !["dry", "hidden"].contains(variant)
        switch (tint == .amber ? !showTrails : showTrails, tint == .cyan ? !showWater : showWater) {
        case (true, true): demo = Demo(.layers)
        case (false, true): demo = Demo(.layers, "labels")
        case (true, false): demo = Demo(.layers, "dry")
        case (false, false): demo = Demo(.layers, "hidden")
        }
    }

    @ViewBuilder private func layer(_ title: String, _ tint: Color, _ name: String, _ shown: Bool)
        -> some View
    {
        HStack {
            Text(title).font(.headline)
            Spacer()
            if variant != "legend" {
                Toggle(title, isOn: Binding(get: { shown }, set: { _ in toggleLayer(tint) })).labelsHidden()
                    .frame(minHeight: 44)
            }
        }
        swatch(tint, name)
    }

    private func swatch(_ tint: Color, _ name: String) -> some View {
        HStack {
            if tint == .amber {
                HStack(spacing: 3) {
                    ForEach(0..<3) { _ in Rectangle().fill(tint).frame(width: 8, height: 3) }
                }
            } else {
                RoundedRectangle(cornerRadius: 3).fill(tint).frame(width: 30, height: 12)
            }
            Text(name).font(.subheadline).foregroundStyle(.secondary)
        }
    }

    @ViewBuilder var feature: some View {
        switch variant {
        case "several":
            card {
                foot("3 features at this point")
                row("figure.walk", "Alder footbridge", "Crossings")
                row("point.topleft.down.to.point.bottomright.curvepath", "North Fork Trail", "Walking trails")
                row("water.waves", "Alder Creek", "Water")
            }
        case "none": card { row("scope", "Nothing here", "Try a different point or search this map.") }
        case "note": note
        default:
            card {
                row("figure.walk", "Alder footbridge", variant == "label" ? "Selected by label" : "Crossings")
                if variant != "title" {
                    Divider()
                    item("Deck", "Timber")
                    item("Access", "Foot traffic")
                    item("Inspected", "May 18, 2026")
                }
            }
            action("Add a note to this feature", "square.and.pencil", .note, "feature")
            foot("The highlight may appear blocky at high zoom.")
        }
    }

    @ViewBuilder var find: some View {
        if variant == "image" {
            card { row("photo", "Image-only map", "The author included no searchable titles or labels.") }
        } else {
            Label(
                variant == "none" ? "Fern" : variant == "empty" ? "Search this map" : "Alder",
                systemImage: "magnifyingglass"
            )
            .frame(maxWidth: .infinity, minHeight: 46, alignment: .leading)
            .padding(.horizontal, 12).background(.white, in: .rect(cornerRadius: 13))
            if variant == "empty" {
                foot("Search titles and labels on this device.")
            } else if variant == "none" {
                row("magnifyingglass", "No results for “Fern”")
            } else {
                card {
                    row("water.waves", "Alder Lake", "Lake · 120 m")
                    Divider()
                    row("figure.walk", "Alder footbridge", "Crossing · 480 m")
                    Divider()
                    row("drop", "Alder Creek", "Stream · 690 m")
                }
            }
        }
    }

    @ViewBuilder var position: some View {
        if variant == "approximate" {
            row(
                "exclamationmark.triangle", "Approximate position", "The map uses an approximate tie.",
                tone: .amber)
        }
        if variant == "aid" {
            row("info.circle", "Map reading aid", "Use an appropriate instrument for precise work.")
        }
        card {
            Text(variant == "coordinates" ? "Tapped point" : "Your position").font(.headline)
            if variant != "coordinates" { item("Device", "Within 6 m") }
            item("Map registration", "0.1 m")
            if variant != "approximate" {
                item("Datum transformation", variant == "datum" ? "Not stated" : "4 m · NAD83")
            }
        }
        card {
            coordinate("WGS 84", "44.6017° N   110.5672° W")
            Divider()
            coordinate("NAD83 / UTM zone 12N", "534,348 E   4,938,776 N")
        }
        foot("Position is an aid to reading the map. It does not replace a surveying instrument.")
    }

    private func coordinate(_ crs: String, _ value: String) -> some View {
        HStack {
            VStack(alignment: .leading, spacing: 4) {
                foot(crs)
                Text(value).font(.subheadline).monospacedDigit()
            }
            Spacer()
            Image(systemName: "doc.on.doc").foregroundStyle(Color.pine)
                .frame(width: 44, height: 44).accessibilityLabel("Copy \(crs)")
        }
    }

    @ViewBuilder var access: some View {
        let nearby = variant == "nearby"
        if variant != "largest" {
            picker(["In view", "Nearby"], selected: nearby ? 1 : 0, choices: ["", "nearby"])
        }
        if variant == "none" {
            row("rectangle.dashed", "No selectable features", "This map has no pickable layers.")
        } else {
            card {
                row("water.waves", "Alder Lake", nearby ? "120 m · NE" : "Lake")
                Divider()
                row("figure.walk", "Alder footbridge", nearby ? "480 m · N" : "Crossing")
                Divider()
                row("drop", "Alder Creek", nearby ? "690 m · SE" : "Stream")
            }
        }
        foot(
            "Text printed on the map cannot be resized or read aloud. This list includes features the author made selectable."
        )
    }
}
