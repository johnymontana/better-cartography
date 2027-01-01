import SwiftUI

struct Library: View {
    let width: CGFloat
    let recents = [
        ("Alder Basin", "Today, 09:41  ·  84 MB", "icloud", "iCloud Drive"),
        ("East Fells", "Yesterday  ·  142 MB", "icloud.and.arrow.down", "Download"),
        ("Spur Creek", "May 18  ·  63 MB", "lock", "View only"),
        ("Juniper Pass", "May 16  ·  18 MB", "exclamationmark.triangle", "Needs v4 · Have v3")
    ]
    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 22) {
                HStack {
                    Text("Library").font(.largeTitle.bold())
                    Spacer()
                    Label("Open", systemImage: "folder").capsuleAction(true)
                }
                HStack {
                    Label("Recent", systemImage: "clock").font(.headline)
                    Spacer()
                    Glyph("square.grid.2x2", selected: width >= 590)
                    Glyph("list.bullet", selected: width < 590)
                }
                LazyVGrid(columns: Array(repeating: GridItem(.flexible(), spacing: 18),
                                         count: width >= 1100 ? 4 : width >= 700 ? 3 : width >= 590 ? 2 : 1),
                          spacing: 20) {
                    ForEach(recents.indices, id: \.self) { i in
                        let item = recents[i]
                        let list = width < 590
                        let cell = list ? AnyLayout(HStackLayout(spacing: 12))
                                        : AnyLayout(VStackLayout(alignment: .leading, spacing: 12))
                        cell {
                            BasinMap(edition: i % 3).frame(width: list ? 110 : nil, height: list ? 112 : 157)
                            VStack(alignment: .leading, spacing: 5) {
                                Text(item.0).font(.headline)
                                Text(item.1).font(.footnote).foregroundStyle(.secondary)
                                Label(item.3, systemImage: item.2).font(.footnote.weight(.medium))
                                    .foregroundStyle(i >= 2 ? Color.warning : Color.action).padding(.top, 4)
                            }.padding(list ? [.trailing] : [.horizontal, .bottom], 14)
                            if list { Spacer(minLength: 0) }
                        }
                        .background(.white).clipShape(.rect(cornerRadius: 17))
                    }
                }
                Text("Sample").font(.headline).padding(.top, 10)
                HStack(spacing: 14) {
                    BasinMap(edition: 1).frame(width: 100, height: 92).clipShape(.rect(cornerRadius: 10))
                    VStack(alignment: .leading, spacing: 4) {
                        Text("Cedar Range").font(.headline)
                        Text("Open a local copy to explore styles and labels.").font(.subheadline).foregroundStyle(.secondary)
                    }
                    Spacer()
                    Glyph("chevron.forward")
                }.padding(12).background(.white, in: .rect(cornerRadius: 17))
            }.padding(width < 590 ? 18 : 42)
        }.background(Color.panel)
    }
}

struct Finding: View {
    let icon: String
    let title: String
    let detail: String
    var tint: Color = .warning

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            Image(systemName: icon).frame(width: 24).foregroundStyle(tint)
            VStack(alignment: .leading, spacing: 4) {
                Text(title).font(.subheadline.bold())
                Text(detail).font(.subheadline).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 0)
        }.padding(.vertical, 7)
    }
}

struct Report: View {
    var body: some View {
        Finding(icon: "textformat", title: "Juniper Serif is missing", detail: "Using Georgia for 14 labels.")
        Finding(icon: "link", title: "Missing linked source", detail: "Boundary.csv is unavailable on this iPad.")
        Finding(icon: "mountain.2", title: "Relief unavailable", detail: "Prepared with PROJ 9.9.0. This iPad has 9.8.1.")
        Finding(icon: "rectangle.on.rectangle", title: "Two layouts preserved",
                detail: "This version can’t edit pages.", tint: .action)
    }
}

struct Prompt: View {
    let demo: Demo

    var body: some View {
        ZStack {
            Color.ink.opacity(0.32)
            ViewThatFits(in: .vertical) {
                content.fixedSize(horizontal: false, vertical: true)
                ScrollView { content }
            }
            .frame(maxWidth: 448).plate(radius: 26).padding(16)
        }
    }

