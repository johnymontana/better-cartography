import SwiftUI

// MARK: - Composer

struct ComposerView: View {
    @Bindable var model: ConceptModel
    var focused: FocusState<Bool>.Binding

    private let suggestions = [
        ("Quiet the route", "Make the High Route a little quieter"),
        ("Make it pop", "Make the High Route stand out for print"),
        ("Soften contours", "Let the relief carry the terrain"),
        ("Ease the bend", "Give the pass a gentler bend"),
        ("Find huts & springs", "Find huts, viewpoints and springs along the route"),
        ("How steep?", "How steep is each km of the High Route?"),
    ]

    var body: some View {
        GlassEffectContainer(spacing: 10) {
            VStack(spacing: 10) {
                if focused.wrappedValue && model.composerText.isEmpty && !model.isBusy && model.proposal == nil {
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 8) {
                            ForEach(suggestions, id: \.0) { s in
                                Button(s.0) {
                                    model.composerText = s.1
                                    model.submit()
                                }
                                .buttonStyle(.glass)
                                .controlSize(.small)
                            }
                        }
                    }
                    .transition(.move(edge: .bottom).combined(with: .opacity))
                }

                HStack(spacing: 10) {
                    Image(systemName: "sparkles")
                        .font(.system(size: 15, weight: .medium))
                        .foregroundStyle(.tint)
                        .symbolEffect(.pulse, isActive: model.isBusy)

                    if let sel = model.selection {
                        HStack(spacing: 4) {
                            Image(systemName: sel.symbol)
                            Text(sel.name).lineLimit(1)
                            Button {
                                model.selection = nil
                            } label: {
                                Image(systemName: "xmark").font(.system(size: 8, weight: .bold))
                            }
                            .buttonStyle(.plain)
                            .foregroundStyle(.secondary)
                        }
                        .frame(maxWidth: 160)
                        .font(.caption.weight(.medium))
                        .padding(.horizontal, 8)
                        .padding(.vertical, 4)
                        .background(.tint.opacity(0.14), in: .capsule)
                        .help("The assistant works on your selection")
                    }

                    TextField(placeholder, text: $model.composerText)
                        .textFieldStyle(.plain)
                        .font(.system(size: 14))
                        .focused(focused)
                        .onSubmit { model.submit() }
                        .disabled(model.isBusy)

                    if !focused.wrappedValue && model.composerText.isEmpty {
                        Text("⌘K")
                            .font(.caption.monospaced())
                            .foregroundStyle(.tertiary)
                    }

                    if model.isBusy {
                        Button {
                            model.stop()
                        } label: {
                            Image(systemName: "stop.circle.fill").font(.system(size: 22))
                        }
                        .buttonStyle(.plain)
                        .foregroundStyle(.secondary)
                        .help("Stop (⌘.)")
                    } else {
                        Button {
                            model.submit()
                        } label: {
                            Image(systemName: "arrow.up.circle.fill").font(.system(size: 22))
                        }
                        .buttonStyle(.plain)
                        .foregroundStyle(model.composerText.isEmpty ? AnyShapeStyle(.tertiary) : AnyShapeStyle(.tint))
                        .disabled(model.composerText.isEmpty)
                    }
                }
                .padding(.leading, 16)
                .padding(.trailing, 10)
                .frame(height: 46)
                .glassEffect(.regular.interactive(), in: .capsule)
            }
        }
        .frame(maxWidth: 600)
        .animation(.snappy, value: focused.wrappedValue)
        .animation(.snappy, value: model.composerText.isEmpty)
    }

    private var placeholder: String {
        if model.isBusy { return "Working on it…" }
        if model.proposal != nil { return "Refine the proposal…" }
        if let sel = model.selection { return "Ask to change \(sel.name)…" }
        return "Describe a change to your map…"
    }
}

// MARK: - Floating assistant card

struct AssistantCard: View {
    @Bindable var model: ConceptModel
    var maximumWidth: CGFloat = 330

    var body: some View {
        Group {
            switch model.phase {
            case .idle:
                EmptyView()
            case .thinking(let request, let steps, let completed):
                if !model.cardHidden { thinking(request, steps, completed) }
            case .question(let q):
                if !model.cardHidden { question(q) }
            case .proposal(let p):
                if !model.cardHidden { proposal(p) }
            }
        }
        .frame(maxWidth: maximumWidth)
    }

    private func header(_ title: String, _ trailing: String? = nil) -> some View {
        HStack(spacing: 6) {
            Image(systemName: "sparkles").foregroundStyle(.tint)
            Text(title).font(.subheadline.weight(.semibold))
            Spacer()
            if let trailing {
                Text(trailing).font(.caption2).foregroundStyle(.secondary)
            }
        }
    }

