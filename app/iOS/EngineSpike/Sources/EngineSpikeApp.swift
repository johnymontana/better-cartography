// Better Cartography — proprietary, see app/LICENSE.
//
// The smallest iOS app that shows the engine rendering: it initialises the
// engine's bundled runtime, copies a bundled sample package into Documents,
// opens the copy and draws it into an MTKView through
// `Engine.renderIntoTexture`. A spike, not the product's iPad or iPhone app.
import SwiftUI

/// Which engine this build talks to. `carto-ffi` is the Rust engine through
/// the CartoEngine package. `host-only-stub` is the stand-in of
/// `HostOnly/HostOnlyEngine.swift`, built by the EngineSpikeHostOnly target
/// to exercise this host code where no iOS engine library exists; it proves
/// nothing about the engine and never prints `SPIKE first-frame ok`.
#if SPIKE_HOST_ONLY
let engineLinkKind = "host-only-stub"
#else
let engineLinkKind = "carto-ffi"
#endif

@main
struct EngineSpikeApp: App {
    @State private var model: SpikeModel

    init() {
        _ = SpikeClock.start
        let model = SpikeModel(arguments: .parse())
        // The engine's runtime is initialised here, before any view exists.
        model.start()
        _model = State(initialValue: model)
    }

    var body: some Scene {
        WindowGroup {
            ContentView(model: model)
        }
    }
}

struct ContentView: View {
    let model: SpikeModel

    var body: some View {
        ZStack(alignment: .topLeading) {
            if let document = model.document {
                MapCanvas(document: document, model: model, request: model.extentRequest)
                    .ignoresSafeArea()
            } else {
                Color(white: 0.16).ignoresSafeArea()
            }
            VStack(alignment: .leading, spacing: 8) {
                StatusOverlay(model: model)
                    .allowsHitTesting(false)
                if model.document != nil {
                    HStack(spacing: 8) {
                        Button("Home") { model.showHome() }
                        Button("Fit data") { model.showData() }
                            .disabled(model.dataExtent == nil)
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.small)
                }
            }
            .padding(8)
        }
    }
}

/// The status label. It states what the model knows and nothing else; a
/// failure is shown in red and stays.
struct StatusOverlay: View {
    let model: SpikeModel

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(model.headline).bold()
            Text("runtime: \(model.runtimeLine)")
            Text("sample: \(model.sampleLine)")
            if let line = model.documentLine { Text("document: \(line)") }
            if let line = model.probeLine { Text("probe: \(line)") }
            if model.document != nil {
                Text("frame: \(model.frameLine)")
                if let line = model.extentLine { Text("extent: \(line)") }
            }
            ForEach(model.terrainLines, id: \.self) { Text("terrain: \($0)") }
            ForEach(model.warningLines.prefix(4), id: \.self) { Text("warning: \($0)") }
            if model.warningLines.count > 4 { Text("warning: and \(model.warningLines.count - 4) more") }
            if let error = model.errorLine {
                Text("ERROR: \(error)")
                    .bold()
                    .foregroundStyle(Color(red: 1, green: 0.45, blue: 0.4))
            }
        }
        .font(.system(size: 11, design: .monospaced))
        .foregroundStyle(.white)
        .padding(8)
        .frame(maxWidth: 560, alignment: .leading)
        .background(.black.opacity(0.68), in: RoundedRectangle(cornerRadius: 8))
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("spike-status")
    }
}
