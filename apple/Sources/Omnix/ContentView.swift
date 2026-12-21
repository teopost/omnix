import SwiftTerm
import SwiftUI

struct ContentView: View {
    @EnvironmentObject var model: AppModel
    @State private var columns = NavigationSplitViewVisibility.all

    private var selectedGateway: Gateway? {
        guard model.selection.count == 1, let id = model.selection.first, id.hasPrefix("g:") else { return nil }
        return model.gateway(UInt64(id.dropFirst(2)))
    }
    private var selectedCredential: CredView? {
        guard model.selection.count == 1, let id = model.selection.first, id.hasPrefix("k:") else { return nil }
        return model.credentials.first { "k:\($0.id)" == id }
    }
    private func editSelection() {
        if let c = model.selectedConn { model.editing = c }
        else if let g = selectedGateway { model.editingGateway = g }
        else if let c = selectedCredential { model.editingCredential = c }
    }

    var body: some View {
        NavigationSplitView(columnVisibility: $columns) {
            Sidebar()
                .navigationSplitViewColumnWidth(min: 230, ideal: 290, max: 440)
        } detail: {
            Detail()
        }
        .searchable(text: $model.search, placement: .sidebar, prompt: L("Cerca", "Search"))
        .toolbar(model.sessionOnly ? .hidden : .automatic, for: .windowToolbar)
        .onChange(of: model.sessionOnly) { _, on in
            withAnimation { columns = on ? .detailOnly : .all }
            if let w = NSApp.keyWindow, w.styleMask.contains(.fullScreen) != on { w.toggleFullScreen(nil) }
        }
        .onChange(of: model.activeTab) { _, t in if t == nil { model.sessionOnly = false } }
        // Uscendo dallo schermo intero (Esc, pulsante verde) si torna alla vista normale.
        .onReceive(NotificationCenter.default.publisher(for: NSWindow.didExitFullScreenNotification)) { n in
            if (n.object as? NSWindow)?.contentView?.subviews.isEmpty == false, model.sessionOnly,
               !model.tabs.contains(where: { $0.detachedWindow === n.object as? NSWindow }) {
                model.sessionOnly = false
            }
        }
        .toolbar {
            ToolbarItem(placement: .navigation) {
                QuickConnectField()
            }
            ToolbarItemGroup {
                Menu {
                    ForEach(Proto.allCases) { p in
                        Button { model.newConnection(p) } label: { Label(p.label, systemImage: p.symbol) }
                    }
                    Divider()
                    Button { model.newFolder() } label: { Label(L("Nuova cartella…", "New folder…"), systemImage: Glyph.folder.menuSymbol) }
                    Button { model.newWorkspace() } label: { Label(L("Nuovo spazio di lavoro…", "New workspace…"), systemImage: Glyph.grid.menuSymbol) }
                    Button { model.newGateway() } label: { Label(L("Nuovo gateway SSH…", "New SSH gateway…"), systemImage: Glyph.network.menuSymbol) }
                    Button { model.newCredential() } label: { Label(L("Nuovo profilo di credenziali…", "New credential profile…"), systemImage: Glyph.key.menuSymbol) }
                } label: {
                    Label(L("Nuovo", "New"), systemImage: "plus")
                }
                .help(L("Nuova connessione, cartella, spazio di lavoro…", "New connection, folder, workspace…"))
                Button { editSelection() } label: {
                    Label(L("Modifica", "Edit"), systemImage: "slider.horizontal.3")
                }
                .help(L("Proprietà", "Properties"))
                .disabled(model.selectedConn == nil && selectedGateway == nil && selectedCredential == nil)
                Button { model.paletteOpen = true } label: {
                    Label(L("Ricerca rapida", "Quick search"), systemImage: "magnifyingglass")
                }
                .help(L("Ricerca rapida (⌘K)", "Quick search (⌘K)"))
            }
        }
        .sheet(item: $model.editing) { c in
            EditorView(conn: c).environmentObject(model)
        }
        .sheet(item: $model.editingGateway) { g in
            GatewayDetail(gateway: g, inSheet: true).environmentObject(model).frame(width: 560, height: 560)
        }
        .sheet(item: $model.opLinkTarget) { t in
            OnePasswordPicker(current: "") { item in model.assignOpLink(item, to: t.conns) }.environmentObject(model)
        }
        .sheet(item: $model.editingCredential) { c in
            CredentialDetail(cred: c, inSheet: true).environmentObject(model).frame(width: 560, height: 520)
        }
        .sheet(isPresented: $model.overviewOpen) { OverviewView().environmentObject(model) }
        .sheet(isPresented: $model.paletteOpen) {
            QuickPalette().environmentObject(model)
        }
        .sheet(item: $model.output) { o in
            OutputSheet(out: o).environmentObject(model)
        }
        .overlay(alignment: .bottom) {
            if let t = model.toast {
                Text(t)
                    .font(.callout)
                    .padding(.horizontal, 14).padding(.vertical, 8)
                    .background(.regularMaterial, in: Capsule())
                    .overlay(Capsule().stroke(.separator))
                    .shadow(radius: 6, y: 2)
                    .padding(.bottom, 18)
                    .transition(.move(edge: .bottom).combined(with: .opacity))
                    .onTapGesture { model.toast = nil }
            }
        }
        .animation(.spring(duration: 0.3), value: model.toast)
        .alert(L("Omnix", "Omnix"), isPresented: Binding(get: { model.errorText != nil }, set: { if !$0 { model.errorText = nil } })) {
            Button("OK") { model.errorText = nil }
        } message: {
            Text(model.errorText ?? "")
        }
    }
}

