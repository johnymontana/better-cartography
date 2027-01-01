// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// A local draft independent of the editor's camera and any press preview.
struct StudioTerrainProofView: View {
    let model: LayoutWorkspaceModel
    let session: StudioProofSession
    let page: LayoutPageSummary
    @Bindable var proof: StudioTerrainProof
    @Environment(\.displayScale) private var backing
    @State private var pointsPerInch: Double?
    @State private var positioning = false
    @State private var showUsage = false
    @GestureState private var translation = CGSize.zero

    var body: some View {
        Group {
            if let usage = proof.usage {
                GeometryReader { bounds in
                    let wide = bounds.size.width >= 740
                    HStack(spacing: 0) {
                        VStack(spacing: 0) {
                            toolbar(usage, wide: wide)
                            viewport(usage)
                            caption
                        }
                        if wide {
                            Divider()
                            ScrollView { inspector(usage) }.frame(width: 248).background(.bar)
                        }
                    }
                }
            } else {
                status
            }
        }
        .onAppear { measureDisplay() }
        .onReceive(NotificationCenter.default.publisher(for: NSWindow.didChangeScreenNotification)) { _ in measureDisplay() }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didChangeScreenParametersNotification)) { _ in measureDisplay() }
        .onChange(of: translation == .zero) { if translation == .zero { session.endDetailDrag() } }
        .onDisappear { session.endDetailDrag() }
    }

    private func measureDisplay() {
        guard let screen = model.studioPrintWindow?.window?.screen,
              let id = screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber else {
            pointsPerInch = nil
            return
        }
        let mm = CGDisplayScreenSize(id.uint32Value).width
        pointsPerInch = mm > 0 ? screen.frame.width * 25.4 / mm : nil
    }

    private var status: some View {
        VStack(spacing: 12) {
            if let problem = proof.problem {
                Label("Page detail unavailable", systemImage: "exclamationmark.triangle").font(.headline)
                Text(problem).textSelection(.enabled).multilineTextAlignment(.center)
            } else if proof.stopped {
                Label("Review stopped", systemImage: "stop.circle").font(.headline)
            } else {
                ProgressView()
                Text(proof.stopping ? "Stopping and releasing temporary storage…" : "Preparing \(page.dimensions(in: .inches)) at 300 ppi…")
                    .font(.headline)
                Text("The page stays editable. No print file is written.").foregroundStyle(.secondary)
                Button("Stop") { proof.stop() }.disabled(proof.stopping)
            }
            if proof.stopped || proof.problem != nil {
                Button("Prepare Again") { proof.prepare(pageID: page.id, engine: model.document.engine) }
            }
        }
        .controlSize(.regular).frame(maxWidth: 440).padding()
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private func toolbar(_ usage: TerrainProofUsage, wide: Bool) -> some View {
        HStack {
            Label("Draft", systemImage: "mountain.2").fontWeight(.semibold)
            Spacer(minLength: 4)
            Picker("Inspection scale", selection: $proof.scale) {
                ForEach(TerrainProofCrop.Scale.allCases, id: \.self) { scale in
                    Text(scale.rawValue).tag(scale)
                }
            }
            .labelsHidden().pickerStyle(.segmented).fixedSize()
            Menu("Region") {
                Button("Inspect a Page Point…") { positioning = true }
                Divider()
                Button("Top Left") { proof.inspect(.zero) }
                Button("Top Right") { proof.inspect(CGPoint(x: Double(usage.width), y: 0)) }
                Button("Center") { proof.inspect(CGPoint(x: Double(usage.width) / 2, y: Double(usage.height) / 2)) }
                Button("Bottom Left") { proof.inspect(CGPoint(x: 0, y: Double(usage.height))) }
                Button("Bottom Right") { proof.inspect(CGPoint(x: Double(usage.width), y: Double(usage.height))) }
            }
            .fixedSize()
            .sheet(isPresented: $positioning) {
                let factor = Double(usage.dpi) / LayoutUnits.pointsPerInch
                DetailPosition(page: CGSize(width: page.width, height: page.height),
                               target: CGPoint(x: min(page.width, proof.center.x / factor),
                                               y: min(page.height, proof.center.y / factor))) { point in
                    proof.inspect(CGPoint(x: point.x * factor, y: point.y * factor))
                }
            }
            Spacer(minLength: 4)
            if !wide {
                Button(usage.warnings.isEmpty ? "Usage" : "Usage & Warnings") { showUsage = true }
                    .popover(isPresented: $showUsage) { ScrollView { inspector(usage) }.frame(width: 260, height: 400) }
            }
            Button("Stop") { proof.stop() }.help("Stop reading this draft and release temporary storage.")
            Button {
                StudioTerrainExport.present(in: model, session: session, page: page)
            } label: { Text(wide ? "Export Page…" : "Export…") }
            .fixedSize()
            .accessibilityLabel("Export page as PNG or SVG")
            .disabled(proof.displayed == nil)
            .help("Export the whole trim area as a PNG or an SVG with embedded terrain. Choose a white or transparent background.")
        }
        .padding(.horizontal, 12).padding(.vertical, 8).background(.bar)
    }

    private func viewport(_ usage: TerrainProofUsage) -> some View {
        GeometryReader { proxy in
            let viewport = CGSize(width: proxy.size.width - 32, height: proxy.size.height - 32)
            let crop = TerrainProofCrop(usage: usage, scale: proof.scale, center: proof.center,
                                        viewport: viewport, backing: backing, pointsPerInch: pointsPerInch)
            ZStack {
                Color(white: 0.24)
                if let crop {
                    let ready = proof.displayed?.crop == crop
                    if let last = proof.displayed {
                        pane(last.image, crop: last.crop)
                            .opacity(ready ? 1 : 0.55)
                            .allowsHitTesting(ready)
                            .accessibilityHidden(!ready)
                    }
                    if !ready {
                        ProgressView("Updating…").padding(12)
                            .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 8))
                    }
                } else {
                    Text("Display size unavailable. Choose Fit or 100%.")
                }
            }
            .environment(\.colorScheme, .dark)
            .clipped()
            .task(id: crop) {
                if let crop { await proof.read(crop, engine: model.document.engine) }
            }
        }
    }

    private func pane(_ image: CGImage, crop: TerrainProofCrop) -> some View {
        Image(decorative: image, scale: backing)
            .resizable()
            .interpolation(crop.scale == .pixels ? .none : .high)
            .frame(width: crop.size.width, height: crop.size.height)
            .offset(session.detailCancelled || crop.scale == .fit ? .zero : translation)
            .frame(width: crop.size.width, height: crop.size.height)
            .clipped().shadow(color: .black.opacity(0.35), radius: 6, y: 2)
            .contentShape(Rectangle())
            .onTapGesture { location in
                proof.scale = .pixels
                proof.inspect(crop.position(location))
            }
            .gesture(DragGesture()
                .updating($translation) { value, state, _ in state = value.translation }
                .onChanged { _ in session.beginDetailDrag() }
                .onEnded {
                    if !session.detailCancelled, crop.scale != .fit { proof.inspect(crop.pan($0.translation)) }
                    session.endDetailDrag()
                })
            .focusable()
            .onMoveCommand { direction in
                switch direction {
                case .left: proof.inspect(crop.pan(CGSize(width: 64, height: 0)))
                case .right: proof.inspect(crop.pan(CGSize(width: -64, height: 0)))
                case .up: proof.inspect(crop.pan(CGSize(width: 0, height: 64)))
                case .down: proof.inspect(crop.pan(CGSize(width: 0, height: -64)))
                default: break
                }
            }
            .accessibilityElement(children: .ignore)
            .accessibilityAddTraits(.isImage)
            .accessibilityLabel("Draft of \(page.name), \(crop.scale.rawValue)")
            .accessibilityValue("X \(crop.x), Y \(crop.y), \(crop.width) by \(crop.height) output pixels")
            .accessibilityHint("Use Region to inspect any page point, or the arrow keys to pan.")
    }

    @ViewBuilder private var caption: some View {
        Group {
            switch proof.scale {
            case .fit: Text("Click the page to inspect a region at 100%.")
            case .physical: Text("Estimated physical size from this display. Check with a ruler.")
            case .pixels: Text("One output pixel per display pixel. Drag or use the arrow keys to pan.")
            }
        }
        .font(.callout).foregroundStyle(.secondary)
        .padding(10).frame(maxWidth: .infinity).background(.bar)
    }

    private func inspector(_ usage: TerrainProofUsage) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Label("Page detail", systemImage: "viewfinder").font(.headline)
            Text(page.name).font(.title3.weight(.medium)).textSelection(.enabled)
            Text("\(page.dimensions(in: .inches)) · \(usage.dpi) ppi")
            Text("\(usage.width) × \(usage.height) px").foregroundStyle(.secondary)
            Text("Set the trim size on the Drawing Board.").foregroundStyle(.secondary)
            if !usage.warnings.isEmpty {
                Divider()
                Label("Needs review", systemImage: "exclamationmark.triangle").font(.headline)
                ForEach(usage.warnings.indices, id: \.self) { index in
                    Text(usage.warnings[index]).textSelection(.enabled)
                }
            }
            Divider()
            if let crop = proof.displayed?.crop {
                Text("Visible region").font(.headline)
                LabeledContent("From left", value: "\(crop.x.formatted()) px")
                LabeledContent("From top", value: "\(crop.y.formatted()) px")
                LabeledContent("Area", value: "\(crop.width.formatted()) × \(crop.height.formatted()) px")
                Divider()
            }
            Text("Usage").font(.headline)
            LabeledContent("Terrain frames", value: usage.frames.formatted())
            LabeledContent("Tiles", value: "\(usage.tiles) · \(usage.tileSide) px")
            LabeledContent("Peak reserved", value: bytes(usage.peakMemoryBytes))
                .help("Peak memory reserved by this proof operation. Other app memory is excluded.")
            LabeledContent("Private storage", value: bytes(usage.diskBytes))
            Text("Back to Draft releases the temporary page.").foregroundStyle(.secondary)
            Divider()
            Label("Screen colors", systemImage: "display").font(.headline)
            Text("Trim area in sRGB. No bleed, press simulation or separations. Text and linework remain editable in the project.")
            Text("Export renders the full page again. Check Final and PDF/X blockers in Preflight.").foregroundStyle(.secondary)
        }
        .monospacedDigit().fixedSize(horizontal: false, vertical: true)
        .frame(maxWidth: .infinity, alignment: .leading).padding(16)
    }

    private func bytes(_ count: UInt64) -> String {
        (Double(count) / 1_048_576).formatted(.number.precision(.fractionLength(1))) + " MiB"
    }
}
