// Better Cartography — proprietary, see app/LICENSE.
#if !SPIKE_HOST_ONLY
import CartoEngine
#endif
import Foundation

/// `--probe`: a few engine calls on the opened document, one line each
/// (`SPIKE probe <name> ok|FAIL <detail>`), before the first frame. The FFI
/// exposes no free SQL, so the spatial checks go through the calls that hand
/// a caller's SQL to DuckDB: the field calculator's expression check and the
/// attribute table's filter.
enum EngineProbe {
    struct Check: Sendable {
        let name: String
        let ok: Bool
        let detail: String
    }

    static func run(_ document: OpenedDocument) -> [Check] {
        let engine = document.engine
        var checks: [Check] = []
        func check(_ name: String, _ body: () throws -> String) {
            do {
                checks.append(Check(name: name, ok: true, detail: try body()))
            } catch let refusal as Refusal {
                checks.append(Check(name: name, ok: false, detail: refusal.text))
            } catch {
                checks.append(Check(name: name, ok: false, detail: engineMessage(error)))
            }
        }

        // DuckDB opened the package's database: a vector layer's table answers.
        var table: (layer: LayerSummary, schema: LayerSchema)?
        check("duckdb-open") {
            var refusals: [String] = []
            for layer in document.layers {
                do {
                    let schema = try engine.describeLayer(layerId: layer.id)
                    table = (layer, schema)
                    return "layer \(layer.name): table \(schema.table), \(schema.rowCount) rows, "
                        + "geometry \(schema.geometryColumn) \(schema.geometryType ?? "?") \(schema.crs)"
                } catch {
                    refusals.append("\(layer.name): \(engineMessage(error))")
                }
            }
            throw Refusal(text: document.layers.isEmpty
                ? "the document has no layers"
                : "no layer has a table: " + refusals.joined(separator: "; "))
        }

        // The spatial extension is present: DuckDB binds a spatial function.
        check("spatial-bind") {
            guard let table else { throw Refusal(text: "skipped: no vector table") }
            let expression = "ST_AsText(ST_Point(1, 2))"
            if let objection = try engine.checkColumnExpr(layerId: table.layer.id, expr: expression) {
                throw Refusal(text: "\(expression): \(objection)")
            }
            return "\(expression) accepted"
        }

        // It runs and returns the right value: the filter is true for every
        // row when the text is `POINT (1 2)` and for none otherwise.
        check("spatial-exec") {
            guard let table else { throw Refusal(text: "skipped: no vector table") }
            func count(_ filter: String) throws -> Int64 {
                try engine.queryTable(layerId: table.layer.id,
                                      query: TableQuery(offset: 0, limit: 1, sort: nil, filter: filter)).total
            }
            let equal = try count("ST_AsText(ST_Point(1, 2)) = 'POINT (1 2)'")
            let different = try count("ST_AsText(ST_Point(1, 2)) <> 'POINT (1 2)'")
            guard equal == table.schema.rowCount, different == 0 else {
                throw Refusal(text: "ST_AsText(ST_Point(1, 2)) = 'POINT (1 2)' matched \(equal) of "
                    + "\(table.schema.rowCount) rows and <> matched \(different)")
            }
            return "ST_AsText(ST_Point(1, 2)) = 'POINT (1 2)' for \(equal) of \(table.schema.rowCount) rows"
        }

        // A spatial function reads the stored geometry column.
        check("spatial-geometry") {
            guard let table else { throw Refusal(text: "skipped: no vector table") }
            let column = "\"" + table.schema.geometryColumn.replacingOccurrences(of: "\"", with: "\"\"") + "\""
            let filter = "ST_XMin(\(column)) <= ST_XMax(\(column))"
            let matched = try engine.queryTable(
                layerId: table.layer.id, query: TableQuery(offset: 0, limit: 1, sort: nil, filter: filter)).total
            guard matched > 0 else { throw Refusal(text: "\(filter) matched 0 of \(table.schema.rowCount) rows") }
            return "\(filter) for \(matched) of \(table.schema.rowCount) rows"
        }

        check("layers") {
            guard !document.layers.isEmpty else { throw Refusal(text: "the document has no layers") }
            let rows = document.layers.map { "\($0.name) (\($0.kind)\($0.visible ? "" : ", hidden"))" }
            return "\(document.layers.count): " + rows.joined(separator: ", ")
        }

        check("view") {
            let data = switch document.dataExtent {
            case .success(let extent?): extent.text
            case .success(nil): "none"
            case .failure(let failure): "unavailable (\(failure.description))"
            }
            return "crs \(document.crs); view \(document.home.text); data \(data)"
        }

        check("terrain-layers") {
            switch document.hasTerrain {
            case .success(let present): return present ? "the document has terrain" : "no terrain layer"
            case .failure(let failure): throw Refusal(text: failure.description)
            }
        }

        // The report covers page artwork text only; map labels are not
        // listed, so a map without pages reports no fonts. It still shows
        // that the engine's font resolution answers on this platform.
        check("fonts") {
            let json = try engine.fontsReport()
            guard let report = try JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any],
                  let fonts = report["fonts"] as? [[String: Any]]
            else { throw Refusal(text: "unexpected font report: \(json.prefix(200))") }
            let texts = report["text_count"] as? Int ?? 0
            let rows = fonts.prefix(4).map { font -> String in
                let family = (font["requested"] as? [String: Any])?["family"] as? String ?? "?"
                let resolved = font["resolved_family"] as? String ?? "none"
                let status = font["status"] as? String ?? "?"
                return "\(family) → \(resolved) (\(status))"
            }
            return "\(fonts.count) requested fonts over \(texts) page texts"
                + (rows.isEmpty ? "" : ": " + rows.joined(separator: ", "))
        }

        return checks
    }

    private struct Refusal: Error {
        let text: String
    }
}