// MARK: - pannello di navigazione

/// Chiavi delle sezioni (le stesse dell'app Windows, in ui.collapsed).
enum SectionKey {
    static let favorites = "\u{1}preferiti"
    static let connections = "\u{1}connessioni"
    static let workspaces = "\u{1}spazi"
    static let gateways = "\u{1}gateway"
    static let credentials = "\u{1}credenziali"
}

struct Sidebar: View {
    @EnvironmentObject var model: AppModel
    @State private var meta = Meta()

    var body: some View {
        List(selection: $model.selection) {
            if model.search.isEmpty {
                sections
            } else {
                searchResults
            }
        }
        .listStyle(.sidebar)
        .environment(\.defaultMinListRowHeight, 24)
        .contextMenu(forSelectionType: String.self) { ids in
            menu(for: ids)
        } primaryAction: { ids in
            primary(ids)
        }
        .onDeleteCommand(perform: deleteSelection)
        .onChange(of: model.selection) {
            // Selezionando qualcosa nell'albero si torna al pannello di dettaglio.
            if !model.selection.isEmpty, model.activeTab != nil, model.selection.contains(where: { !$0.hasPrefix("c:") && !$0.hasPrefix("fav:") }) {
                model.activeTab = nil
            }
        }
        .onAppear { meta = Meta.load() }
        .onChange(of: model.library.data_path) { meta = Meta.load() }
        .safeAreaInset(edge: .bottom) {
            HStack(spacing: 6) {
                Image(systemName: "doc.text").font(.caption2)
                Text(URL(fileURLWithPath: model.library.data_path).deletingLastPathComponent().lastPathComponent)
                    .lineLimit(1)
                Spacer()
                Text(L("\(model.connections.count) connessioni", "\(model.connections.count) connections"))
            }
            .font(.caption2).foregroundStyle(.tertiary)
            .padding(.horizontal, 14).padding(.vertical, 7)
            .help(model.library.data_path)
            .contentShape(Rectangle())
            // Rilasciare qui = radice.
            .dropDestination(for: String.self) { items, _ in model.drop(items, into: "") }
        }
    }

    // MARK: sezioni

    @ViewBuilder private var sections: some View {
        let favWs = model.workspaces.filter(\.favorite)
        if !model.favorites.isEmpty || !favWs.isEmpty {
            Section(isExpanded: model.sectionExpanded(SectionKey.favorites)) {
                ForEach(favWs) { w in WorkspaceRow(workspace: w).tag("wfav:\(w.id)") }
                ForEach(model.favorites) { c in ConnRow(conn: c).tag("fav:\(c.id)").draggable("fav:\(c.id)") }
            } header: {
                SectionHeader(title: L("Preferiti", "Favorites"), glyph: .starFill, color: WinPalette.star, count: model.favorites.count + favWs.count) {
                    Button(L("Ordina alfabeticamente", "Sort alphabetically")) { model.sortAlpha("favs") }
                }
            }
        }
        Section(isExpanded: model.sectionExpanded(SectionKey.workspaces)) {
            if let l = model.lastSession { WorkspaceRow(workspace: l).tag("w:\(l.id)") }
            SecTree(sec: .ws, path: "", items: model.workspaces, folderOf: \.folder, tagOf: { "w:\($0.id)" }) { w in WorkspaceRow(workspace: w) }
            if model.workspaces.isEmpty {
                Hint(text: L("Salva le schede aperte come spazio di lavoro", "Save the open tabs as a workspace"))
            }
        } header: {
            SectionHeader(title: L("Spazi di lavoro", "Workspaces"), glyph: .grid, color: WinPalette.accent, count: model.workspaces.count + (model.lastSession == nil ? 0 : 1)) {
                Button(L("Nuovo con le schede aperte…", "New with the open tabs…")) { model.newWorkspace() }
                Button(L("Nuova cartella…", "New folder…")) { model.newSecFolder(.ws, in: "") }
                Divider()
                Button(L("Ordina alfabeticamente", "Sort alphabetically")) { model.sortAlpha("ws") }
            }
            .dropDestination(for: String.self) { ids, _ in model.dropSec(.ws, ids, into: "") }
        }
        Section(isExpanded: model.sectionExpanded(SectionKey.connections)) {
            ForEach(model.tree) { node in
                NodeView(node: node, dropTarget: dropTarget)
            }
        } header: {
            SectionHeader(title: L("Connessioni", "Connections"), glyph: .globe, count: model.connections.count) {
                ForEach(Proto.allCases) { p in Button { model.newConnection(p, in: "") } label: { Label(p.label, systemImage: p.symbol) } }
                Divider()
                Button(L("Nuova cartella…", "New folder…")) { model.newFolder(in: "") }
                Divider()
                Button(L("Ordina alfabeticamente", "Sort alphabetically")) { model.sortAlpha("folder", path: "") }
            }
            .dropDestination(for: String.self) { items, _ in model.drop(items, into: "") }
        }
        Section(isExpanded: model.sectionExpanded(SectionKey.gateways)) {
            ForEach(model.gateways) { g in GatewayRow(gateway: g).tag("g:\(g.id)") }
            if model.gateways.isEmpty {
                Hint(text: L("Server di salto (jump host) per le reti interne", "Jump hosts for internal networks"))
            }
        } header: {
            SectionHeader(title: L("Gateway SSH", "SSH gateways"), glyph: .network, count: model.gateways.count) {
                Button(L("Nuovo gateway SSH…", "New SSH gateway…")) { model.newGateway() }
                Divider()
                Button(L("Ordina alfabeticamente", "Sort alphabetically")) { model.sortAlpha("gws") }
            }
        }
        Section(isExpanded: model.sectionExpanded(SectionKey.credentials)) {
            SecTree(sec: .cred, path: "", items: model.credentials, folderOf: \.folder, tagOf: { "k:\($0.id)" }) { c in CredentialRow(cred: c) }
            if model.credentials.isEmpty {
                Hint(text: L("Utente e password usati da più connessioni", "Username and password shared by connections"))
            }
        } header: {
            SectionHeader(title: L("Credenziali", "Credentials"), glyph: .key, count: model.credentials.count) {
                Button(L("Nuovo profilo…", "New profile…")) { model.newCredential() }
                Button(L("Nuova cartella…", "New folder…")) { model.newSecFolder(.cred, in: "") }
                Divider()
                Button(L("Ordina alfabeticamente", "Sort alphabetically")) { model.sortAlpha("creds") }
            }
            .dropDestination(for: String.self) { ids, _ in model.dropSec(.cred, ids, into: "") }
        }
    }

