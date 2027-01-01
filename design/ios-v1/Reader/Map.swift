import SwiftUI

extension Reader {
    var mode: String { board == .map ? variant : "" }
    private var heading: Double {
        switch mode {
        case "heading": 34
        case "north": -15
        default: 0
        }
    }
    private var dot: Bool { !["outside", "denied", "unreferenced", "loading"].contains(mode) }

    func mapArea(regular: Bool) -> some View {
        ZStack {
            JuniperPass(
                angle: heading, zoom: mode == "maximum" ? 2.5 : 1,
                recording: recording, selected: board == .feature && variant != "none",
                showTrails: board != .layers || !["labels", "hidden"].contains(variant),
                showWater: board != .layers || !["dry", "hidden"].contains(variant)
            )
            .overlay {
                if dot { positionDot.offset(x: -17, y: 3) }
                if mode == "loading" {
                    Color.paper.overlay { ProgressView("Loading map…") }
                }
            }
            .ignoresSafeArea()
            VStack(spacing: 10) {
                HStack(spacing: 8) {
                    if !regular {
                        icon("chevron.left", "Library", .library)
                            .background(.regularMaterial, in: Circle())
                    }
                    Button {
                        demo = Demo(.info)
                    } label: {
                        HStack {
                            Text("Juniper Pass").font(.headline).lineLimit(1).minimumScaleFactor(0.72)
                            Image(systemName: "chevron.down").font(.caption.bold())
                        }
                        .foregroundStyle(.primary)
                        .frame(minHeight: 44).padding(.horizontal, 16)
                        .background(.regularMaterial, in: Capsule())
                    }
                    Spacer(minLength: 0)
                    icon("magnifyingglass", "Find", .find).background(.regularMaterial, in: Circle())
                    Menu {
                        ForEach(Board.allCases, id: \.self) { target in
                            Button(target.title) { demo = Demo(target) }
                        }
                    } label: {
                        Image(systemName: "ellipsis").font(.body.bold()).frame(width: 44, height: 44)
                    }.accessibilityLabel("Map actions").background(.regularMaterial, in: Circle())
                }
                .padding(.top, 6)
                status
                HStack(alignment: .top) {
                    if mode == "inset" {
                        JuniperPass().overlay { positionDot.scaleEffect(0.6) }
                            .frame(width: 110, height: 136).border(.white, width: 5)
                            .shadow(radius: 6)
                    }
                    Spacer()
                    if !hasPanel || regular {
                        VStack(spacing: 9) {
                            Button {
                                demo = Demo(.map, mode == "north" ? "heading" : "north")
                            } label: {
                                VStack(spacing: 0) {
                                    Text("N").font(.caption2.bold())
                                    Image(systemName: "location.north.fill")
                                        .foregroundStyle(Color.amber).rotationEffect(.degrees(15 + heading))
                                }.frame(width: 44, height: 48)
                            }
                            .background(.regularMaterial, in: Circle()).accessibilityLabel("Orientation")
                            VStack(spacing: 0) {
                                icon("plus", "Zoom in", .map, "maximum")
                                Divider().frame(width: 26)
                                icon("minus", "Zoom out", .map)
                            }.background(.regularMaterial, in: Capsule())
                        }
                    }
                }
                Spacer(minLength: 2)
                if !hasPanel || regular {
                    HStack {
                        HStack(spacing: 6) {
                            Image(systemName: "ruler").font(.caption)
                            Text(mode == "maximum" ? "Maximum detail" : "250 m").font(.caption.bold())
                        }.padding(.horizontal, 10).padding(.vertical, 6).background(
                            .regularMaterial, in: Capsule())
                        Spacer()
                        icon(dot ? "location.fill" : "location.slash", "Position", .position)
                            .disabled(mode == "unreferenced")
                            .background(.regularMaterial, in: Circle())
                    }
                    HStack(spacing: 4) {
                        if hasSheetPicker { icon("square.on.square", "Sheets", .sheets) }
                        icon("square.3.layers.3d", "Layers and legend", .layers)
                        icon("mappin.and.ellipse", "New note", .note)
                        icon(
                            "point.topleft.down.to.point.bottomright.curvepath", "Record track", .recording,
                            "idle")
                        icon("list.bullet.rectangle", "Notes and tracks", .field)
                    }
                    .padding(5).background(.thickMaterial, in: Capsule())
                }
                Text(
                    mode == "credit"
                        ? "Juniper Field Office · Landforms\nTrails © Ridge Society\nWater © Alder Survey"
                        : "© Juniper Field Office  ·  Ridge Society"
                )
                .font(.caption2.weight(.medium)).foregroundStyle(.primary).multilineTextAlignment(.center)
                .padding(.vertical, 4).padding(.horizontal, 8)
                .background(.regularMaterial, in: .rect(cornerRadius: 6))
            }
            .padding(.horizontal, 14).padding(.bottom, 8)
        }
    }

    private var positionDot: some View {
        ZStack {
            if mode == "heading" {
                TriangleCone().fill(.blue.opacity(0.27)).frame(width: 62, height: 54).offset(y: -26)
            }
            Circle().fill(.blue.opacity(0.21))
                .stroke(.blue.opacity(0.7), lineWidth: 1)
                .frame(width: mode == "reduced" ? 168 : 54)
            Circle().fill(.blue).stroke(.white, lineWidth: 3).frame(width: 19)
                .shadow(color: .black.opacity(0.33), radius: 3, y: 1)
        }
        .accessibilityLabel("Your position")
    }

    @ViewBuilder private var status: some View {
        if recording && variant != "paused" {
            Button {
                demo = Demo(.recording)
            } label: {
                Label("Recording  00:34:12", systemImage: "record.circle.fill")
                    .font(.subheadline.bold()).monospacedDigit()
                    .foregroundStyle(.white).padding(.horizontal, 14).frame(minHeight: 44)
                    .background(.red, in: Capsule())
            }
        } else if let message = [
            "page": "Page up · Rotation locked",
            "north": "North up",
            "heading": "Heading up",
            "poor-heading": "Heading uncertain. Showing page up.",
            "approximate": "Approximate position",
            "denied": "Location denied. Allow location for Reader in Settings to show your position.",
            "outside": "Your position is outside the mapped area.",
            "unreferenced": "This sketch has no coordinates. GPS notes and tracks still work.",
            "reduced": "Reduced location accuracy",
        ][mode] {
            VStack(spacing: 8) {
                Text(message).font(.subheadline.weight(.medium))
                if mode == "reduced" {
                    Button("Use precise location once") { demo = Demo(.map) }.frame(minHeight: 44)
                }
            }
            .padding(12).background(.thickMaterial, in: .rect(cornerRadius: 17))
        }
    }
}

private struct TriangleCone: Shape {
    func path(in rect: CGRect) -> Path {
        Path { p in
            p.move(to: CGPoint(x: rect.midX, y: rect.maxY))
            p.addLine(to: .zero)
            p.addLine(to: CGPoint(x: rect.maxX, y: 0))
            p.closeSubpath()
        }
    }
}
