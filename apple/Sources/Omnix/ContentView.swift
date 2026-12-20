import SwiftTerm
import SwiftUI

struct ContentView: View {
    @EnvironmentObject var model: AppModel

    var body: some View {
        NavigationSplitView {
            Sidebar()
                .navigationSplitViewColumnWidth(min: 220, ideal: 280, max: 420)
        } detail: {
            Detail()
        }
        .searchable(text: $model.search, placement: .sidebar, prompt: L("Cerca connessioni", "Search connections"))
        .toolbar {
            ToolbarItemGroup {
                Menu {
                    ForEach(Proto.allCases) { p in
                        Button { model.newConnection(p) } label: { Label(p.label, systemImage: p.symbol) }
                    }
                } label: {
                    Label(L("Nuova connessione", "New connection"), systemImage: "plus")
                }
                Button { if let c = model.selectedConn { model.editing = c } } label: {
                    Label(L("Modifica", "Edit"), systemImage: "pencil")
                }
                .disabled(model.selectedConn == nil)
            }
        }
        .sheet(item: $model.editing) { c in
            EditorView(conn: c).environmentObject(model)
        }
        .alert(L("Omnix", "Omnix"), isPresented: Binding(get: { model.errorText != nil }, set: { if !$0 { model.errorText = nil } })) {
            Button("OK") { model.errorText = nil }
        } message: {
            Text(model.errorText ?? "")
        }
    }
}

// MARK: - pannello delle connessioni

struct Sidebar: View {
    @EnvironmentObject var model: AppModel

    var body: some View {
        let nodes = model.search.isEmpty ? model.tree : model.searchResults
        List(nodes, children: \.children, selection: $model.selection) { node in
            Row(node: node)
        }
        .listStyle(.sidebar)
        .contextMenu(forSelectionType: String.self) { ids in
            if let id = ids.first, let c = connection(id) {
                Button(L("Connetti", "Connect")) { model.open(c) }
                Button(L("Modifica…", "Edit…")) { model.editing = c }
                Button(c.favorite ? L("Togli dai Preferiti", "Remove from Favorites") : L("Aggiungi ai Preferiti", "Add to Favorites")) {
                    model.toggleFavorite(c)
                }
                Divider()
                Button(L("Elimina", "Delete"), role: .destructive) { model.delete(c) }
            }
        } primaryAction: { ids in
            if let id = ids.first, let c = connection(id) { model.open(c) }
        }
        .safeAreaInset(edge: .bottom) {
            Text(model.library.data_path)
                .font(.caption2).foregroundStyle(.tertiary).lineLimit(1).truncationMode(.middle)
                .padding(.horizontal, 12).padding(.vertical, 6)
                .help(model.library.data_path)
        }
    }

    private func connection(_ id: String) -> Conn? {
        guard let n = id.split(separator: ":").last, let v = UInt64(n), id.hasPrefix("c:") || id.hasPrefix("fav:") else { return nil }
        return model.conn(v)
    }
}

struct Row: View {
    let node: Node

    var body: some View {
        if let c = node.conn {
            HStack(spacing: 8) {
                Image(systemName: c.protocol.symbol)
                    .foregroundStyle(SwiftUI.Color(hex: c.color) ?? .secondary)
                    .frame(width: 18)
                VStack(alignment: .leading, spacing: 1) {
                    Text(c.name).lineLimit(1)
                    if !c.description.isEmpty {
                        Text(c.description).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                    }
                }
            }
        } else if node.id == "favorites" {
            Label(node.name, systemImage: "star.fill").foregroundStyle(.yellow)
        } else {
            Label {
                Text(node.name)
            } icon: {
                Image(systemName: "folder.fill").foregroundStyle(SwiftUI.Color(hex: node.folder?.color) ?? .accentColor)
            }
        }
    }
}

// MARK: - schede e scheda della connessione

struct Detail: View {
    @EnvironmentObject var model: AppModel

    var body: some View {
        VStack(spacing: 0) {
            if !model.tabs.isEmpty {
                TabStrip()
                Divider()
            }
            ZStack {
                ForEach(model.tabs) { t in
                    TerminalHost(view: t.view)
                        .opacity(t.id == model.activeTab ? 1 : 0)
                        .allowsHitTesting(t.id == model.activeTab)
                }
                if model.activeTab == nil {
                    Dashboard(conn: model.selectedConn)
                }
            }
        }
    }
}

