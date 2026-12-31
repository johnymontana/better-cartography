// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import ImageIO
import Observation

/// Trim and crop coordinates are always on the original output lattice.
/// Only the bounded display image changes with the viewport.
struct TerrainProofCrop: Equatable, Sendable {
    enum Scale: String, CaseIterable {
        case fit = "Fit", physical = "Actual Size", pixels = "100%"
    }

    let scale: Scale
    let x, y, width, height, outputWidth, outputHeight: UInt32
    let size: CGSize

    init?(usage: TerrainProofUsage, scale: Scale, center: CGPoint, viewport: CGSize,
          backing: Double, pointsPerInch: Double?) {
        guard usage.width > 0, usage.height > 0, usage.dpi > 0,
              center.x.isFinite, center.y.isFinite, backing.isFinite, backing > 0,
              viewport.width.isFinite, viewport.height.isFinite,
              viewport.width >= 1, viewport.height >= 1 else { return nil }
        self.scale = scale
        let w = Double(usage.width), h = Double(usage.height)
        let pointsPerPixel: Double
        switch scale {
        case .fit: pointsPerPixel = min(viewport.width / w, viewport.height / h)
        case .pixels: pointsPerPixel = 1 / backing
        case .physical:
            guard let pointsPerInch, pointsPerInch.isFinite, pointsPerInch > 0 else { return nil }
            pointsPerPixel = pointsPerInch / Double(usage.dpi)
        }
        // Keep exact device pixels for 100%. On larger screens limit the
        // inspection window itself instead of stretching a smaller crop.
        let samples = min(1, backing * pointsPerPixel)
        var cw = scale == .fit ? w : min(w, max(1, floor(viewport.width / pointsPerPixel)))
        var ch = scale == .fit ? h : min(h, max(1, floor(viewport.height / pointsPerPixel)))
        let limit = min(1, 2048 / (cw * samples), 2048 / (ch * samples),
                        sqrt(2_097_152 / (cw * ch * samples * samples)))
        if scale != .fit {
            cw = max(1, floor(cw * limit))
            ch = max(1, floor(ch * limit))
        }
        let ratio = scale == .fit ? samples * limit : samples
        width = UInt32(cw)
        height = UInt32(ch)
        x = UInt32(min(w - cw, max(0, (center.x - cw / 2).rounded())))
        y = UInt32(min(h - ch, max(0, (center.y - ch / 2).rounded())))
        outputWidth = UInt32(max(1, min(2048, floor(cw * ratio))))
        outputHeight = UInt32(max(1, min(2048, floor(ch * ratio), floor(2_097_152 / Double(outputWidth)))))
        size = CGSize(width: cw * pointsPerPixel, height: ch * pointsPerPixel)
    }

    func position(_ point: CGPoint) -> CGPoint {
        CGPoint(x: Double(x) + point.x * Double(width) / size.width,
                y: Double(y) + point.y * Double(height) / size.height)
    }

    func pan(_ delta: CGSize) -> CGPoint {
        position(CGPoint(x: size.width / 2 - delta.width, y: size.height / 2 - delta.height))
    }
}

/// Keep the spool, its grant, and PNG decoding off the main actor. Serialize
/// reads across Stop, resize and replacement, even if an older task is late.
private actor TerrainProofWorker {
    private var retained: (UUID, TerrainPageProof, TerrainOperationControl)?

    func prepare(_ key: LayoutPageTerrain.Key, ticket: UUID, engine: Engine, tileSide: UInt32,
                 control: TerrainOperationControl) throws -> TerrainProofUsage {
        try Task.checkCancellation()
        retained = nil
        let proof = try engine.prepareTerrainProof(pageId: key.page, expectedRevision: key.revision,
                                                   dpi: 300, tileSide: tileSide, control: control)
        try Task.checkCancellation()
        let usage = proof.usage()
        guard usage.revision == key.revision, usage.dpi == 300, usage.width > 0, usage.height > 0 else {
            throw EngineError.Failed(message: "The prepared page does not match this 300 ppi review.")
        }
        retained = (ticket, proof, control)
        return usage
    }

    func read(_ crop: TerrainProofCrop, ticket: UUID, engine: Engine) throws -> (CGImage, TerrainProofUsage) {
        try Task.checkCancellation()
        guard let retained, retained.0 == ticket else { throw CancellationError() }
        let png = try engine.readTerrainProof(proof: retained.1, x: crop.x, y: crop.y,
                                              width: crop.width, height: crop.height,
                                              outputWidth: crop.outputWidth, outputHeight: crop.outputHeight)
        try Task.checkCancellation()
        let options = [kCGImageSourceShouldCacheImmediately: true] as CFDictionary
        guard let source = CGImageSourceCreateWithData(png as CFData, nil),
              let image = CGImageSourceCreateImageAtIndex(source, 0, options),
              image.width == Int(crop.outputWidth), image.height == Int(crop.outputHeight),
              let space = CGColorSpace(name: CGColorSpace.sRGB),
              let result = image.copy(colorSpace: space) else { throw CocoaError(.fileReadCorruptFile) }
        return (result, retained.1.usage())
    }

    func release(_ ticket: UUID) {
        if retained?.0 == ticket { retained = nil }
    }
}

