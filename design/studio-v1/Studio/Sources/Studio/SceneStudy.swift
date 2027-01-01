import Observation
import SwiftUI
import WebKit

// Only the presentation is shared with the map. The scene study owns its own
// camera, draft, history and simulated deliveries for the lifetime of this app.
@MainActor @Observable final class SceneStudy {
  enum Action: String { case map, undo, redo, escape, stop, reset, new, publish, zoomIn, zoomOut, fit }
  enum Status { case loading, ready, failed }

  private(set) var presented = false
  var confirmingReset = false
  private(set) var room: Room = .workbench
  fileprivate(set) var status: Status = .loading
  private(set) var browser: WKWebView?
  var available: Bool { presented && status == .ready }

  func open() {
    presented = true
    if browser == nil { load() }
  }

  func requestMap() {
    // Respect the scene's open sheet and keep Stop reachable during a simulated build.
    // A loading or failed web view has no working bridge and must allow a direct exit.
    if available { send(.map) } else { close() }
  }

  private func close() {
    guard presented, !confirmingReset else { return }
    if let window = browser?.window, !window.makeFirstResponder(nil) { return }
    presented = false
  }

  func load() {
    status = .loading
    guard let file = Assets.bundle.url(forResource: "scenes", withExtension: "html"),
      var parts = URLComponents(url: file, resolvingAgainstBaseURL: false)
    else { status = .failed; return }
    parts.fragment = "native"
    guard let page = parts.url else { status = .failed; return }

    let config = WKWebViewConfiguration()
    config.websiteDataStore = .nonPersistent()
    let bridge = SceneBridge()
    bridge.study = self
    config.userContentController.add(bridge, name: "studio")
    let view = WKWebView(frame: .zero, configuration: config)
    view.navigationDelegate = bridge
    browser = view
    room = .workbench
    view.loadFileURL(page, allowingReadAccessTo: file.deletingLastPathComponent())
  }

  func select(_ destination: Room) {
    guard available else { return }
    // The study can refuse a change during a draft. Only its reply moves the picker.
    browser?.evaluateJavaScript("window.studioMode('\(destination.sceneKey)')")
  }

  func send(_ action: Action) {
    guard available else { return }
    browser?.evaluateJavaScript("window.studioAction('\(action.rawValue)')")
  }

  fileprivate func receive(_ value: String) {
    if value == "map" {
      close()
    } else if let selected = Room.allCases.first(where: { $0.sceneKey == value }) {
      room = selected
    }
  }
}

private extension Room {
  var sceneKey: String {
    switch self {
    case .workbench: "workbench"
    case .drawing: "drawing"
    case .proof: "proof"
    }
  }
}

// WKUserContentController retains the handler. Keep its back-reference weak.
@MainActor private final class SceneBridge: NSObject, WKScriptMessageHandler, WKNavigationDelegate {
  weak var study: SceneStudy?

  func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
    guard message.frameInfo.isMainFrame, message.webView === study?.browser,
      let value = message.body as? String else { return }
    study?.receive(value)
  }

  func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
    webView.evaluateJavaScript(
      "typeof window.studioMode === 'function' && typeof window.studioAction === 'function'"
    ) { [weak study, weak webView] result, _ in
      guard let study, let webView, webView === study.browser else { return }
      study.status = (result as? Bool) == true ? .ready : .failed
    }
  }

  func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
    failed(webView)
  }

  func webView(
    _ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error
  ) {
    failed(webView)
  }

  func webViewWebContentProcessDidTerminate(_ webView: WKWebView) { failed(webView) }

  private func failed(_ webView: WKWebView) {
    if webView === study?.browser { study?.status = .failed }
  }
}

struct SceneCanvas: View {
  @Bindable var study: SceneStudy

  var body: some View {
    content.confirmationDialog(
      "Start over with the original 3D scene?", isPresented: $study.confirmingReset,
      titleVisibility: .visible
    ) {
      Button("Reset scene", role: .destructive) { study.send(.reset) }
      Button("Cancel", role: .cancel) {}
    } message: {
      Text("This clears the scene study’s changes and history. The map study stays intact.")
    }
  }

  @ViewBuilder private var content: some View {
    switch study.status {
    case .failed:
      ContentUnavailableView {
        Label("Couldn’t open the scene study", systemImage: "mountain.2")
      } description: {
        Text("Check the bundled scene files. Reloading restarts this sample.")
      } actions: {
        Button("Reload Scene") { study.load() }
      }
    case .loading, .ready:
      if let browser = study.browser {
        SceneBrowser(view: browser)
          .allowsHitTesting(study.available)
          .overlay {
            if study.status == .loading { ProgressView("Opening 3D scene…") }
          }
          .task(id: study.status) {
            await Task.yield()
            if !Task.isCancelled && study.available { browser.window?.makeFirstResponder(browser) }
          }
      }
    }
  }
}

private struct SceneBrowser: NSViewRepresentable {
  let view: WKWebView
  func makeNSView(context: Context) -> WKWebView { view }
  func updateNSView(_ nsView: WKWebView, context: Context) {}
}