struct TabStrip: View {
    @EnvironmentObject var model: AppModel

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 2) {
                Button { model.activeTab = nil } label: { Image(systemName: "house") }
                    .buttonStyle(.borderless).padding(.horizontal, 8)
                    .help(L("Scheda della connessione", "Connection overview"))
                ForEach(model.tabs) { t in
                    TabButton(tab: t)
                }
            }
            .padding(.horizontal, 6).padding(.vertical, 4)
        }
        .background(.bar)
    }
}

struct TabButton: View {
    @EnvironmentObject var model: AppModel
    @ObservedObject var tab: TermTab

    var body: some View {
        let active = tab.id == model.activeTab
        HStack(spacing: 6) {
            Circle().fill(tab.running ? SwiftUI.Color.green : SwiftUI.Color.secondary).frame(width: 7, height: 7)
            Text(tab.title).lineLimit(1)
            Button { model.close(tab) } label: { Image(systemName: "xmark").font(.caption2) }
                .buttonStyle(.borderless)
        }
        .padding(.horizontal, 10).padding(.vertical, 5)
        .background(active ? SwiftUI.Color.accentColor.opacity(0.18) : SwiftUI.Color.clear, in: RoundedRectangle(cornerRadius: 6))
        .contentShape(Rectangle())
        .onTapGesture {
            model.activeTab = tab.id
            tab.view.window?.makeFirstResponder(tab.view)
        }
    }
}

struct TerminalHost: NSViewRepresentable {
    let view: LocalProcessTerminalView
    func makeNSView(context: Context) -> LocalProcessTerminalView {
        DispatchQueue.main.async { view.window?.makeFirstResponder(view) }
        return view
    }
    func updateNSView(_ nsView: LocalProcessTerminalView, context: Context) {}
}

struct Dashboard: View {
    @EnvironmentObject var model: AppModel
    let conn: Conn?

    var body: some View {
        if let c = conn {
            VStack(alignment: .leading, spacing: 16) {
                HStack(spacing: 14) {
                    Image(systemName: c.protocol.symbol).font(.system(size: 34))
                        .foregroundStyle(SwiftUI.Color(hex: c.color) ?? .accentColor)
                    VStack(alignment: .leading) {
                        Text(c.name).font(.title.bold())
                        Text("\(c.protocol.label) · \(c.address)").foregroundStyle(.secondary)
                    }
                    Spacer()
                    Button(L("Connetti", "Connect")) { model.open(c) }
                        .keyboardShortcut(.defaultAction).controlSize(.large)
                }
                Grid(alignment: .leading, horizontalSpacing: 16, verticalSpacing: 8) {
                    field(L("Cartella", "Folder"), c.group)
                    field(L("Utente", "User"), c.domain.isEmpty ? c.username : "\(c.domain)\\\(c.username)")
                    field(L("Credenziale", "Credential"), c.credential.isEmpty ? (c.has_password ? L("password salvata", "saved password") : "") : c.credential)
                    field(L("Descrizione", "Description"), c.description)
                    if c.synced { field("vCenter", L("sincronizzata", "synced")) }
                }
                if !c.notes.isEmpty {
                    GroupBox(L("Note", "Notes")) { Text(c.notes).frame(maxWidth: .infinity, alignment: .leading).textSelection(.enabled) }
                }
                if c.protocol == .rdp {
                    Label(L("RDP si apre per ora nell'app «Windows App» di Microsoft; il client integrato arriverà in seguito.",
                            "RDP opens in Microsoft \"Windows App\" for now; the built-in client will come later."),
                          systemImage: "info.circle").font(.callout).foregroundStyle(.secondary)
                }
                Spacer()
            }
            .padding(28)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        } else {
            ContentUnavailableView(L("Nessuna connessione selezionata", "No connection selected"),
                                   systemImage: "server.rack",
                                   description: Text(L("Doppio clic su una connessione per aprirla.", "Double-click a connection to open it.")))
        }
    }

    @ViewBuilder private func field(_ k: String, _ v: String) -> some View {
        if !v.isEmpty {
            GridRow {
                Text(k).foregroundStyle(.secondary)
                Text(v).textSelection(.enabled)
            }
        }
    }
}

extension SwiftUI.Color {
    /// "#RRGGBB" → SwiftUI.Color.
    init?(hex: String?) {
        guard let h = hex?.trimmingCharacters(in: CharacterSet(charactersIn: "#")), h.count == 6, let v = UInt32(h, radix: 16) else { return nil }
        self.init(red: Double((v >> 16) & 0xFF) / 255, green: Double((v >> 8) & 0xFF) / 255, blue: Double(v & 0xFF) / 255)
    }
}