@MainActor @Observable
final class StudioTerrainProof {
    private let worker = TerrainProofWorker()
    @ObservationIgnored private var ticket = UUID()
    @ObservationIgnored private var request = UUID()
    @ObservationIgnored private var control: TerrainOperationControl?
    @ObservationIgnored private var task: Task<Void, Never>?
    @ObservationIgnored private(set) var release: Task<Void, Never>?
    private(set) var key: LayoutPageTerrain.Key?
    private(set) var usage: TerrainProofUsage?
    private(set) var displayed: (crop: TerrainProofCrop, image: CGImage)?
    private(set) var problem: String?
    private(set) var stopping = false
    private(set) var stopped = false
    private(set) var center = CGPoint.zero
    var scale = TerrainProofCrop.Scale.fit

    var open: Bool { key != nil }

    func inspect(_ point: CGPoint) {
        guard let usage, point.x.isFinite, point.y.isFinite else { return }
        center = CGPoint(x: min(Double(usage.width), max(0, point.x)),
                         y: min(Double(usage.height), max(0, point.y)))
        if scale == .fit { scale = .pixels }
    }

    func prepare(pageID: String, engine: Engine, tileSide: UInt32 = 1024) {
        close()
        let owner = engine.documentLifecycleControl()
        guard !owner.isClosed() else { return }
        let key = LayoutPageTerrain.Key(page: pageID, revision: engine.revision(), incarnation: owner.incarnationId())
        self.key = key
        let operation: TerrainOperationControl
        do { operation = try TerrainOperationControl.forTerrainProof() }
        catch { problem = tableErrorMessage(error); return }
        control = operation
        let ticket = self.ticket
        task = Task { [weak self, worker] in
            do {
                let usage = try await worker.prepare(key, ticket: ticket, engine: engine, tileSide: tileSide, control: operation)
                guard let self, ticket == self.ticket else { await worker.release(ticket); return }
                guard key.matches(engine) else { changed(); return }
                self.usage = usage
                self.center = CGPoint(x: Double(usage.width) / 2, y: Double(usage.height) / 2)
            } catch {
                guard let self, ticket == self.ticket else { return }
                fail(key.matches(engine) ? tableErrorMessage(error) : Self.stale)
            }
        }
    }

    func read(_ crop: TerrainProofCrop, engine: Engine) async {
        guard let key, usage != nil, !Task.isCancelled else { return }
        guard key.matches(engine) else { changed(); return }
        let ticket = self.ticket, request = UUID()
        self.request = request
        guard displayed?.crop != crop else { return }
        do {
            try await Task.sleep(for: .milliseconds(70))
            guard ticket == self.ticket, request == self.request else { return }
            let (image, usage) = try await worker.read(crop, ticket: ticket, engine: engine)
            guard ticket == self.ticket, request == self.request, !Task.isCancelled else { return }
            guard key.matches(engine) else { changed(); return }
            self.usage = usage
            displayed = (crop, image)
        } catch {
            guard ticket == self.ticket, request == self.request, !Task.isCancelled else { return }
            fail(key.matches(engine) ? tableErrorMessage(error) : Self.stale)
        }
    }

    private static let stale = "The document changed. Prepare this page again to review the current revision."
    func changed() {
        if open { fail(Self.stale) }
    }

    private func fail(_ text: String) {
        discard()
        problem = text
    }

    /// Invalidate presentation immediately. Report Stop complete only after
    /// an in-flight native call has returned and the worker drops the spool.
    func stop() {
        guard open, !stopping, !stopped, problem == nil else { return }
        discard(stopping: true)
    }

    func close() {
        guard open else { return }
        discard()
        key = nil
        scale = .fit
    }

    private func discard(stopping: Bool = false) {
        let previous = ticket
        ticket = UUID()
        let next = ticket
        control?.cancel()
        task?.cancel()
        task = nil
        control = nil
        displayed = nil
        usage = nil
        problem = nil
        self.stopping = stopping
        stopped = false
        release = Task { [weak self, worker] in
            await worker.release(previous)
            if stopping, let self, self.ticket == next {
                self.stopping = false
                self.stopped = true
            }
        }
    }
}
