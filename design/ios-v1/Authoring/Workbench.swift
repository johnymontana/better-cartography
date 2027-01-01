import SwiftUI

struct Layers: View {
    let rows: [(String, String, Color)] = [
        ("textformat", "Place names", .ink), ("triangle.fill", "Summits", .ink),
        ("point.topleft.down.to.point.bottomright.curvepath.fill", "Streams", .creek),
        ("water.waves", "Lakes", .creek), ("road.lanes", "Roads", .orange),
        ("figure.hiking", "Trails", .warning), ("tree.fill", "Forest", .forest),
        ("mountain.2", "Contours", .secondary)
    ]

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 4) {
                HStack {
                    Text("Layers").font(.title2.bold())
                    Spacer()
                    Glyph("ellipsis.circle")
                }
                Label("Find a layer", systemImage: "magnifyingglass").font(.subheadline)
                    .foregroundStyle(.secondary).padding(.horizontal, 12)
                    .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                    .background(.white, in: .rect(cornerRadius: 12)).padding(.bottom, 10)
                ForEach(rows.indices, id: \.self) { i in
                    let row = rows[i]
                    HStack(spacing: 8) {
                        Image(systemName: row.0).foregroundStyle(row.2).frame(width: 26)
                        Text(row.1).font(.subheadline.weight(i == 2 ? .semibold : .regular))
                        Spacer(minLength: 2)
                        Image(systemName: "eye").font(.subheadline).frame(width: 44, height: 44)
                    }.padding(.leading, 9).background(i == 2 ? Color.wash : .clear, in: .rect(cornerRadius: 12))
                }
                Divider().padding(.vertical, 10)
                Label("Attribute Table", systemImage: "tablecells").frame(minHeight: 44)
                Label("History", systemImage: "clock.arrow.circlepath").frame(minHeight: 44)
            }.padding(14)
        }.background(Color.panel)
    }
}

struct Inspector: View {
    let demo: Demo
    var title: String {
        switch demo.board {
        case 7: "Stroke expression"
        case 8: "Classification"
        case 10: "Layer effects"
        case 15: "Map review"
        default: "Streams"
        }
    }