    private func thinking(_ request: String, _ steps: [String], _ completed: Int) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            header("Preparing", "On-device")
            Text("“\(request)”").font(.callout).foregroundStyle(.secondary).lineLimit(2)
            VStack(alignment: .leading, spacing: 7) {
                ForEach(Array(steps.enumerated()), id: \.offset) { i, step in
                    if i <= completed {
                        HStack(alignment: .firstTextBaseline, spacing: 8) {
                            Group {
                                if i < completed {
                                    Image(systemName: "checkmark.circle.fill").foregroundStyle(.green)
                                } else {
                                    ProgressView().controlSize(.mini)
                                }
                            }
                            .frame(width: 14)
                            Text(step).font(.callout)
                                .foregroundStyle(i < completed ? .secondary : .primary)
                        }
                        .transition(.opacity.combined(with: .move(edge: .top)))
                    }
                }
            }
            HStack {
                Text("The map is unchanged until you apply.")
                    .font(.caption).foregroundStyle(.secondary)
                Spacer()
                Button("Stop") { model.stop() }
                    .keyboardShortcut(".", modifiers: .command)
            }
        }
        .padding(16)
        .glassEffect(.regular, in: .rect(cornerRadius: 22))
    }

    private func question(_ q: Question) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            header("Needs your permission")
            Text(q.text).font(.callout).fixedSize(horizontal: false, vertical: true)
            HStack {
                Spacer()
                Button("Keep Protected") { model.answer(allow: false) }
                Button("Allow Once") { model.answer(allow: true) }
                    .buttonStyle(.glassProminent)
                    .keyboardShortcut(.defaultAction)
            }
        }
        .padding(16)
        .glassEffect(.regular, in: .rect(cornerRadius: 22))
    }

    private func proposal(_ p: Proposal) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            header("Proposal", "\(p.changes.count) changes · one undo step")
            VStack(alignment: .leading, spacing: 4) {
                Text(p.title).font(.title3.weight(.semibold))
                Text(p.rationale).font(.callout).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }

            VStack(spacing: 6) {
                ForEach(p.changes) { c in
                    HStack(spacing: 6) {
                        Text(c.label).font(.callout)
                        Spacer()
                        value(c.before).foregroundStyle(.secondary)
                        Image(systemName: "arrow.right").font(.caption2).foregroundStyle(.tertiary)
                        value(c.after).fontWeight(.semibold)
                    }
                }
            }
            .padding(10)
            .background(.background.opacity(0.35), in: .rect(cornerRadius: 12))

            if model.isStale {
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.orange)
                    Text("You edited the map after this was prepared. Your edit is kept.")
                        .font(.caption)
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer()
                    Button("Re-prepare") { model.reprepare() }.controlSize(.small)
                }
            } else {
                Picker("", selection: $model.showAfter) {
                    Text("Before").tag(false)
                    Text("After").tag(true)
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .help("Compare on the map")
            }

            HStack {
                Button("Discard") { model.discard() }
                Button("Refine…") { model.focusComposer() }
                Spacer()
                Button("Apply") { model.apply() }
                    .buttonStyle(.glassProminent)
                    .keyboardShortcut(.return, modifiers: .command)
                    .disabled(model.isStale)
            }
        }
        .padding(16)
        .glassEffect(.regular, in: .rect(cornerRadius: 22))
    }

    @ViewBuilder private func value(_ v: Change.Value) -> some View {
        switch v {
        case .text(let s):
            Text(s).font(.callout).monospacedDigit()
        case .color(let c):
            RoundedRectangle(cornerRadius: 4).fill(c)
                .frame(width: 22, height: 14)
                .overlay(RoundedRectangle(cornerRadius: 4).strokeBorder(.separator))
        }
    }
}

// MARK: - Toolbar activity

struct ActivityPill: View {
    @Bindable var model: ConceptModel

    var body: some View {
        HStack(spacing: 12) {
            if let f = model.fetch {
                HStack(spacing: 8) {
                    ProgressView(value: Double(f.stage) + (f.stage == 2 ? f.fraction : 0), total: Double(f.stages.count))
                        .progressViewStyle(.circular)
                        .controlSize(.small)
                    Text("Adding \(f.dataset.title)")
                        .font(.callout)
                    Button {
                        model.cancelFetch()
                    } label: {
                        Image(systemName: "xmark")
                    }
                    .help("Cancel download — nothing is added")
                }
                .padding(.horizontal, 6)
            }
            if let k = model.runStep {
                HStack(spacing: 8) {
                    ProgressView(value: Double(k), total: Double(model.steps.count))
                        .progressViewStyle(.circular)
                        .controlSize(.small)
                    Text("\(model.recipe.title) · \(k + 1) of \(model.steps.count)")
                        .font(.callout).monospacedDigit()
                    Button { model.stopRun() } label: { Image(systemName: "stop.fill") }
                        .help("Stop processing — nothing is added")
                }
                .padding(.horizontal, 6)
            }
            assistant
        }
    }

    @ViewBuilder private var assistant: some View {
        switch model.phase {
        case .thinking(_, let steps, let completed):
            HStack(spacing: 8) {
                Button { model.cardHidden = false } label: {
                    HStack(spacing: 8) {
                        ProgressView(value: Double(completed), total: Double(steps.count))
                            .progressViewStyle(.circular)
                            .controlSize(.small)
                        Text("Preparing · \(min(completed + 1, steps.count)) of \(steps.count)")
                            .font(.callout)
                            .monospacedDigit()
                    }
                }
                .buttonStyle(.plain)
                .help("Show the preparation card")
                Button {
                    model.stop()
                } label: {
                    Image(systemName: "stop.fill")
                }
                .help("Stop the assistant (⌘.)")
            }
            .padding(.horizontal, 6)
        case .proposal:
            Button { withAnimation(.snappy) { model.cardHidden = false } } label: {
                Label(model.isStale ? "Proposal out of date" : "Proposal ready",
                      systemImage: model.isStale ? "exclamationmark.triangle" : "sparkles")
                    .labelStyle(.titleAndIcon)
            }
            .help("Show the proposal")
            .padding(.horizontal, 6)
        case .question:
            Button { withAnimation(.snappy) { model.cardHidden = false } } label: {
                Label("Waiting for you", systemImage: "questionmark.bubble")
            }
            .help("Show the question")
            .padding(.horizontal, 6)
        case .idle:
            EmptyView()
        }
    }
}
