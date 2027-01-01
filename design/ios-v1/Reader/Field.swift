import SwiftUI

extension Reader {
    @ViewBuilder var note: some View {
        let anchor =
            switch variant {
            case "feature", "note": "Alder footbridge · Crossing"
            case "sheet": "Overview page · Sheet point only"
            case "point": "Tapped point · 0.1 m registration"
            case "poor": "Low accuracy · Within 85 m"
            case "waiting": "Waiting for your position…"
            default: "My position · Within 6 m"
            }
        card {
            row(
                "mappin.and.ellipse", anchor, "Juniper Pass · Edition 4",
                tone: variant == "poor" ? .amber : .pine)
            Divider()
            Text("Loose board at the west end of the bridge. Check before the next survey.")
                .frame(minHeight: 74, alignment: .top)
            Divider()
            item("Category", "Trail condition")
        }
        if variant == "photos" {
            row("photo.stack", "2 photos attached", "Camera location removed")
        }
        if variant == "poor" { foot("Your fix is imprecise. Wait for better accuracy or save this fix.") }
        if variant == "waiting" {
            ProgressView().frame(maxWidth: .infinity)
        } else {
            action("Save note", "checkmark", .field)
        }
        foot("Stored on this device. Use Share field data to return it to the map author.")
    }

    @ViewBuilder var fieldLog: some View {
        switch variant {
        case "empty":
            card { row("tray", "No notes or tracks", "Add a note or start recording on this map.") }
            action("Add a note", "square.and.pencil", .note)
        case "detail":
            card {
                row("figure.walk", "North Fork walk", "Jun 21 · Edition 4")
                item("Length", "2.4 km")
                item("Duration", "34 min 12 s")
                item("Device accuracy", "4–21 m")
                foot("Every recorded fix is included.")
            }
        case "earlier":
            card { row("mappin", "Trailhead sign", "Placed on an earlier edition · Edition 3", tone: .amber) }
        case "delete":
            card { row("trash", "Delete this note?", "Loose board · Jun 21", tone: .amber) }
            action("Delete note", "trash", .field, destructive: true)
            Button("Cancel") { demo = Demo(.field) }.frame(minHeight: 44)
        default:
            picker(
                ["All", "Notes", "Tracks"], selected: variant == "notes" ? 1 : variant == "tracks" ? 2 : 0,
                choices: ["", "notes", "tracks"])
            card {
                if variant != "tracks" {
                    row("mappin.and.ellipse", "Loose board", "Jun 21 · Trail condition")
                    Divider()
                    row("mappin", "Trailhead sign", "Jun 7 · Earlier edition", tone: .amber)
                }
                if variant == "" { Divider() }
                if variant != "notes" {
                    Button {
                        demo = Demo(.field, "detail")
                    } label: {
                        row("figure.walk", "North Fork walk", "Jun 21 · 2.4 km · 34 min")
                    }.buttonStyle(.plain)
                }
            }
            action("Share field data", "square.and.arrow.up", .share)
        }
    }

    @ViewBuilder var recorder: some View {
        switch variant {
        case "permission":
            card {
                row(
                    "location", "Allow location while using Reader",
                    "Location is needed to record your track.")
            }
            action("Continue", "location", .recording, "idle")
        case "idle":
            card { row("location", "Ready to record", "Within 6 m · Every 5 m") }
            action("Start recording", "record.circle", .recording)
        default:
            let paused = variant == "paused" || variant == "interrupted"
            card {
                HStack {
                    Image(systemName: paused ? "pause.circle.fill" : "record.circle.fill")
                        .foregroundStyle(paused ? Color.amber : .red)
                    Text(variant == "interrupted" ? "Interrupted" : paused ? "Paused" : "North Fork walk")
                        .font(.headline)
                }
                Text("00:34:12").font(.largeTitle.bold()).monospacedDigit()
                item("2.4 km", "Within 6 m")
            }
            if variant == "interrupted" {
                foot("Recording stopped when Reader closed. Resume in a new segment.")
            } else if variant == "background" {
                Label(
                    "Recording in the background. The system location indicator stays on.",
                    systemImage: "location.fill"
                ).font(.footnote).foregroundStyle(.blue)
            } else {
                foot("All fixes are kept with their accuracy, even when the signal is poor.")
            }
            HStack {
                action(
                    paused ? "Resume" : "Pause", paused ? "play.fill" : "pause.fill", .recording,
                    paused ? "" : "paused")
                action("Stop", "stop.fill", .field, "detail", destructive: true)
            }
        }
    }

    @ViewBuilder var share: some View {
        switch variant {
        case "exporting":
            card {
                row("doc", "Preparing Juniper Pass.bcfield", "2 notes · 1 track")
                ProgressView(value: 0.66)
            }
        case "system": systemSheet("Juniper Pass.bcfield", "48 KB")
        default:
            let since = variant == "since"
            picker(["All", "Since last share"], selected: since ? 1 : 0, choices: ["", "since"])
            card {
                row("doc", "Juniper Pass.bcfield", since ? "1 note · 1 track" : "2 notes · 1 track")
                Divider()
                item("Author (optional)", variant == "author" ? "Rowan Field" : "Add name")
            }
            card {
                row(
                    "quote.opening", "From the map author",
                    "Return your notes to the field team at the end of the survey.")
                if variant == "hint" { foot("The author’s suggestion does not send the file automatically.") }
            }
            action("Prepare file", "square.and.arrow.up", .share, "exporting")
            foot("You choose where to share the file. It includes recorded locations and times.")
        }
    }

    func systemSheet(_ name: String, _ size: String) -> some View {
        card {
            row("doc.fill", name, size)
            Divider()
            HStack(alignment: .top) {
                ForEach(["AirDrop", "Messages", "Mail"], id: \.self) { title in
                    VStack {
                        Image(
                            systemName: title == "Mail"
                                ? "envelope.fill" : title == "Messages" ? "message.fill" : "airplayaudio"
                        )
                        .font(.title2).foregroundStyle(.white).frame(width: 50, height: 50)
                        .background(title == "Messages" ? Color.green : .blue, in: .rect(cornerRadius: 13))
                        Text(title).font(.caption)
                    }.frame(maxWidth: .infinity)
                }
            }
            Divider()
            row("folder", "Save to Files")
        }
    }
}