    var body: some View {
        GeometryReader { geo in
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    HStack {
                        Text(title).font(.title2.weight(.bold))
                        Spacer(minLength: 2)
                        Glyph(demo.proof ? "line.3.horizontal.decrease" : "ellipsis.circle")
                    }
                    switch demo.board {
                    case 7: expression
                    case 8: thematic
                    case 10: effects
                    case 15: proof
                    default:
                        if demo.board == 6 && geo.size.width >= 375 {
                            field("Stroke width", "2.5 pt", focus: true)
                            Label("Streams  ·  Line 1", systemImage: "square.3.layers.3d").font(.subheadline)
                            NumberPad().frame(maxWidth: .infinity).padding(.top, 10)
                        } else {
                            symbol
                        }
                    }
                }.padding(.horizontal, 16).padding(.vertical, 12)
            }
        }.background(Color.panel)
    }

    var symbol: some View {
        Group {
            HStack {
                Text("Style").frame(maxWidth: .infinity).capsuleAction(true)
                Text("Labels").frame(maxWidth: .infinity, minHeight: 44)
                Text("Data").frame(maxWidth: .infinity, minHeight: 44)
            }.font(.subheadline.weight(.medium))
            HStack {
                Text("Symbol layers").font(.headline)
                Spacer()
                Glyph("plus")
            }
            VStack(spacing: 0) {
                symbolLayer("Line 1", color: .creek, size: 4)
                Divider()
                symbolLayer("Casing", color: Color(rgb: 0xAECEDB), size: 8)
            }.background(.white, in: .rect(cornerRadius: 14))
            field("Stroke width", demo.draft ? "2.▏pt" : "2.5 pt", focus: demo.draft || demo.board == 6)
            if demo.draft {
                Text("Finish the width for Streams before changing the selection.")
                    .font(.footnote).foregroundStyle(.secondary)
                HStack {
                    Text("Cancel").capsuleAction()
                    Spacer()
                    Text("Finish").capsuleAction(true)
                }
            }
            field("Colour", "#24759D")
            field("Line cap", "Round")
            field("Join", "Round")
            field("Opacity", "100%")
            Divider()
            Label("Edit expression", systemImage: "function").foregroundStyle(Color.action).frame(minHeight: 44)
        }
    }

    func symbolLayer(_ label: String, color: Color, size: CGFloat) -> some View {
        HStack {
            Capsule().fill(color).frame(width: 38, height: size)
            Text(label).font(.subheadline)
            Spacer()
            if label == "Line 1" { Image(systemName: "checkmark").foregroundStyle(Color.action) }
            Image(systemName: "line.3.horizontal").foregroundStyle(.secondary)
        }.padding(.horizontal, 14).frame(minHeight: 48)
    }

    func field(_ label: String, _ value: String, focus: Bool = false) -> some View {
        HStack {
            Text(label).font(.subheadline)
            Spacer(minLength: 4)
            Text(value).font(.subheadline.monospacedDigit().weight(.medium)).fixedSize(horizontal: false, vertical: true)
                .foregroundStyle(focus ? Color.action : Color.ink).padding(.horizontal, 12)
                .frame(minWidth: 84, minHeight: 44)
                .background(.white, in: .rect(cornerRadius: 10))
                .overlay { if focus { RoundedRectangle(cornerRadius: 10).stroke(Color.action, lineWidth: 2) } }
        }
    }

    @ViewBuilder var expression: some View {
        Text("Streams  ·  Width in points").font(.footnote).foregroundStyle(.secondary)
        Text("CASE WHEN flow_│").font(.body.monospaced()).foregroundStyle(Color.action)
            .frame(maxWidth: .infinity, minHeight: 64, alignment: .leading)
            .padding(.horizontal).background(.white, in: .rect(cornerRadius: 12))
        VStack(spacing: 0) {
            ForEach(["flow_order", "flow_rate"], id: \.self) { item in
                HStack {
                    Text(item).font(.body.monospaced())
                    Spacer()
                    Text("Column").font(.caption)
                }.padding(.horizontal, 12).frame(minHeight: 44)
                    .background(item == "flow_order" ? Color.wash : .white)
            }
        }.clipShape(.rect(cornerRadius: 12)).plate(radius: 12)
        if demo.name.hasSuffix("-hardware") {
            Label("↑ ↓ to choose   ⇥ to insert", systemImage: "keyboard").font(.subheadline)
        } else {
            KeyboardStudy()
        }
    }

    var thematic: some View {
        Group {
            field("Column", "flow_rate")
            field("Method", "Quantile")
            field("Classes", "5")
            Text("Discharge · m³/s").font(.headline).padding(.top, 6)
            ForEach(0..<5, id: \.self) { i in
                HStack {
                    RoundedRectangle(cornerRadius: 5)
                        .fill(Color.creek.opacity(0.24 + Double(i) * 0.19)).frame(width: 36, height: 30)
                    field(["0 –", "2 –", "7 –", "12 –", "21 –"][i], ["2", "7", "12", "21", "38"][i])
                }
            }
            Text("Apply to 24 streams").frame(maxWidth: .infinity).capsuleAction(true)
        }
    }

    var effects: some View {
        Group {
            Label("Streams", systemImage: "water.waves").foregroundStyle(Color.creek)
            field("Blend mode", "Multiply")
            field("Opacity", "86%")
            Slider(value: .constant(0.86)).disabled(true)
            Divider()
            HStack {
                Text("Shadow").font(.headline)
                Spacer()
                Toggle("Shadow", isOn: .constant(true)).labelsHidden().tint(.action)
            }.frame(minHeight: 44)
            field("Offset X", "0 pt")
            field("Offset Y", "1.5 pt")
            field("Blur radius", "3 pt")
            field("Opacity", "24%")
            Text("Reset Effects").capsuleAction()
        }
    }

    var proof: some View {
        Group {
            Text("6 findings · Alder Basin").font(.subheadline).foregroundStyle(.secondary)
            Finding(icon: "textformat", title: "Reed Creek overlaps a trail", detail: "Place names · 1 : 24,000")
            Label("Locate in Drawing Board", systemImage: "scope").capsuleAction()
            Divider()
            Finding(icon: "eye.slash", title: "Cabins hidden by scale", detail: "Visible at 1 : 12,000 or closer.")
            Text("From the open report").font(.headline)
            Report()
        }
    }
}