    @ViewBuilder private var searchResults: some View {
        let words = model.search.lowercased().split(separator: " ")
        let ws = model.workspaces.filter { w in words.allSatisfy { w.name.lowercased().contains($0) } }
        let conns = model.searchResults
        if !ws.isEmpty {
            Section(L("Spazi di lavoro", "Workspaces")) {
                ForEach(ws) { w in WorkspaceRow(workspace: w).tag("w:\(w.id)") }
            }
        }
        Section(L("Connessioni (\(conns.count))", "Connections (\(conns.count))")) {
            ForEach(conns) { n in
                if let c = n.conn { ConnRow(conn: c, showPath: true).tag(n.id) }
            }
        }
        let t = model.search.trimmingCharacters(in: .whitespaces)
        if !t.isEmpty, !t.contains(" ") {
            Section {
                Button { model.quickConnect(t) } label: {
                    Label { Text(L("Connetti al volo a «\(t)»", "Quick connect to \"\(t)\"")) } icon: { GlyphView(glyph: .bolt, color: WinPalette.accent) }
                }
                .buttonStyle(.plain)
            }
        }
    }

    /// Cartella di destinazione: la cartella stessa o quella della connessione.
    private func dropTarget(_ node: Node) -> String? {
        if let f = node.folder { return f.path }
        return node.conn.map { normGroup($0.group) }
    }

    private func primary(_ ids: Set<String>) {
        let conns = ids.compactMap(AppModel.connID).compactMap { model.conn($0) }
        if !conns.isEmpty { model.openAll(conns); return }
        if ids.count == 1, let id = ids.first, let w = model.workspace(AppModel.wsID(id)) { model.openWorkspace(w) }
    }

    private func deleteSelection() {
        if let f = model.selectedFolder { model.deleteFolder(f); return }
        if model.selection.count == 1, let id = model.selection.first, let (sec, path) = Sec.folder(of: id) { model.deleteSecFolder(sec, path); return }
        if model.selection.count == 1, let id = model.selection.first {
            if let w = model.workspace(AppModel.wsID(id)) { if !w.isLast { model.deleteWorkspace(w) }; return }
            if id.hasPrefix("g:"), let g = model.gateway(UInt64(id.dropFirst(2))) { model.deleteGateway(g); return }
            if id.hasPrefix("k:"), let c = model.credentials.first(where: { "k:\($0.id)" == id }) { model.deleteCredential(c); return }
        }
        model.delete(model.selectedConns)
    }

    // MARK: menu contestuale

