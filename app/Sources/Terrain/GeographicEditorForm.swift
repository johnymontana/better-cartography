// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

struct GeographicEditorForm: View {
    @Bindable var model: GeographicEditorModel
    private func draft<T: Equatable>(_ field: Binding<T>) -> Binding<T> {
        Binding(get: { field.wrappedValue }, set: {
            guard field.wrappedValue != $0 else { return }
            model.invalidate(); field.wrappedValue = $0
        })
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Picker("Editable layer", selection: Binding(get: { model.layer }, set: { model.choose($0) })) {
                Text("New local copy").tag("")
                ForEach(model.layers) { fork in
                    Text(model.document.state.layers.first { $0.id == fork.id }?.name ?? fork.id).tag(fork.id)
                }
            }
            Button("Reload Sources and Discard Draft") { model.reload(model.layer) }
            if let fork = model.current {
                Text("Source coordinates · \(fork.crs.text)").textSelection(.enabled)
                if let incoming = fork.incoming {
                    Text("Incoming source · \(incoming.source_added) added · \(incoming.source_changed) changed · \(incoming.source_removed) removed · \(incoming.conflicts) conflicts")
                }
                inspect(fork)
                Divider()
                Picker("Edit", selection: draft($model.operation)) {
                    ForEach(GeographicChoice.allCases.filter { choice in
                        fork.incoming == nil ? ![.resolve, .discard].contains(choice) : [.resolve, .discard].contains(choice)
                    }, id: \.self) { Text($0.rawValue).tag($0) }
                }
                editFields
            } else {
                Picker("Original source", selection: Binding(get: { model.source }, set: { model.selectSource($0) })) {
                    if model.source.isEmpty { Text("Choose a vector layer").tag("") }
                    ForEach(model.candidates, id: \.id) { Text($0.name).tag($0.id) }
                }
                Picker("Stable source identifier", selection: draft($model.key)) {
                    if model.key.isEmpty { Text("Choose a field").tag("") }
                    ForEach(model.keys, id: \.self) { Text($0).tag($0) }
                }
                TextField("Name of editable copy", text: draft($model.name))
            }
            Button(model.layer.isEmpty ? "Prepare Editable Copy" : "Prepare Change") { model.prepare() }
                .disabled(model.io.isLoading || model.document.isLocked || (model.layer.isEmpty && model.key.isEmpty))
            if model.io.isLoading { Button("Stop") { model.invalidate() } }
            if let review = model.review {
                Text("Review geographic change").font(.headline)
                if !review.affected.isEmpty { Text(review.affected.joined(separator: ", ")).lineLimit(4).textSelection(.enabled) }
                if let i = review.fork.incoming {
                    Text("\(i.source_added) added · \(i.source_removed) removed · \(i.source_changed) changed · \(i.conflicts) require a decision")
                }
                Button("Apply Reviewed Change") { model.accept() }.disabled(model.document.isLocked)
                Button("Discard Preview") { model.invalidate() }
            }
            if !model.message.isEmpty { Text(model.message).textSelection(.enabled) }
        }.frame(width: 350, alignment: .leading)
    }
    @ViewBuilder private func inspect(_ fork: GeographicLayerInfo) -> some View {
        Text("Inspect records").font(.headline)
        Picker("Version", selection: Binding(get: { model.version }, set: {
            model.version = $0; model.inspectConflicts = false; model.read()
        })) {
            Text("Editable copy").tag("local"); Text("Frozen source").tag("base")
            if fork.incoming != nil { Text("Incoming source").tag("incoming") }
        }
        TextField("Filter by original source ID", text: draft($model.sourceFilter))
        HStack {
            Button("Show Records") { model.inspectConflicts = false; model.read() }
            if fork.incoming != nil {
                Button("Show Conflicts") { model.inspectConflicts = true; model.read() }
            }
        }
        if !model.ids.isEmpty {
            ScrollView(.vertical) {
                VStack(alignment: .leading) {
                    ForEach(model.ids, id: \.self) { id in
                        Button(id) { model.selectIdentity(id) }.buttonStyle(.borderless)
                            .accessibilityLabel("Inspect \(id)")
                    }
                }
            }.frame(maxHeight: 110)
        }
        if let next = model.next { Button("Next 50") { model.read(after: next) } }
        if let row = model.record {
            Text(row.id).font(.headline).textSelection(.enabled)
            Text("Source IDs · " + row.source_keys.joined(separator: ", ")).textSelection(.enabled)
            if !row.parents.isEmpty { Text("Parents · " + row.parents.joined(separator: ", ")).textSelection(.enabled) }
            DisclosureGroup("Coordinates and attributes") {
                Text(row.geometry_wkt ?? "No geometry").textSelection(.enabled)
                ForEach(row.attributes.keys.sorted(), id: \.self) { field in
                    Text("\(field) · \(row.attributes[field].flatMap { $0 } ?? "NULL")").textSelection(.enabled)
                }
            }
        }
    }
    @ViewBuilder private var editFields: some View {
        if ![.create,.compare,.resolve,.discard].contains(model.operation) {
            TextField("Local feature ID", text: draft($model.feature))
        }
        if model.operation == .merge { TextField("Second local polygon ID", text: draft($model.second)) }
        if [.move,.insert,.remove,.addRing,.removeRing,.removePart].contains(model.operation) {
            TextField("Part index (multipart)", text: draft($model.part))
        }
        if [.move,.insert,.remove,.removeRing].contains(model.operation) {
            TextField("Ring index (polygon)", text: draft($model.ring))
        }
        if [.move,.insert,.remove,.split].contains(model.operation) {
            TextField(model.operation == .insert ? "Segment index" : "Vertex index", text: draft($model.vertex))
        }
        if model.operation == .move {
            TextField("Source X / longitude", text: draft($model.x))
            TextField("Source Y / latitude", text: draft($model.y))
        }
        if model.operation == .insert { TextField("Fraction along segment", text: draft($model.fraction)) }
        if [.create,.addRing,.addPart].contains(model.operation) {
            TextField("Source geometry WKT", text: draft($model.wkt), axis: .vertical)
        }
        if [.create,.attributes,.merge].contains(model.operation) {
            TextField("Attribute name", text: draft($model.attribute))
            TextField("Attribute value", text: draft($model.value))
            Toggle("Set NULL", isOn: draft($model.isNull))
            Button("Use Attribute Value") { model.setAttribute() }
            ForEach(model.values.keys.sorted(), id: \.self) { key in
                HStack {
                    Text("\(key) · \(model.values[key].flatMap { $0 } ?? "NULL")")
                    Button("Remove") { model.invalidate(); model.values.removeValue(forKey: key) }
                        .accessibilityLabel("Remove draft value for \(key)")
                }
            }
        }
        if model.operation == .resolve {
            TextField("Conflicting original ID", text: draft($model.conflict))
            HStack {
                Button("Keep Local") { model.invalidate(); model.choices[model.conflict] = "keep_local" }
                Button("Use Incoming") { model.invalidate(); model.choices[model.conflict] = "use_incoming" }
            }.disabled(model.conflict.isEmpty)
            ForEach(model.choices.keys.sorted(), id: \.self) { k in
                Text("\(k) · \(model.choices[k] == "keep_local" ? "Keep local" : "Use incoming")")
            }
        }
    }
}
