// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

/// The inspector of one selected placed image (#874; board 18's inspector,
/// callout 8, with the frame inspector's layout, #847): the image's box on
/// the page in the workspace's unit (W and H keep the crop's aspect), its
/// crop in source pixels with Crop Image (crop mode's handles on the page)
/// and Reset Crop, and what the engine reports of it: the effective
/// resolution on the page, the pixel size, the asset's name and sha256, the
/// file it was placed from and the ICC profile it carries (recorded only: colour management is M5-24's). Each accepted
/// value is one engine undo step (`art.node.set` for the box,
/// `art.image.set` for the crop).
@MainActor
struct LayoutImageInspector: View {
    @Bindable var model: LayoutWorkspaceModel
    let image: LayoutImageRecord

    var body: some View {
        Group {
            Section {
                LabeledContent {
                    Text("Image").foregroundStyle(.secondary)
                } label: {
                    Label("\(image.name) · \(image.ppiText)", systemImage: "photo")
                        .font(.headline)
                }
                .accessibilityElement(children: .combine)
                if image.locked {
                    Label("Locked: unlock it to edit the image.", systemImage: "lock")
                        .font(.callout).foregroundStyle(.secondary)
                }
                if !image.assetPresent {
                    Label("The package has no asset “\(image.asset)”: the page shows the box without its pixels.",
                          systemImage: "exclamationmark.triangle")
                        .font(.callout).foregroundStyle(.orange)
                }
            }
            Section("Frame") {
                length("X", image.x, action: "Move Image") { .x($0, of: image) }
                length("Y", image.y, action: "Move Image") { .y($0, of: image) }
                length("W", image.sizePt.first ?? image.width, action: "Resize Image") { .width($0, of: image) }
                length("H", image.sizePt.last ?? image.height, action: "Resize Image") { .height($0, of: image) }
            }
            Section {
                ForEach(Array(["X", "Y", "W", "H"].enumerated()), id: \.offset) { index, title in
                    LabeledContent(title) {
                        HStack(spacing: 4) {
                            LayoutCommitField(text: image.cropPx.indices.contains(index)
                                              ? LayoutImageRecord.formatPixels(image.cropPx[index]) : "",
                                              accessibilityName: "Crop \(title) in pixels",
                                              commit: { model.commitCropField(image.id, index: index, text: $0) },
                                              session: model.session)
                            .frame(minWidth: 70, maxWidth: 110)
                            .id("\(image.id)-crop-\(index)")
                            Text("px").foregroundStyle(.secondary).accessibilityHidden(true)
                                .frame(width: 20, alignment: .leading)
                        }
                    }
                }
                HStack {
                    if model.activeCrop?.artID == image.id {
                        Button("Done Cropping") { model.exitCrop() }
                            .help("Leave crop mode (Escape)")
                    } else {
                        Button("Crop Image") { model.enterCrop(image.id) }
                            .disabled(!image.isAxisAligned)
                            .help(image.isAxisAligned
                                  ? "Show crop handles on the page (or double-click the image)"
                                  : "Crop handles need an image that is not rotated or flipped; type the crop above")
                    }
                    Button("Reset Crop") { model.resetCrop(image.id) }
                        .help("Show the whole image at its current scale")
                }
            } header: {
                Text("Crop")
            } footer: {
                Text("Cropping keeps the pixels' size and place on the page: the frame follows the crop.")
                    .font(.caption)
            }
            Section("Image") {
                LabeledContent("Effective resolution") {
                    HStack(spacing: 4) {
                        if image.isLowResolution {
                            Image(systemName: "exclamationmark.triangle").foregroundStyle(.orange)
                                .accessibilityLabel("Low resolution")
                        }
                        Text(image.ppiText)
                    }
                }
                .help("Source pixels per inch on the page; under \(Int(LayoutImageRecord.lowPpi)) ppi prints visibly soft")
                LabeledContent("Pixels", value: image.pixelsText)
                LabeledContent("Asset", value: image.asset)
                LabeledContent("SHA-256") {
                    Text(String(image.sha256.prefix(12)) + "…")
                        .font(.body.monospaced())
                        .textSelection(.enabled)
                        .help(image.sha256)
                        .accessibilityLabel("SHA-256 \(image.sha256)")
                }
                LabeledContent("Placed from", value: image.sourceName)
                LabeledContent("Profile", value: image.profile ?? "None")
                    .help("The ICC profile the file carries, recorded only: the image is drawn without colour management for now.")
            }
        }
        .disabled(image.locked)
    }

    /// Fields are keyed by the image: selecting another image rebuilds
    /// them, so a draft typed for one never reaches the next.
    private func length(_ title: String, _ points: Double, action: String,
                        _ patch: @escaping (Double) -> LayoutImageBoxPatch) -> some View {
        LayoutLengthField(title: title, points: points, unit: model.unit,
                          commit: { model.setImageBox(image.id, patch($0), actionName: action) },
                          session: model.session, invalid: { _ = model.length($0, title: title) })
        .id("\(image.id)-\(title)")
    }
}