    @ViewBuilder private func menu(for ids: Set<String>) -> some View {
        let conns = ids.compactMap(AppModel.connID).compactMap { model.conn($0) }
        if ids.isEmpty {
            newMenu(in: "")
            Button(L("Nuova cartella…", "New folder…"), systemImage: "folder.badge.plus") { model.newFolder(in: "") }
        } else if ids.count == 1, let id = ids.first, id.hasPrefix("f:") {
            folderMenu(String(id.dropFirst(2)))
        } else if ids.count == 1, let id = ids.first, let (sec, path) = Sec.folder(of: id) {
            if sec == .cred {
                Button(L("Nuovo profilo…", "New profile…"), systemImage: "key") { model.newCredential() }
            } else {
                Button(L("Salva le schede aperte come spazio di lavoro…", "Save the open tabs as a workspace…"), systemImage: "plus") { model.newWorkspace() }
                    .disabled(model.tabs.isEmpty)
            }
            Button(L("Nuova sottocartella…", "New subfolder…"), systemImage: "folder.badge.plus") { model.newSecFolder(sec, in: path) }
            Divider()
            Button(L("Rinomina…", "Rename…"), systemImage: "pencil") { model.renameSecFolder(sec, path) }
            Button(L("Elimina cartella…", "Delete folder…"), systemImage: "trash", role: .destructive) { model.deleteSecFolder(sec, path) }
        } else if ids.count == 1, let id = ids.first, let w = model.workspace(AppModel.wsID(id)) {
            Button(L("Apri", "Open"), systemImage: "play") { model.openWorkspace(w) }
            Button(L("Apri chiudendo le altre sessioni", "Open closing the other sessions"), systemImage: "square.grid.2x2") { model.openWorkspace(w, closeOthers: true) }
            if !w.isLast {
            Button(L("Aggiorna con le schede aperte", "Update with the open tabs"), systemImage: "arrow.triangle.2.circlepath") { model.updateWorkspace(w) }.disabled(model.openConnIDs.isEmpty)
            Divider()
            Button(L("Rinomina…", "Rename…"), systemImage: "pencil") { model.renameWorkspace(w) }
            Button(w.favorite ? L("Togli dai Preferiti", "Remove from Favorites") : L("Aggiungi ai Preferiti", "Add to Favorites"), systemImage: w.favorite ? "star.slash" : "star") {
                model.setWorkspaceFavorite(w, !w.favorite)
            }
            SecMoveMenu(sec: .ws, ids: [w.id], current: w.folder)
            Divider()
            Button(L("Elimina…", "Delete…"), systemImage: "trash", role: .destructive) { model.deleteWorkspace(w) }
            }
        } else if ids.count == 1, let id = ids.first, id.hasPrefix("g:"), let g = model.gateway(UInt64(id.dropFirst(2))) {
            Button(L("Proprietà…", "Properties…"), systemImage: "pencil") { model.editingGateway = g }
            Divider()
            Button(L("Elimina gateway…", "Delete gateway…"), systemImage: "trash", role: .destructive) { model.deleteGateway(g) }
        } else if ids.count == 1, let id = ids.first, id.hasPrefix("k:"), let c = model.credentials.first(where: { "k:\($0.id)" == id }) {
            Button(L("Proprietà…", "Properties…"), systemImage: "pencil") { model.editingCredential = c }
            Button(L("Duplica", "Duplicate"), systemImage: "doc.on.doc") { model.duplicateCredential(c) }
            SecMoveMenu(sec: .cred, ids: [c.id], current: c.folder)
            Menu(L("Copia negli appunti", "Copy to clipboard"), systemImage: "doc.on.doc") {
                Button(L("Nome", "Name"), systemImage: "textformat") { model.copyText(c.name, L("Nome copiato: \(c.name)", "Name copied: \(c.name)")) }
                if !c.username.isEmpty {
                    let u = c.domain.isEmpty ? c.username : "\(c.domain)\\\(c.username)"
                    Button(L("Nome utente", "Username"), systemImage: "person") { model.copyText(u, L("Nome utente copiato: \(u)", "Username copied: \(u)")) }
                }
            }
            Divider()
            Button(L("Elimina profilo…", "Delete profile…"), systemImage: "trash", role: .destructive) { model.deleteCredential(c) }
        } else if !conns.isEmpty {
            connMenu(conns)
        }
    }

    @ViewBuilder private func folderMenu(_ path: String) -> some View {
        let inside = model.connections.filter { normGroup($0.group) == path || normGroup($0.group).hasPrefix(path + "/") }
        Button(L("Connetti tutte (\(inside.count))", "Connect all (\(inside.count))"), systemImage: "play") { model.openAll(inside) }.disabled(inside.isEmpty)
        Divider()
        newMenu(in: path)
        Button(L("Nuova sottocartella…", "New subfolder…"), systemImage: "folder.badge.plus") { model.newFolder(in: path) }
        Divider()
        Button(L("Rinomina…", "Rename…"), systemImage: "pencil") { model.renameFolder(path) }
        Button(L("Ordina alfabeticamente", "Sort alphabetically"), systemImage: "textformat.abc") { model.sortAlpha("folder", path: path) }
        ColorMenu(meta: meta) { model.setFolderStyle(path, color: $0) }
        IconMenu(meta: meta) { model.setFolderStyle(path, icon: $0) }
        MoveMenu(exclude: path) { model.moveFolder(path, to: $0) }
        Divider()
        Button(L("Elimina cartella…", "Delete folder…"), systemImage: "trash", role: .destructive) { model.deleteFolder(path) }
    }

