// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

// WMS/WMTS imagery options in the plan inspector (#348): board 05
// (catalog-fetch, the plan inspector's option rows) with the dimension and
// matrix pickers of a service layer. Thin presentation: the engine's
// descriptor lists what the layer offers, the engine's plan says what was
// resolved (CRS and axis order, image size, storage and why); each change
// plans again through the existing path. Nothing here computes a request.

/// What a plan request asks of a WMS/WMTS layer (`OgcImageryRequest`).
struct CatalogOgcImageryRequest: Codable, Equatable, Sendable {
    var style: String?
    var crs: String?
    var format: String?
    var time: String?
    var elevation: String?
    var resolution: Double?
    var tileMatrixSet: String?
    var tileMatrix: String?
    var transparent: Bool?
    var storage: String?
    var keepPartial = false

    var isEmpty: Bool { self == CatalogOgcImageryRequest() }
}

/// A CRS a layer offers, with its axis order as the authority defines it.
struct CatalogImageryCrs: Codable, Equatable, Sendable {
    var identifier: String
    var code: String
    var axisOrder: String
    var unit: String
}

struct CatalogImageryStyle: Codable, Equatable, Sendable {
    var name: String
    var title: String?
    var isDefault: Bool
}

struct CatalogImageryDimension: Codable, Equatable, Sendable {
    var name: String
    var units: String?
    var `default`: String?
    var extent: String

    /// The listed values (not intervals), for a picker; empty when the
    /// extent is an interval, which takes a typed value.
    var values: [String] {
        extent.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty && !$0.contains("/") }
    }
}

struct CatalogTileMatrixSet: Codable, Equatable, Sendable {
    struct Matrix: Codable, Equatable, Sendable {
        var identifier: String
        var cellSize: Double
    }
    var identifier: String
    var crs: CatalogImageryCrs
    var matrices: [Matrix]?
}

struct CatalogImageryAttribution: Codable, Equatable, Sendable {
    var title: String?
    var url: String?
    var logoUrl: String?
}

/// What a WMS/WMTS layer offers (`service.ogc_imagery` of a descriptor).
struct CatalogOgcImageryLayer: Codable, Equatable, Sendable {
    var layer: String
    var crs: [CatalogImageryCrs]
    var formats: [String]
    var styles: [CatalogImageryStyle]
    var dimensions: [CatalogImageryDimension]
    var tileMatrixSets: [CatalogTileMatrixSet]
    var attribution: CatalogImageryAttribution?
    var accessConstraints: String?
    var fees: String?
}

/// The imagery part of a descriptor's `service`.
struct CatalogServiceImagery: Codable, Equatable, Sendable {
    var serviceUrl: String?
    var collection: String?
    var kind: String
    var version: String
    var ogcImagery: CatalogOgcImageryLayer?
}

struct CatalogImageryStorage: Codable, Equatable, Sendable {
    var mode: String
    var basis: String
}

/// The resolved imagery request of a plan (`OgcImageryPlan`).
struct CatalogOgcImageryPlan: Codable, Equatable, Sendable {
    var kind: String
    var version: String
    var layer: String
    var style: String
    var crs: CatalogImageryCrs
    var format: String
    var transparent: Bool
    var time: String?
    var elevation: String?
    var requestedResolution: Double
    var tileMatrixSet: String?
    var tileMatrix: String?
    var pixelSize: Double
    var width: UInt32
    var height: UInt32
    var requests: UInt64
    var storage: CatalogImageryStorage
    var keepPartial: Bool
}

enum CatalogImageryText {
    static func axis(_ order: String) -> String {
        order == "north_east" ? "north, east" : "east, north"
    }

    static func storage(_ mode: String) -> String {
        mode == "live" ? CatalogText.result("live_service_link", clip: true)
            : CatalogText.result("service_image", clip: true)
    }

    /// The rows the section shows from the engine's plan.
    static func lines(_ plan: CatalogOgcImageryPlan) -> [(title: String, value: String)] {
        var rows: [(title: String, value: String)] = [
            ("CRS", "\(plan.crs.identifier) (\(axis(plan.crs.axisOrder)))"),
            ("Image", "\(plan.width) × \(plan.height) px"),
            ("Storage", storage(plan.storage.mode)),
        ]
        if let set = plan.tileMatrixSet {
            rows.insert(("Tile matrix", "\(set) · \(plan.tileMatrix ?? "—")"), at: 1)
        }
        return rows
    }
}

/// The plan inspector's Imagery section for a WMS/WMTS dataset.
@MainActor
struct CatalogImageryOptionsView: View {
    let layer: CatalogOgcImageryLayer
    let plan: CatalogOgcImageryPlan?
    @Binding var request: CatalogOgcImageryRequest