    var content: some View {
        VStack(alignment: .leading, spacing: 14) {
            switch demo.board {
            case 2: opening
            case 9: projection
            case 16:
                heading("icloud", "Changed on another device")
                Text("Alder Basin has two versions. Choose what to keep before saving.")
                Finding(icon: "ipad", title: "This iPad · 09:41", detail: "Unsaved label changes", tint: .action)
                Divider()
                Finding(icon: "laptopcomputer", title: "Studio Mac · 09:39", detail: "Revision 28 in iCloud Drive", tint: .action)
                Text("Keep Both saves the Mac version as a separate project.")
                    .font(.footnote).foregroundStyle(.secondary)
                actions("Keep Both", ["Keep Mine", "Use Other"])
            case 17:
                let changed = demo.name.hasSuffix("-changed")
                heading("clock.arrow.circlepath", "Recover changes?")
                Text("Alder Basin closed unexpectedly. A checkpoint from 09:41 contains two unsaved label edits.")
                if changed {
                    Finding(icon: "lock", title: "Recover is unavailable", detail: "The original changed after this checkpoint.")
                    actions("Save a Copy", ["Discard"])
                } else {
                    Finding(icon: "checkmark.circle", title: "Original is unchanged",
                            detail: "Revision 27 · iCloud Drive", tint: .forest)
                    actions("Recover", ["Save a Copy", "Discard"])
                }
            case 18:
                heading("doc.text.magnifyingglass", "Alder Basin · Open report")
                Report()
                Text("Review these items again in Proof Room.").font(.footnote).foregroundStyle(.secondary)
                actions("Continue", ["Review Map"])
            case 19:
                heading(demo.paused ? "pause.circle" : "waveform.path.ecg", "Activity")
                Text("Preparing map preview").font(.headline)
                ProgressView(value: 0.62)
                Text("62%  ·  Alder Basin").font(.subheadline.monospacedDigit())
                if demo.paused {
                    Finding(icon: "pause.circle", title: "Paused in background",
                            detail: "The preview will resume when you return to the project.")
                } else {
                    Text("Drawing streams and names").font(.subheadline).foregroundStyle(.secondary)
                }
                actions("Hide Activity", ["Stop"])
            default: EmptyView()
            }
        }.padding(24)
    }

    @ViewBuilder var opening: some View {
        if demo.name.hasSuffix("-newer") {
            heading("arrow.up.doc", "Needs a newer Better Cartography")
            Text("Juniper Pass uses project version 4. This app supports up to version 3. The project is unchanged.")
            actions("Return to Library")
        } else if demo.name.hasSuffix("-torn") {
            heading("exclamationmark.icloud", "Project files don’t match")
            Text("After 30 seconds, the database and project in East Fells still belong to different revisions. Wait for sync to finish and try again.")
            actions("Try Again", ["Cancel"])
        } else if demo.name.hasSuffix("-storage") {
            heading("internaldrive", "More space needed")
            Text("Opening East Fells needs 683 MiB. This iPad has 461 MiB available.")
            Text("Free another 222 MiB and try again.").font(.headline)
            actions("Return to Library")
        } else {
            heading("icloud.and.arrow.down", "Downloading East Fells")
            ProgressView(value: 0.68)
            Text("97 of 142 MB  ·  iCloud Drive").font(.subheadline.monospacedDigit())
            Text("Every file must finish downloading before the project can open.").foregroundStyle(.secondary)
            actions("Cancel")
        }
    }

    @ViewBuilder var projection: some View {
        let custom = demo.name.hasSuffix("-custom")
        heading("globe.americas", "Map projection")
        ForEach(["UTM zone 11N", "WGS 84", "Web Mercator", "Equal Earth", "Custom CRS"], id: \.self) { option in
            HStack {
                Text(option)
                Spacer()
                if option == (custom ? "Custom CRS" : "UTM zone 11N") {
                    Image(systemName: "checkmark").foregroundStyle(Color.action)
                }
            }.frame(minHeight: 44)
        }
        if custom {
            Text("+proj=aea +lat_1=30 +lat_2=45 +lon_0=-117 +datum=WGS84 +units=m +type=crs")
                .font(.body.monospaced()).padding().background(Color.panel, in: .rect(cornerRadius: 12))
        } else {
            Text("EPSG:32611  ·  WGS 84  ·  Metres").font(.footnote).foregroundStyle(.secondary)
        }
        actions("Apply", ["Cancel"])
    }

    func heading(_ icon: String, _ text: String) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            Image(systemName: icon).font(.title).foregroundStyle(Color.action)
            Text(text).font(.title2.bold())
        }
    }

    func actions(_ primary: String, _ others: [String] = []) -> some View {
        VStack(spacing: 4) {
            Text(primary).frame(maxWidth: .infinity).capsuleAction(true)
            HStack {
                ForEach(others, id: \.self) { option in
                    Text(option).frame(maxWidth: .infinity, minHeight: 44)
                        .foregroundStyle(["Stop", "Discard"].contains(option) ? Color.red : Color.action)
                }
            }.font(.subheadline.weight(.semibold))
        }.padding(.top, 4)
    }
}