    @ViewBuilder private func connMenu(_ conns: [Conn]) -> some View {
        Button(conns.count == 1 ? L("Connetti", "Connect") : L("Connetti tutte (\(conns.count))", "Connect all (\(conns.count))"), systemImage: "play") { model.openAll(conns) }
        if conns.count == 1, let c = conns.first {
            if c.protocol == .rdp {
                Button(L("Apri in Windows App", "Open in Windows App"), systemImage: "arrow.up.forward.app") { model.openExternal(c) }
            } else if c.protocol == .vnc {
                Button(L("Apri in Condivisione schermo", "Open in Screen Sharing"), systemImage: "arrow.up.forward.app") { model.openExternal(c) }
            }
            CommandsMenu(conn: c)
            Divider()
            Button(L("Proprietà…", "Properties…"), systemImage: "pencil") { model.editing = c }
            Button(L("Duplica", "Duplicate"), systemImage: "doc.on.doc") { model.duplicate(c) }
            Button(c.favorite ? L("Togli dai Preferiti", "Remove from Favorites") : L("Aggiungi ai Preferiti", "Add to Favorites"), systemImage: c.favorite ? "star.slash" : "star") {
                model.toggleFavorite(c)
            }
            Menu(L("Copia negli appunti", "Copy to clipboard"), systemImage: "doc.on.doc") {
                Button(L("Nome utente", "Username"), systemImage: "person") { model.copyLogin(c, password: false) }
                Button("Password", systemImage: "key") { model.copyLogin(c, password: true) }
                Divider()
                Button(L("Indirizzo (\(c.address))", "Address (\(c.address))"), systemImage: "point.3.filled.connected.trianglepath.dotted") { model.copyText(c.address, L("Indirizzo copiato: \(c.address)", "Address copied: \(c.address)")) }
                if c.host != c.address { Button("Host (\(c.host))", systemImage: "globe") { model.copyText(c.host, L("Host copiato: \(c.host)", "Host copied: \(c.host)")) } }
                Button(L("Nome", "Name"), systemImage: "textformat") { model.copyText(c.name, L("Nome copiato: \(c.name)", "Name copied: \(c.name)")) }
            }
        } else {
            Button(L("Accendi (Wake-on-LAN)", "Wake up (Wake-on-LAN)"), systemImage: "power") { model.wake(conns) }
        }
        WorkspaceMenu(conns: conns)
        if conns.contains(where: { $0.protocol != .local }) {
            Menu(L("Credenziale", "Credential"), systemImage: "key") {
                Button(L("Automatica (regole)", "Automatic (rules)"), systemImage: "bolt") { model.assignCredential(0, to: conns) }
                if !model.credentials.isEmpty { Divider() }
                ForEach(model.credentials) { cr in
                    Button {
                        model.assignCredential(cr.id, to: conns)
                    } label: {
                        let on = conns.allSatisfy { $0.credential == cr.name }
                        Text(cr.folder.isEmpty ? cr.name : "\(cr.folder) › \(cr.name)") + Text(on ? "  ✓" : "")
                    }
                }
                Divider()
                Button(L("Elemento 1Password…", "1Password item…"), systemImage: "lock") { model.opLinkTarget = OpLinkTarget(conns: conns.map(\.id)) }
            }
            Menu(L("Gateway SSH", "SSH gateway"), systemImage: "point.3.filled.connected.trianglepath.dotted") {
                Button(L("Nessuno (collegamento diretto)", "None (direct connection)") + (conns.allSatisfy { ($0.ssh_gateway ?? 0) == 0 } ? "  ✓" : "")) { model.assignGateway(0, to: conns) }
                if !model.gateways.isEmpty { Divider() }
                ForEach(model.gateways) { g in
                    Button(g.name + (conns.allSatisfy { $0.ssh_gateway == g.id } ? "  ✓" : "")) { model.assignGateway(g.id, to: conns) }
                }
                Divider()
                Button(L("Nuovo gateway SSH…", "New SSH gateway…"), systemImage: "point.3.filled.connected.trianglepath.dotted") { model.newGateway() }
            }
        }
        Divider()
        ColorMenu(meta: meta) { model.setStyle(conns, color: $0) }
        IconMenu(meta: meta) { model.setStyle(conns, icon: $0) }
        MoveMenu(exclude: nil) { model.moveConnections(conns.map(\.id), to: $0) }
        Divider()
        Button(conns.count == 1 ? L("Elimina", "Delete") : L("Elimina (\(conns.count))", "Delete (\(conns.count))"), systemImage: "trash", role: .destructive) {
            model.delete(conns)
        }
    }

    @ViewBuilder private func newMenu(in folder: String) -> some View {
        Menu(L("Nuova connessione", "New connection"), systemImage: "plus") {
            ForEach(Proto.allCases) { p in
                Button { model.newConnection(p, in: folder) } label: { Label(p.label, systemImage: p.symbol) }
            }
        }
    }
}

/// Intestazione di sezione con il pulsante "+" (menu).
struct SectionHeader<MenuContent: View>: View {
    let title: String
    let glyph: Glyph
    let color: SwiftUI.Color
    let count: Int
    @ViewBuilder var menu: () -> MenuContent
    @State private var hover = false

    init(title: String, glyph: Glyph, color: SwiftUI.Color = WinPalette.textDim, count: Int, @ViewBuilder menu: @escaping () -> MenuContent = { EmptyView() }) {
        self.title = title
        self.glyph = glyph
        self.color = color
        self.count = count
        self.menu = menu
    }

    /// Come su Windows: glifo colorato, titolo in maiuscolo, numero di elementi.
    var body: some View {
        HStack(spacing: 5) {
            GlyphView(glyph: glyph, color: color, size: 12)
            Text(title.uppercased()).font(.caption.bold())
            Spacer()
            if MenuContent.self != EmptyView.self && hover {
                Menu { menu() } label: { Image(systemName: "plus") }
                    .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
            } else {
                Text("\(count)").font(.caption.monospacedDigit()).foregroundStyle(.tertiary)
            }
        }
        .contentShape(Rectangle())
        .onHover { hover = $0 }
    }
}

/// Riga d'aiuto nelle sezioni vuote.
struct Hint: View {
    let text: String
    var body: some View {
        Text(text).font(.caption).foregroundStyle(.tertiary).selectionDisabled()
    }
}

/// Voce dell'albero con i figli (cartelle apribili, stato salvato come su Windows).
struct NodeView: View {
    @EnvironmentObject var model: AppModel
    let node: Node
    let dropTarget: (Node) -> String?

