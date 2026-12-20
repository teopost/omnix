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
                    Divider()
                    Button { model.newFolder() } label: { Label(L("Nuova cartella…", "New folder…"), systemImage: "folder.badge.plus") }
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
    @State private var meta = Meta()

    var body: some View {
        let nodes = model.search.isEmpty ? model.tree : model.searchResults
        List(selection: $model.selection) {
            ForEach(nodes) { node in
                NodeView(node: node, dropTarget: dropTarget)
            }
        }
        .listStyle(.sidebar)
        .contextMenu(forSelectionType: String.self) { ids in
            menu(for: ids)
        } primaryAction: { ids in
            let conns = ids.compactMap(AppModel.connID).compactMap { model.conn($0) }
            if !conns.isEmpty { model.openAll(conns) }
        }
        .onDeleteCommand {
            if let f = model.selectedFolder { model.deleteFolder(f) } else { model.delete(model.selectedConns) }
        }
        .onAppear { meta = Meta.load() }
        .onChange(of: model.library.data_path) { meta = Meta.load() }
        .safeAreaInset(edge: .bottom) {
            Text(model.library.data_path)
                .font(.caption2).foregroundStyle(.tertiary).lineLimit(1).truncationMode(.middle)
                .padding(.horizontal, 12).padding(.vertical, 6)
                .help(model.library.data_path)
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(Rectangle())
                // Rilasciare qui = radice.
                .dropDestination(for: String.self) { items, _ in model.drop(items, into: "") }
        }
    }

    /// Cartella di destinazione: la cartella stessa o quella della connessione.
    private func dropTarget(_ node: Node) -> String? {
        if let f = node.folder { return f.path }
        if node.id == "favorites" || node.id.hasPrefix("fav:") { return nil }
        return node.conn.map { normGroup($0.group) }
    }

    @ViewBuilder private func menu(for ids: Set<String>) -> some View {
        let conns = ids.compactMap(AppModel.connID).compactMap { model.conn($0) }
        if ids.isEmpty {
            newMenu(in: "")
            Button(L("Nuova cartella…", "New folder…")) { model.newFolder(in: "") }
        } else if ids.count == 1, let id = ids.first, id.hasPrefix("f:") {
            let path = String(id.dropFirst(2))
            newMenu(in: path)
            Button(L("Nuova sottocartella…", "New subfolder…")) { model.newFolder(in: path) }
            Divider()
            Button(L("Rinomina…", "Rename…")) { model.renameFolder(path) }
            ColorMenu(meta: meta) { model.setFolderStyle(path, color: $0) }
            IconMenu(meta: meta) { model.setFolderStyle(path, icon: $0) }
            MoveMenu(exclude: path) { model.moveFolder(path, to: $0) }
            Divider()
            Button(L("Elimina cartella…", "Delete folder…"), role: .destructive) { model.deleteFolder(path) }
        } else if !conns.isEmpty {
            Button(conns.count == 1 ? L("Connetti", "Connect") : L("Connetti tutte (\(conns.count))", "Connect all (\(conns.count))")) { model.openAll(conns) }
            if conns.count == 1, let c = conns.first {
                if c.protocol == .rdp {
                    Button(L("Apri in Windows App", "Open in Windows App")) { model.openExternal(c) }
                } else if c.protocol == .vnc {
                    Button(L("Apri in Condivisione schermo", "Open in Screen Sharing")) { model.openExternal(c) }
                }
                Divider()
                Button(L("Modifica…", "Edit…")) { model.editing = c }
                Button(L("Duplica", "Duplicate")) { model.duplicate(c) }
                Button(c.favorite ? L("Togli dai Preferiti", "Remove from Favorites") : L("Aggiungi ai Preferiti", "Add to Favorites")) {
                    model.toggleFavorite(c)
                }
                Button(L("Copia indirizzo", "Copy address")) {
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(c.address, forType: .string)
                }
            }
            Divider()
            ColorMenu(meta: meta) { model.setStyle(conns, color: $0) }
            IconMenu(meta: meta) { model.setStyle(conns, icon: $0) }
            MoveMenu(exclude: nil) { model.moveConnections(conns.map(\.id), to: $0) }
            Divider()
            Button(conns.count == 1 ? L("Elimina", "Delete") : L("Elimina (\(conns.count))", "Delete (\(conns.count))"), role: .destructive) {
                model.delete(conns)
            }
        }
    }

    @ViewBuilder private func newMenu(in folder: String) -> some View {
        Menu(L("Nuova connessione", "New connection")) {
            ForEach(Proto.allCases) { p in
                Button { model.newConnection(p, in: folder) } label: { Label(p.label, systemImage: p.symbol) }
            }
        }
    }
}

/// Voce dell'albero con i figli (cartelle apribili, stato salvato come su Windows).
struct NodeView: View {
    @EnvironmentObject var model: AppModel
    let node: Node
    let dropTarget: (Node) -> String?

    var body: some View {
        if let children = node.children {
            DisclosureGroup(isExpanded: model.search.isEmpty ? model.isExpanded(node) : .constant(true)) {
                ForEach(children) { child in
                    AnyView(NodeView(node: child, dropTarget: dropTarget))
                }
            } label: {
                row
            }
        } else {
            row
        }
    }

    private var row: some View {
        Row(node: node)
            .draggable(node.id)
            .dropDestination(for: String.self) { items, _ in
                guard let target = dropTarget(node) else { return false }
                return model.drop(items, into: target)
            }
    }
}

struct Row: View {
    let node: Node

    var body: some View {
        if let c = node.conn {
            HStack(spacing: 8) {
                Image(systemName: sfSymbol(forIcon: c.icon) ?? c.protocol.symbol)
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
                Image(systemName: sfSymbol(forIcon: node.folder?.icon).map { $0 + ".fill" }.flatMap { NSImage(systemSymbolName: $0, accessibilityDescription: nil) != nil ? $0 : nil }
                      ?? sfSymbol(forIcon: node.folder?.icon) ?? "folder.fill")
                    .foregroundStyle(SwiftUI.Color(hex: node.folder?.color) ?? .accentColor)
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
                    Group {
                        if let r = t as? RemoteTab { RemoteTabView(tab: r) } else { SessionHost(view: t.hostView) }
                    }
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
    @ObservedObject var tab: SessionTab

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
            tab.focus()
        }
    }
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
