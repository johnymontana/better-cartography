// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import CartoEngine
import SwiftUI

/// A finding is addressed by its source IDs, independently of its order
/// in the report and of the evidence fingerprint that governs acceptance.
struct TerrainFindingLink: Equatable, Sendable {
    enum Action: String, Sendable {
        case source = "repair_source"
        case cameras = "compare_cameras"
        case lettering = "review_labels"
        case routes = "inspect_routes"
        case resolution = "review_resolution"
        case rights = "review_rights"
        case effects = "review_effects"

        var title: String {
            switch self {
            case .source, .rights: "Open 3D Scene"
            case .cameras: "Compare Cameras…"
            case .lettering: "Review Label…"
            case .routes: "Inspect Routes…"
            case .resolution, .effects: "Show Frame Inspector"
            }
        }
    }

    let action: Action
    let sceneID: String?
    let layerID: String?
    let featureID: String?
    let labelID: String?
}

extension PrintFinding {
    var previewOnly: Bool { evidence["reason"]?.stringValue == "terrain_frame_preview_only" }
    var terrain: Bool { previewOnly || code.hasPrefix("TERRAIN-") }

    var terrainLink: TerrainFindingLink? {
        guard terrain, target.artID != nil, target.pageID != nil,
              let value = evidence["action"]?.stringValue,
              let action = TerrainFindingLink.Action(rawValue: value) else { return nil }
        return TerrainFindingLink(action: action, sceneID: evidence["scene_id"]?.stringValue,
                                  layerID: evidence["layer_id"]?.stringValue,
                                  featureID: evidence["feature_id"]?.stringValue,
                                  labelID: evidence["label_id"]?.stringValue)
    }

    var shortTitle: String {
        if previewOnly { return "Draft terrain" }
        switch code {
        case "TERRAIN-01": return "Terrain source"
        case "TERRAIN-02": return "Required anchor"
        case "TERRAIN-03": return "Terrain label"
        case "TERRAIN-04": return "Route gap"
        case "TERRAIN-05": return "Terrain resolution"
        case "TERRAIN-06": return "Usage rights"
        case "TERRAIN-07": return "Effects"
        default: return code
        }
    }

    var resolutionText: String? {
        guard code == "TERRAIN-05",
              let effective = evidence["effective_ppi"]?.arrayValue?.compactMap(\.doubleValue).min() else { return nil }
        func ppi(_ value: Double) -> String { value.formatted(.number.precision(.fractionLength(0...1))) + " ppi" }
        let source = evidence["source_ppi"]?.doubleValue.map { " · \(ppi($0)) source" } ?? ""
        return "\(ppi(effective)) effective" + source
    }
}

extension PrintPreflightReport {
    var hasTerrain: Bool { findings.contains(where: \.terrain) }
}

struct TerrainDraftBadge: View {
    var body: some View {
        Label("Draft · Terrain", systemImage: "mountain.2")
            .font(.callout.weight(.semibold)).foregroundStyle(.primary)
            .padding(.horizontal, 10).padding(.vertical, 5)
            .background(.regularMaterial, in: Capsule())
            .accessibilityLabel("Draft terrain preview. Final output is blocked.")
            .allowsHitTesting(false)
    }
}

struct TerrainPreflightSummary: View {
    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Label("Draft only", systemImage: "doc.badge.clock").font(.headline)
            Text("You can save the project and inspect terrain at 300 ppi in Proof Room. Terrain frames still block Final and PDF/X output.")
                .font(.callout).fixedSize(horizontal: false, vertical: true)
        }
        .accessibilityElement(children: .combine)
    }
}

struct TerrainFindingDetail: View {
    let finding: PrintFinding

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            Text(finding.shortTitle).fontWeight(.semibold)
            if let resolution = finding.resolutionText {
                Text(resolution).monospacedDigit().foregroundStyle(.secondary)
            }
            Text(finding.message).textSelection(.enabled)
            if finding.terrainLink?.action == .rights,
               let credits = finding.evidence["credits"]?.arrayValue?.compactMap(\.stringValue), !credits.isEmpty {
                Text(credits.joined(separator: "\n")).textSelection(.enabled).foregroundStyle(.secondary)
            }
        }
        .fixedSize(horizontal: false, vertical: true)
    }
}

extension LayoutWorkspaceModel {
    /// Follow an explicit action only for the same reviewed document and
    /// revision. Locating artwork alone must never enter a camera edit.
    func followTerrainFinding(_ finding: PrintFinding, revision: UInt64, incarnation: String) {
        guard let link = finding.terrainLink, let art = finding.target.artID,
              let page = finding.target.pageID, isShown, canSwitchSheet,
              session() == incarnation, document.engine.revision() == revision,
              pages.contains(where: { $0.id == page }) else {
            refuse("The page changed or has pending edits. Finish them and run preflight again.")
            return
        }
        locatePreflight(finding.target)
        guard selectedPage?.id == page, selectedTerrainItem?.id == art, let info = terrainInfo(art),
              info.revision == revision, link.sceneID == nil || link.sceneID == info.sceneId else {
            refuse("This terrain frame has changed. Run preflight again.")
            return
        }
        switch link.action {
        case .lettering:
            reviewLettering(labelID: link.labelID)
        case .cameras, .routes:
            let route = link.action == .routes
            requireFeatures(route ? .routes : .cameras)
            if let id = link.featureID { terrainReview?.inspectFinding(id, in: self) }
        case .source, .rights:
            guard let host = studioPrintWindow else { return }
            host.showScenes()
            guard host.isSceneVisible, let scenes = host.sceneModel else { return }
            scenes.selection = info.sceneId
        case .resolution, .effects:
            guard selectInspectorTab(.layout), let host = studioPrintWindow else { return }
            if host.studio.mode == .drawing {
                if host.overlay != .inspector { host.toggleInspector(nil) }
            } else { host.presentLayoutInspector() }
        }
    }
}