    var body: some View {
        if let children = node.children, !children.isEmpty {
            DisclosureGroup(isExpanded: model.isExpanded(node)) {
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
        Group {
            if let c = node.conn { ConnRow(conn: c) } else if let f = node.folder { FolderRow(folder: f, name: node.name) }
        }
        .tag(node.id)
        .draggable(node.id)
        .dropDestination(for: String.self) { items, _ in
            guard let target = dropTarget(node) else { return false }
            return model.drop(items, into: target)
        }
    }
}

struct ConnRow: View {
    @EnvironmentObject var model: AppModel
    let conn: Conn
    var showPath = false

    var body: some View {
        let open = model.openCount(conn.id)
        HStack(spacing: 7) {
            ConnBadge(conn: conn)
            Text(conn.name).lineLimit(1)
                .foregroundStyle(conn.isOff ? AnyShapeStyle(WinPalette.textFaint) : AnyShapeStyle(.primary))
            if showPath, !conn.group.isEmpty {
                Text(conn.group.replacingOccurrences(of: "/", with: " › ")).font(.caption).foregroundStyle(.secondary).lineLimit(1)
            } else if !conn.description.isEmpty {
                Text(conn.description).font(.caption).foregroundStyle(.secondary).lineLimit(1)
            }
            Spacer(minLength: 4)
            if open > 0 {
                HStack(spacing: 3) {
                    if open > 1 { Text("\(open)").font(.caption2.monospacedDigit()) }
                    Circle().fill(.green).frame(width: 7, height: 7)
                }
                .foregroundStyle(.secondary)
                .help(L("Sessioni aperte: \(open)", "Open sessions: \(open)"))
            }
        }
        .help(conn.isOff ? L("\(conn.address) — VM spenta", "\(conn.address) — VM powered off") : conn.address)
    }
}

struct FolderRow: View {
    @EnvironmentObject var model: AppModel
    let folder: Folder
    let name: String

    var body: some View {
        let n = model.connections.filter { normGroup($0.group) == folder.path || normGroup($0.group).hasPrefix(folder.path + "/") }.count
        let open = model.connections.contains { (normGroup($0.group) == folder.path || normGroup($0.group).hasPrefix(folder.path + "/")) && model.openCount($0.id) > 0 }
        HStack(spacing: 7) {
            GlyphView(glyph: Glyph.icon(folder.icon) ?? .folder, color: WinPalette.hex(folder.color) ?? WinPalette.folder)
            Text(name).lineLimit(1)
            Spacer(minLength: 4)
            if open { Circle().fill(.green).frame(width: 5, height: 5) }
            if n > 0 { Text("\(n)").font(.caption.monospacedDigit()).foregroundStyle(.tertiary) }
        }
    }
}

struct WorkspaceRow: View {
    @EnvironmentObject var model: AppModel
    let workspace: Workspace

    var body: some View {
        let open = workspace.items.filter { model.openCount($0) > 0 }.count
        HStack(spacing: 7) {
            GlyphView(glyph: workspace.isLast ? .history : .grid, color: WinPalette.accent)
            Text(workspace.name).lineLimit(1)
            Spacer(minLength: 4)
            if open > 0 { Circle().fill(.green).frame(width: 5, height: 5) }
            Text("\(workspace.items.count)").font(.caption.monospacedDigit()).foregroundStyle(.tertiary)
        }
    }
}

struct GatewayRow: View {
    let gateway: Gateway

    var body: some View {
        HStack(spacing: 7) {
            GlyphView(glyph: .network, color: WinPalette.ssh)
            Text(gateway.name).lineLimit(1)
            Text(gateway.host).font(.caption).foregroundStyle(.secondary).lineLimit(1)
            Spacer(minLength: 4)
            if gateway.used_by > 0 { Text("\(gateway.used_by)").font(.caption.monospacedDigit()).foregroundStyle(.tertiary) }
        }
    }
}

struct CredentialRow: View {
    let cred: CredView

    var body: some View {
        HStack(spacing: 7) {
            GlyphView(glyph: cred.source == "1password" ? .onePassword : .key)
            Text(cred.name).lineLimit(1)
            Spacer(minLength: 4)
            if cred.used_by > 0 { Text("\(cred.used_by)").font(.caption.monospacedDigit()).foregroundStyle(.tertiary) }
        }
    }
}

// MARK: - schede e pannelli di dettaglio

struct Detail: View {
    @EnvironmentObject var model: AppModel

    var body: some View {
        VStack(spacing: 0) {
            if !model.tabs.isEmpty, !model.sessionOnly {
                TabStrip()
            }
            ZStack {
                ForEach(model.tabs.filter { $0.detachedWindow == nil }) { t in
                    Group {
                        if let r = t as? RemoteTab { RemoteTabView(tab: r) } else if let tt = t as? TermTab { TermTabView(tab: tt) } else { SessionHost(view: t.hostView) }
                    }
                    .opacity(t.id == model.activeTab ? 1 : 0)
                    .allowsHitTesting(t.id == model.activeTab)
                }
                if model.activeTab == nil {
                    panel
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                        .background(Color(nsColor: .windowBackgroundColor))
                }
            }
        }
    }

    /// Pannello per la voce selezionata nell'albero.
    @ViewBuilder private var panel: some View {
        let sel = model.selection.count == 1 ? model.selection.first : nil
        if let c = model.selectedConn {
            Dashboard(conn: c).id(c.id)
        } else if let f = model.selectedFolder {
            FolderDashboard(path: f)
        } else if let s = sel, let w = model.workspace(AppModel.wsID(s)) {
            WorkspaceDashboard(workspace: w)
        } else if let s = sel, s.hasPrefix("g:"), let g = model.gateway(UInt64(s.dropFirst(2))) {
            GatewayDetail(gateway: g).id(g)
        } else if let s = sel, s.hasPrefix("k:"), let c = model.credentials.first(where: { "k:\($0.id)" == s }) {
            CredentialDetail(cred: c).id(c)
        } else if model.selection.count > 1 {
            ConnTable(conns: model.selectedConns)
        } else {
            HomeDashboard()
        }
    }
}

struct TabStrip: View {
    @EnvironmentObject var model: AppModel

    var body: some View {
        HStack(spacing: 0) {
            Button { model.activeTab = nil } label: {
                Image(systemName: "square.grid.2x2").frame(width: 34, height: 30)
            }
            .buttonStyle(.plain)
            .foregroundStyle(model.activeTab == nil ? Color.accentColor : .secondary)
            .help(L("Dashboard", "Dashboard"))
            Button { model.overviewOpen = true } label: {
                Image(systemName: "rectangle.3.group").frame(width: 30, height: 30)
            }
            .buttonStyle(.plain)
            .foregroundStyle(.secondary)
            .help(L("Panoramica delle sessioni (⌘⇧O)", "Sessions overview (⌘⇧O)"))
            Divider().frame(height: 18)
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 1) {
                    ForEach(model.tabs) { t in
                        TabButton(tab: t)
                            .draggable(t.id.uuidString)
                            .dropDestination(for: String.self) { ids, _ in
                                guard let s = ids.first, let id = UUID(uuidString: s) else { return false }
                                withAnimation(.snappy) { model.moveTab(id, before: t.id) }
                                return true
                            }
                    }
                }
                .padding(.horizontal, 4)
            }
        }
        .frame(height: 34)
        .background(.bar)
        .overlay(alignment: .bottom) { Divider() }
    }
}