    var body: some View {
        Section("Image request") {
            LabeledContent("Service layer", value: layer.layer)
            if let fees = layer.fees { LabeledContent("Fees", value: fees) }
            if let terms = layer.accessConstraints {
                Text(terms).font(.caption).foregroundStyle(.secondary)
            }
            Text("A map image has no editable features. Only a stored image can be used offline.")
                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            if !layer.styles.isEmpty {
                Picker("Style", selection: binding(\.style, default: plan?.style ?? "")) {
                    ForEach(layer.styles, id: \.name) { Text($0.title ?? $0.name).tag($0.name) }
                }
            }
            if layer.tileMatrixSets.isEmpty {
                Picker("CRS", selection: binding(\.crs, default: plan?.crs.identifier ?? "")) {
                    ForEach(layer.crs, id: \.identifier) { Text($0.identifier).tag($0.identifier) }
                }
            } else {
                let selected = request.tileMatrixSet ?? plan?.tileMatrixSet ?? ""
                Picker("Tile matrix set", selection: Binding(get: { selected }, set: { value in
                    var updated = request
                    updated.tileMatrixSet = value
                    updated.tileMatrix = nil
                    updated.resolution = nil
                    request = updated
                })) {
                    ForEach(layer.tileMatrixSets, id: \.identifier) {
                        Text("\($0.identifier) · \($0.crs.code)").tag($0.identifier)
                    }
                }
                if let matrices = layer.tileMatrixSets.first(where: { $0.identifier == selected })?.matrices,
                   !matrices.isEmpty {
                    Picker("Matrix", selection: Binding(get: { request.tileMatrix ?? "" }, set: { value in
                        var updated = request
                        updated.tileMatrix = value.isEmpty ? nil : value
                        updated.resolution = nil
                        request = updated
                    })) {
                        Text("Automatic").tag("")
                        ForEach(matrices, id: \.identifier) {
                            Text("\($0.identifier) · \(Self.number($0.cellSize)) units/px").tag($0.identifier)
                        }
                    }
                }
            }
            Picker("Format", selection: binding(\.format, default: plan?.format ?? "")) {
                ForEach(layer.formats, id: \.self) { Text($0).tag($0) }
            }
            ForEach(layer.dimensions, id: \.name) { dimension in
                dimensionRow(dimension)
            }
            LabeledContent("Resolution") {
                TextField("Resolution", value: $request.resolution, format: .number, prompt: Text(plan.map { Self.number($0.requestedResolution) } ?? "auto"))
                    .labelsHidden().multilineTextAlignment(.trailing)
                Text("\(plan?.crs.unit ?? "units")/px").foregroundStyle(.secondary)
            }
            .disabled(request.tileMatrix != nil)
            Picker("Storage", selection: binding(\.storage, default: plan?.storage.mode ?? "materialize")) {
                Text(CatalogImageryText.storage("materialize")).tag("materialize")
                Text(CatalogImageryText.storage("live")).tag("live")
            }
            if let plan {
                Text(plan.storage.basis).font(.caption).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                ForEach(CatalogImageryText.lines(plan), id: \.title) { LabeledContent($0.title, value: $0.value) }
            }
            Toggle("Keep a partial result", isOn: $request.keepPartial)
                .accessibilityHint("Add the image with missing tiles left transparent and named, instead of failing")
        }
    }

    @ViewBuilder private func dimensionRow(_ dimension: CatalogImageryDimension) -> some View {
        let key: WritableKeyPath<CatalogOgcImageryRequest, String?> = dimension.name == "elevation" ? \.elevation : \.time
        let current = dimension.name == "elevation" ? plan?.elevation : plan?.time
        if dimension.name == "time" || dimension.name == "elevation" {
            if dimension.values.isEmpty {
                LabeledContent(dimension.name.capitalized) {
                    TextField(dimension.name.capitalized, text: Binding(
                        get: { request[keyPath: key] ?? "" },
                        set: { request[keyPath: key] = $0.isEmpty ? nil : $0 }),
                              prompt: Text(current ?? dimension.default ?? dimension.extent))
                        .labelsHidden().multilineTextAlignment(.trailing)
                }
            } else {
                Picker(dimension.name.capitalized, selection: binding(key, default: current ?? dimension.default ?? "")) {
                    ForEach(dimension.values, id: \.self) { Text($0).tag($0) }
                }
            }
        }
    }

    private func binding(_ key: WritableKeyPath<CatalogOgcImageryRequest, String?>, default value: String) -> Binding<String> {
        Binding(get: { request[keyPath: key] ?? value },
                set: { request[keyPath: key] = $0 })
    }

    static func number(_ value: Double) -> String {
        value.formatted(.number.precision(.significantDigits(1...6)))
    }
}