struct NumberPad: View {
    var body: some View {
        VStack(spacing: 6) {
            HStack {
                Text("Point").font(.headline)
                Image(systemName: "chevron.down").font(.caption)
                Spacer()
                Glyph("minus")
                Glyph("plus")
            }
            let keys = ["7","8","9","4","5","6","1","2","3","±","0",".","←","↑","→","⌫","↓","✓"]
            LazyVGrid(columns: Array(repeating: GridItem(.flexible()), count: 3), spacing: 5) {
                ForEach(keys, id: \.self) { key in
                    Text(key).font(.title3).frame(maxWidth: .infinity, minHeight: 44)
                        .foregroundStyle(key == "✓" ? .white : Color.ink)
                        .background(key == "✓" ? Color.action : Color.panel, in: .rect(cornerRadius: 10))
                }
            }
        }.padding(12).frame(width: 244).plate()
    }
}

struct KeyboardStudy: View {
    var body: some View {
        VStack(spacing: 6) {
            HStack {
                Text("Columns")
                Spacer()
                Text("ƒ(x)")
                Spacer()
                Text("≥")
            }.font(.subheadline.weight(.medium)).foregroundStyle(Color.action).frame(minHeight: 44).padding(.horizontal)
            ForEach(["qwertyuiop", "asdfghjkl", "zxcvbnm"], id: \.self) { row in
                HStack(spacing: 4) {
                    ForEach(Array(row), id: \.self) { key in
                        Text(String(key)).frame(maxWidth: .infinity, minHeight: 34)
                            .background(.white, in: .rect(cornerRadius: 5))
                    }
                }
            }
            Text("space").font(.footnote).frame(maxWidth: .infinity, minHeight: 34)
                .background(.white, in: .rect(cornerRadius: 5)).padding(.horizontal, 44)
        }.padding(8).background(Color(rgb: 0xD1D8DF), in: .rect(cornerRadius: 14))
    }
}

struct FeatureTable: View {
    let width: CGFloat
    let streams = ["Reed Creek", "Pass Creek", "North Fork", "Quarry Run", "Spring Fork"]
    var body: some View {
        VStack(spacing: 0) {
            BasinMap()
            Divider()
            ScrollView {
                VStack(spacing: 0) {
                    HStack {
                        Text("Streams").font(.headline)
                        Spacer()
                        Text("2 selected").font(.footnote)
                        Label("Zoom to", systemImage: "scope").capsuleAction(true)
                    }.padding(.horizontal).frame(height: 64)
                    Label("flow_order ≥ 3", systemImage: "line.3.horizontal.decrease.circle")
                        .font(.subheadline.monospaced()).foregroundStyle(Color.action)
                        .padding(.horizontal, 16).frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                    row("Name", "Order", "m³/s", selected: false).font(.subheadline.bold()).background(Color.panel)
                    ForEach(streams.indices, id: \.self) { i in
                        row(streams[i], String([5, 4, 4, 3, 3][i]), ["28.7", "19.3", "14.1", "8.3", "5.7"][i], selected: i < 2)
                        Divider()
                    }
                }
            }.frame(maxHeight: 390)
        }
    }

    func row(_ name: String, _ order: String, _ rate: String, selected: Bool) -> some View {
        HStack(spacing: 4) {
            Image(systemName: selected ? "checkmark.circle.fill" : "circle")
                .foregroundStyle(selected ? Color.action : .secondary).frame(width: 44)
            Text(name).frame(maxWidth: .infinity, alignment: .leading)
            Text(order).frame(width: width < 590 ? 68 : 164)
            Text(rate).frame(width: width < 590 ? 68 : 164)
        }
        .padding(.trailing, 10).frame(minHeight: 44).background(selected ? Color.wash : .clear)
    }
}