struct TabButton: View {
    @EnvironmentObject var model: AppModel
    @ObservedObject var tab: SessionTab
    @State private var hover = false
    @State private var showInfo = false
    @State private var hoverTask: Task<Void, Never>?

    var body: some View {
        let active = tab.id == model.activeTab
        let conn = model.conn(tab.connID)
        let tint = SwiftUI.Color(hex: tab.color) ?? conn?.glyphColor ?? .gray
        HStack(spacing: 7) {
            if let c = conn { ConnBadge(conn: c, size: 15) }
            Text(tab.title).lineLimit(1)
            if tab.detachedWindow != nil {
                Image(systemName: "macwindow").font(.caption2).foregroundStyle(.secondary)
                    .help(L("In una finestra separata", "In a separate window"))
            }
            if let v = tab.via {
                Image(systemName: Glyph.network.menuSymbol).font(.caption2).foregroundStyle(.secondary)
                    .help(L("Via gateway SSH: \(v)", "Through SSH gateway: \(v)"))
            }
            ZStack {
                Circle().fill(tab.attention ? Color.orange : (tab.running ? Color.green : Color.secondary.opacity(0.6)))
                    .frame(width: tab.attention ? 9 : 7, height: tab.attention ? 9 : 7)
                    .opacity(hover ? 0 : 1)
                    .help(tab.attention ? L("Notifica da questa sessione", "Notification from this session") : "")
                Button { model.close(tab) } label: { Image(systemName: "xmark").font(.system(size: 9, weight: .bold)) }
                    .buttonStyle(.borderless)
                    .opacity(hover ? 1 : 0)
            }
            .frame(width: 14)
        }
        .padding(.leading, 9).padding(.trailing, 7).frame(height: 28)
        .background {
            RoundedRectangle(cornerRadius: 6)
                .fill(active ? tint.opacity(0.2) : (hover ? Color.primary.opacity(0.06) : .clear))
        }
        .overlay(alignment: .bottom) {
            if active || tab.color != nil { Capsule().fill(tint.opacity(active ? 1 : 0.6)).frame(height: 2.5).padding(.horizontal, 6) }
        }
        .contentShape(Rectangle())
        .onHover { on in
            hover = on
            hoverTask?.cancel()
            if on {
                // Come un tooltip: dopo una breve pausa con il mouse fermo sulla scheda.
                hoverTask = Task { @MainActor in
                    try? await Task.sleep(for: .milliseconds(650))
                    if !Task.isCancelled, hover { showInfo = true }
                }
            } else {
                showInfo = false
            }
        }
        .popover(isPresented: $showInfo, arrowEdge: .bottom) {
            TabInfoCard(tab: tab).environmentObject(model)
        }
        .onTapGesture { showInfo = false; model.show(tabID: tab.id) }
        .contextMenu {
            Button(L("Riconnetti", "Reconnect"), systemImage: "arrow.clockwise") { tab.reconnect() }.disabled(tab.running)
            if tab.detachedWindow == nil {
                Button(L("Sposta in una nuova finestra", "Move to a new window"), systemImage: "macwindow.badge.plus") { model.detach(tab) }
            } else {
                Button(L("Riporta nella finestra principale", "Back to the main window"), systemImage: "rectangle.on.rectangle") { model.reattach(tab) }
            }
            TabColorMenu(tab: tab)
            Button(L("Solo la sessione, a schermo intero", "Session only, full screen"), systemImage: "arrow.up.left.and.arrow.down.right") {
                model.show(tabID: tab.id); model.sessionOnly = true
            }
            if let r = tab as? RemoteTab, r.proto == .rdp {
                Button(L("Invia Ctrl+Alt+Canc", "Send Ctrl+Alt+Del"), systemImage: "keyboard") { r.ctrlAltDel() }.disabled(!tab.running)
            }
            if let c = conn, c.protocol != .local {
                Menu(L("Copia negli appunti", "Copy to clipboard"), systemImage: "doc.on.doc") {
                    Button(L("Nome utente", "Username"), systemImage: "person") { model.copyLogin(c, password: false) }
                    Button("Password", systemImage: "key") { model.copyLogin(c, password: true) }
                    Divider()
                    Button(L("Indirizzo (\(c.address))", "Address (\(c.address))"), systemImage: "point.3.filled.connected.trianglepath.dotted") { model.copyText(c.address, L("Indirizzo copiato: \(c.address)", "Address copied: \(c.address)")) }
                    Button(L("Nome", "Name"), systemImage: "textformat") { model.copyText(c.name, L("Nome copiato: \(c.name)", "Name copied: \(c.name)")) }
                }
            }
            if let c = conn {
                if c.id >= (1 << 60) {
                    Button(L("Salva come connessione…", "Save as connection…"), systemImage: "plus") { model.keepAdhoc(c) }
                } else {
                    Button(L("Mostra nell'albero", "Show in tree"), systemImage: "sidebar.left") { model.activeTab = nil; model.selection = ["c:\(c.id)"] }
                    CommandsMenu(conn: c)
                }
            }
            Divider()
            Button(L("Salva le schede come spazio di lavoro…", "Save the tabs as a workspace…"), systemImage: "plus") { model.newWorkspace() }
            Divider()
            Button(L("Chiudi", "Close"), systemImage: "xmark") { model.close(tab) }
            if let t = tab as? TermTab, let p = t.spec.persist {
                Button(L("Termina la sessione \(p.tool) e chiudi", "End the \(p.tool) session and close"), systemImage: "xmark.octagon") { t.killPersistentAndClose() }
            }
            Button(L("Chiudi le altre", "Close the others"), systemImage: "xmark.square") { model.tabs.filter { $0.id != tab.id }.forEach(model.close) }
        }
    }
}

/// Pannello della connessione selezionata: intestazione, azioni, proprietà, note.
struct Dashboard: View {
    @EnvironmentObject var model: AppModel
    let conn: Conn

    var body: some View {
        let c = conn
        let sessions = model.tabs.filter { $0.connID == c.id }
        VStack(spacing: 0) {
            DetailHeader(glyph: c.glyph, color: c.glyphColor,
                         title: c.name, subtitle: "\(c.protocol.label)  ·  \(c.address)") {
                CommandsMenu(conn: c).fixedSize()
                Button(L("Proprietà", "Properties")) { model.editing = c }
                Button { model.open(c) } label: { Label(L("Connetti", "Connect"), systemImage: "play.fill") }
                    .keyboardShortcut(.defaultAction).controlSize(.large).buttonStyle(.borderedProminent)
            }
            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    if !sessions.isEmpty {
                        GroupBox {
                            VStack(alignment: .leading, spacing: 6) {
                                ForEach(sessions) { t in
                                    HStack {
                                        Circle().fill(t.running ? .green : .secondary).frame(width: 7, height: 7)
                                        Text(t.title)
                                        Spacer()
                                        Button(L("Vai", "Go")) { model.activeTab = t.id; t.focus() }
                                    }
                                }
                            }
                            .padding(4)
                        } label: { Label(L("Sessioni aperte", "Open sessions"), systemImage: "dot.radiowaves.left.and.right") }
                    }
                    GroupBox {
                        Grid(alignment: .leading, horizontalSpacing: 18, verticalSpacing: 9) {
                            field(L("Cartella", "Folder"), c.group.replacingOccurrences(of: "/", with: " › "))
                            field("Host", c.host)
                            field(L("Utente", "User"), c.domain.isEmpty ? c.username : "\(c.domain)\\\(c.username)")
                            field(L("Credenziale", "Credential"), c.credential.isEmpty ? (c.has_password ? L("password salvata nel Portachiavi", "password saved in the Keychain") : "") : c.credential)
                            field(L("Descrizione", "Description"), c.description)
                            if c.synced { field("vCenter", L("sincronizzata", "synced")) }
                            if c.last_used > 0 {
                                field(L("Ultimo uso", "Last used"), Date(timeIntervalSince1970: TimeInterval(c.last_used)).formatted(.relative(presentation: .named)))
                            }
                        }
                        .padding(6)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    } label: { Label(L("Proprietà", "Properties"), systemImage: "info.circle") }
                    if c.vm != nil { VmCard(conn: c) }
                    if !c.notes.isEmpty {
                        GroupBox {
                            Text(c.notes).frame(maxWidth: .infinity, alignment: .leading).textSelection(.enabled).padding(6)
                        } label: { Label(L("Note", "Notes"), systemImage: "note.text") }
                    }
                }
                .padding(24)
                .frame(maxWidth: 820, alignment: .leading)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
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
