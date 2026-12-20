// Omnix per iPad: connessioni (le stesse del Mac e di Windows, stesso formato di file), sessioni
// SSH, RDP e VNC integrate. La logica è nella libreria Rust omnix-ffi, come sul Mac.
import COmnix
import SwiftUI

@main
struct OmnixPadApp: App {
    @StateObject private var model = PadModel()

    var body: some Scene {
        WindowGroup {
            PadRoot().environmentObject(model)
        }
    }
}

/// Domanda con un campo di testo (nome di cartella, ecc.).
struct TextPrompt: Identifiable {
    let id = UUID()
    var title: String
    var message = ""
    var text = ""
    var action: (String) -> Void
}

/// Cosa si sta modificando nel foglio dell'editor.
struct EditTarget: Identifiable {
    let id = UUID()
    var connID: UInt64
    var folder = ""
    var proto: Proto = .ssh
}

@MainActor
final class PadModel: ObservableObject {
    @Published var library = Library(data_path: "")
    @Published var search = ""
    @Published var tabs: [PadTab] = []
    @Published var active: PadTab?
    @Published var showSessions = false
    @Published var errorText: String?
    @Published var editing: EditTarget?
    @Published var prompt: TextPrompt?
    @Published var showSettings = false
    @Published var selection: UInt64?

    init() {
        Core.setLanguage()
        DataFolder.restore()
        reload()
        // Omnix --connect "Nome connessione" (come sul Mac e su Windows).
        let args = ProcessInfo.processInfo.arguments
        if let i = args.firstIndex(of: "--connect"), i + 1 < args.count {
            let name = args[i + 1]
            if let c = connections.first(where: { $0.name.caseInsensitiveCompare(name) == .orderedSame }) {
                DispatchQueue.main.async { self.open(c) }
            }
        }
    }

    func reload() {
        library = Core.load()
        if let e = library.error { errorText = e }
    }

    @discardableResult
    func report<T>(_ r: Result<T, Error>) -> T? {
        switch r {
        case .success(let v): return v
        case .failure(let e): errorText = e.localizedDescription; return nil
        }
    }

    var connections: [Conn] { (library.connections ?? []).filter { $0.hidden != true } }
    var favorites: [Conn] { connections.filter(\.favorite).sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending } }

    var allFolders: [String] {
        let all = Set((library.folders ?? []).map { normGroup($0.path) } + connections.map { normGroup($0.group) })
        var out = Set<String>()
        for p in all where !p.isEmpty {
            let parts = p.split(separator: "/")
            for i in 1...parts.count { out.insert(parts[0..<i].joined(separator: "/")) }
        }
        return out.sorted { $0.localizedStandardCompare($1) == .orderedAscending }
    }

    /// Sottocartelle dirette di `parent` ("" = radice).
    func folders(in parent: String) -> [String] {
        allFolders.filter { p in
            parent.isEmpty ? !p.contains("/") : (p.hasPrefix(parent + "/") && !p.dropFirst(parent.count + 1).contains("/"))
        }
    }

    func conns(in folder: String) -> [Conn] {
        connections.filter { normGroup($0.group) == folder }.sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
    }

    var results: [Conn] {
        let words = search.lowercased().split(separator: " ")
        return connections.filter { c in
            c.hidden_search != true && words.allSatisfy { "\(c.name) \(c.host) \(c.username) \(c.group) \(c.description)".lowercased().contains($0) }
        }
    }

    // MARK: sessioni

    func open(_ c: Conn) {
        switch c.protocol {
        case .rdp, .vnc:
            if let t = tabs.first(where: { $0.connID == c.id && !$0.isClosed }) {
                show(t)
                return
            }
            add(PadSession(conn: c))
        case .ssh:
            add(PadTermSession(conn: c, index: tabs.filter { $0.connID == c.id }.count + 1))
        case .local:
            errorText = L("Sull'iPad non c'è un terminale locale: le connessioni «Locale» si aprono solo sul Mac e su Windows.",
                          "There is no local terminal on iPad: \"Local\" connections open only on Mac and Windows.")
        }
    }

    private func add(_ t: PadTab) {
        tabs.append(t)
        show(t)
    }

    func show(_ t: PadTab) {
        active = t
        showSessions = true
    }

    func close(_ t: PadTab) {
        t.disconnect()
        let i = tabs.firstIndex { $0 === t } ?? 0
        tabs.removeAll { $0 === t }
        if active === t {
            active = tabs.isEmpty ? nil : tabs[min(i, tabs.count - 1)]
        }
        if tabs.isEmpty { showSessions = false }
    }

    // MARK: connessioni e cartelle

    func toggleFavorite(_ c: Conn) {
        report(Core.save(["id": c.id, "favorite": !c.favorite]))
        reload()
    }

    func duplicate(_ c: Conn) {
        report(Core.action("conn.duplicate", ["id": c.id]))
        reload()
    }

    func delete(_ c: Conn) {
        report(Core.action("conn.delete", ["ids": [c.id]]))
        if selection == c.id { selection = nil }
        reload()
    }

    func newFolder(in parent: String) {
        prompt = TextPrompt(title: parent.isEmpty ? L("Nuova cartella", "New folder") : L("Nuova sottocartella", "New subfolder")) { [weak self] name in
            guard let self else { return }
            self.report(Core.action("folder.create", ["parent": parent, "name": name]))
            self.reload()
        }
    }

    func renameFolder(_ path: String) {
        prompt = TextPrompt(title: L("Rinomina cartella", "Rename folder"), text: String(path.split(separator: "/").last ?? "")) { [weak self] name in
            guard let self else { return }
            self.report(Core.action("folder.rename", ["path": path, "name": name]))
            self.reload()
        }
    }

    func deleteFolder(_ path: String, all: Bool) {
        report(Core.action("folder.delete", ["path": path, "mode": all ? "all" : "up"]))
        reload()
    }
}

// MARK: - cartella dei dati condivisa (iCloud Drive, File)

/// La cartella scelta con «File» resta accessibile tra un avvio e l'altro tramite un segnalibro.
enum DataFolder {
    private static let key = "dataFolderBookmark"
    private static var current: URL?

    /// All'avvio: riapre l'accesso alla cartella scelta.
    static func restore() {
        guard let data = UserDefaults.standard.data(forKey: key) else { return }
        var stale = false
        guard let url = try? URL(resolvingBookmarkData: data, bookmarkDataIsStale: &stale) else { return }
        guard url.startAccessingSecurityScopedResource() else { return }
        current = url
        if stale, let fresh = try? url.bookmarkData() { UserDefaults.standard.set(fresh, forKey: key) }
        // Il percorso può cambiare (contenitore dell'app): si riallinea la libreria Rust.
        if case .success(let s) = Core.action("settings.get"), (s["custom_dir"] as? String) != url.path {
            Core.action("data.move", ["dir": url.path, "mode": "use"])
        }
        try? FileManager.default.startDownloadingUbiquitousItem(at: url.appendingPathComponent("connections.json"))
    }

    /// Usa la cartella scelta: `useExisting` = tiene il file che c'è già là.
    static func choose(_ url: URL, useExisting: Bool) -> Result<[String: Any], Error> {
        guard url.startAccessingSecurityScopedResource() else { return .failure(CoreError(L("Accesso alla cartella negato.", "Access to the folder denied."))) }
        current?.stopAccessingSecurityScopedResource()
        current = url
        if let b = try? url.bookmarkData() { UserDefaults.standard.set(b, forKey: key) }
        return Core.action("data.move", ["dir": url.path, "mode": useExisting ? "use" : "replace"])
    }

    /// Torna alla cartella dell'app, portando con sé i dati attuali.
    static func reset() -> Result<[String: Any], Error> {
        let r = Core.action("data.move", ["dir": "", "mode": "replace"])
        current?.stopAccessingSecurityScopedResource()
        current = nil
        UserDefaults.standard.removeObject(forKey: key)
        return r
    }

    static func hasData(_ url: URL) -> Bool {
        _ = url.startAccessingSecurityScopedResource()
        defer { url.stopAccessingSecurityScopedResource() }
        return FileManager.default.fileExists(atPath: url.appendingPathComponent("connections.json").path)
    }
}

// MARK: - viste

struct PadRoot: View {
    @EnvironmentObject var model: PadModel
    @State private var deleting: String?

    var body: some View {
        NavigationSplitView {
            List(selection: $model.selection) {
                if !model.search.isEmpty {
                    Section(L("Risultati", "Results")) {
                        ForEach(model.results) { ConnLine(conn: $0, showPath: true).tag($0.id) }
                    }
                } else {
                    if !model.tabs.isEmpty {
                        Section(L("Sessioni aperte", "Open sessions")) {
                            ForEach(model.tabs) { t in
                                Button { model.show(t) } label: { TabLine(tab: t) }
                            }
                        }
                    }
                    if !model.favorites.isEmpty {
                        Section {
                            ForEach(model.favorites) { ConnLine(conn: $0).tag($0.id) }
                        } header: { PadSectionHeader(title: L("Preferiti", "Favorites"), glyph: .starFill, color: WinPalette.star, count: model.favorites.count) }
                    }
                    Section {
                        FolderTree(parent: "", deleting: $deleting)
                        if model.connections.isEmpty {
                            Text(L("Nessuna connessione. Creane una con +, oppure scegli in Impostazioni la cartella dei dati condivisa con il Mac o con Windows.",
                                   "No connections. Create one with +, or choose in Settings the data folder shared with the Mac or Windows."))
                                .font(.callout).foregroundStyle(.secondary)
                        }
                    } header: { PadSectionHeader(title: L("Connessioni", "Connections"), glyph: .globe, count: model.connections.count) }
                }
            }
            .navigationTitle("Omnix")
            .searchable(text: $model.search, prompt: L("Cerca", "Search"))
            .refreshable { model.reload() }
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button { model.showSettings = true } label: { Image(systemName: "gearshape") }
                }
                ToolbarItem(placement: .topBarTrailing) {
                    NewMenu(folder: "")
                }
            }
        } detail: {
            if let c = model.connections.first(where: { $0.id == model.selection }) {
                ConnDetail(conn: c)
            } else {
                ContentUnavailableView("Omnix", systemImage: "rectangle.connected.to.line.below",
                                       description: Text(L("Scegli una connessione.", "Choose a connection.")))
            }
        }
        .fullScreenCover(isPresented: $model.showSessions) {
            SessionsView().environmentObject(model)
        }
        .sheet(item: $model.editing) { e in
            PadEditor(target: e).environmentObject(model)
        }
        .sheet(isPresented: $model.showSettings) {
            PadSettings().environmentObject(model)
        }
        .alert(model.prompt?.title ?? "", isPresented: Binding { model.prompt != nil } set: { if !$0 { model.prompt = nil } }) {
            TextField(L("Nome", "Name"), text: Binding { model.prompt?.text ?? "" } set: { model.prompt?.text = $0 })
            Button(L("Annulla", "Cancel"), role: .cancel) {}
            Button("OK") {
                if let p = model.prompt, !p.text.trimmingCharacters(in: .whitespaces).isEmpty { p.action(p.text.trimmingCharacters(in: .whitespaces)) }
            }
        } message: { Text(model.prompt?.message ?? "") }
        .confirmationDialog(L("Eliminare la cartella «\(deleting ?? "")»?", "Delete the folder \"\(deleting ?? "")\"?"),
                            isPresented: Binding { deleting != nil } set: { if !$0 { deleting = nil } }, titleVisibility: .visible) {
            Button(L("Elimina e sposta il contenuto su di un livello", "Delete and move the content up one level")) {
                if let d = deleting { model.deleteFolder(d, all: false) }
            }
            Button(L("Elimina anche le connessioni", "Delete the connections too"), role: .destructive) {
                if let d = deleting { model.deleteFolder(d, all: true) }
            }
        }
        .alert("Omnix", isPresented: Binding { model.errorText != nil } set: { if !$0 { model.errorText = nil } }) {
            Button("OK") {}
        } message: { Text(model.errorText ?? "") }
    }
}

/// Menu «+»: nuova connessione (per protocollo) o cartella.
struct NewMenu: View {
    @EnvironmentObject var model: PadModel
    let folder: String

    var body: some View {
        Menu {
            ForEach([Proto.ssh, .rdp, .vnc]) { p in
                Button { model.editing = EditTarget(connID: 0, folder: folder, proto: p) } label: {
                    Label(L("Nuova connessione \(p.label)", "New \(p.label) connection"), systemImage: p.symbol)
                }
            }
            Divider()
            Button { model.newFolder(in: folder) } label: { Label(L("Nuova cartella", "New folder"), systemImage: "folder.badge.plus") }
        } label: { Image(systemName: "plus") }
    }
}

struct TabLine: View {
    @ObservedObject var tab: PadTab

    var body: some View {
        HStack {
            Image(systemName: "circle.fill").font(.caption2)
                .foregroundStyle(tab.phase == .connected ? .green : (tab.isClosed ? .gray : .orange))
            Image(systemName: tab.proto.symbol)
            Text(tab.title)
        }
    }
}

struct FolderTree: View {
    @EnvironmentObject var model: PadModel
    let parent: String
    @Binding var deleting: String?

    var body: some View {
        ForEach(model.folders(in: parent), id: \.self) { f in
            DisclosureGroup {
                FolderTree(parent: f, deleting: $deleting)
            } label: {
                Label { Text(String(f.split(separator: "/").last ?? "")) } icon: {
                    GlyphView(glyph: Glyph.icon(model.library.folders?.first { $0.path == f }?.icon) ?? .folder,
                              color: WinPalette.hex(model.library.folders?.first { $0.path == f }?.color) ?? WinPalette.folder)
                }
                    .contextMenu {
                        Button { model.editing = EditTarget(connID: 0, folder: f, proto: .ssh) } label: { Label(L("Nuova connessione qui", "New connection here"), systemImage: "plus") }
                        Button { model.newFolder(in: f) } label: { Label(L("Nuova sottocartella", "New subfolder"), systemImage: "folder.badge.plus") }
                        Button { model.renameFolder(f) } label: { Label(L("Rinomina", "Rename"), systemImage: "pencil") }
                        Button(role: .destructive) { deleting = f } label: { Label(L("Elimina", "Delete"), systemImage: "trash") }
                    }
            }
        }
        ForEach(model.conns(in: parent)) { ConnLine(conn: $0).tag($0.id) }
    }
}

struct ConnLine: View {
    @EnvironmentObject var model: PadModel
    let conn: Conn
    var showPath = false

    var body: some View {
        HStack(spacing: 10) {
            GlyphView(glyph: conn.glyph, color: conn.glyphColor, size: 20)
            VStack(alignment: .leading) {
                Text(conn.name)
                Text(showPath && !conn.group.isEmpty ? "\(conn.group.replacingOccurrences(of: "/", with: " › ")) · \(conn.address)" : conn.address)
                    .font(.caption).foregroundStyle(.secondary)
            }
            Spacer()
            if model.tabs.contains(where: { $0.connID == conn.id && !$0.isClosed }) {
                Image(systemName: "circle.fill").font(.caption2).foregroundStyle(.green)
            }
        }
        .contextMenu {
            Button { model.open(conn) } label: { Label(L("Connetti", "Connect"), systemImage: "play.fill") }
            Button { model.editing = EditTarget(connID: conn.id) } label: { Label(L("Modifica", "Edit"), systemImage: "pencil") }
            Button { model.toggleFavorite(conn) } label: {
                Label(conn.favorite ? L("Togli dai preferiti", "Remove from favorites") : L("Aggiungi ai preferiti", "Add to favorites"), systemImage: "star")
            }
            Button { model.duplicate(conn) } label: { Label(L("Duplica", "Duplicate"), systemImage: "plus.square.on.square") }
            Button(role: .destructive) { model.delete(conn) } label: { Label(L("Elimina", "Delete"), systemImage: "trash") }
        }
        .swipeActions {
            Button(role: .destructive) { model.delete(conn) } label: { Label(L("Elimina", "Delete"), systemImage: "trash") }
            Button { model.editing = EditTarget(connID: conn.id) } label: { Label(L("Modifica", "Edit"), systemImage: "pencil") }.tint(.blue)
        }
    }
}

struct ConnDetail: View {
    @EnvironmentObject var model: PadModel
    let conn: Conn

    var body: some View {
        Form {
            Section {
                HStack(spacing: 14) {
                    GlyphView(glyph: conn.glyph, color: conn.glyphColor, size: 34)
                    VStack(alignment: .leading) {
                        Text(conn.name).font(.title2.bold())
                        Text("\(conn.protocol.label) · \(conn.address)").foregroundStyle(.secondary)
                        if let via = conn.ssh_gateway_name, !via.isEmpty {
                            Label(L("via \(via)", "via \(via)"), systemImage: "arrow.triangle.branch").font(.caption).foregroundStyle(.secondary)
                        }
                    }
                    Spacer()
                    Button(L("Connetti", "Connect")) { model.open(conn) }.buttonStyle(.borderedProminent)
                }
            }
            Section {
                if !conn.group.isEmpty { LabeledContent(L("Cartella", "Folder"), value: conn.group.replacingOccurrences(of: "/", with: " › ")) }
                if !conn.username.isEmpty { LabeledContent(L("Utente", "User"), value: conn.domain.isEmpty ? conn.username : "\(conn.domain)\\\(conn.username)") }
                if !conn.credential.isEmpty { LabeledContent(L("Credenziale", "Credential"), value: conn.credential) }
                LabeledContent(L("Password", "Password"), value: conn.has_password ? L("salvata nel Portachiavi", "saved in Keychain") : L("nessuna", "none"))
                if !conn.identity_file.isEmpty { LabeledContent(L("Chiave", "Key"), value: conn.identity_file) }
                if !conn.description.isEmpty { LabeledContent(L("Descrizione", "Description"), value: conn.description) }
                if let vm = conn.vm {
                    LabeledContent("vCenter", value: "\(vm.vcenter) · \(vm.on ? L("accesa", "on") : L("spenta", "off"))")
                    if !vm.os.isEmpty { LabeledContent(L("Sistema", "OS"), value: vm.os) }
                }
            }
            if !conn.notes.isEmpty {
                Section(L("Note", "Notes")) { Text(conn.notes) }
            }
        }
        .navigationTitle(conn.name)
        .toolbar {
            Button(L("Modifica", "Edit")) { model.editing = EditTarget(connID: conn.id) }
        }
    }
}

extension Conn {
    /// Nome del gateway SSH (dalla libreria dei gateway).
    var ssh_gateway_name: String? {
        guard let g = ssh_gateway, g != 0 else { return nil }
        return Meta.load().gateways.first { $0.id == g }?.name
    }
}

extension Color {
    init?(hexString: String?) {
        guard let h = hexString?.trimmingCharacters(in: CharacterSet(charactersIn: "#")), h.count == 6, let v = UInt32(h, radix: 16) else { return nil }
        self.init(red: Double((v >> 16) & 0xFF) / 255, green: Double((v >> 8) & 0xFF) / 255, blue: Double(v & 0xFF) / 255)
    }

    init(rgb: UInt32) {
        self.init(red: Double((rgb >> 16) & 0xFF) / 255, green: Double((rgb >> 8) & 0xFF) / 255, blue: Double(rgb & 0xFF) / 255)
    }
}

/// Intestazione di sezione come su Windows: glifo colorato, titolo in maiuscolo, numero.
struct PadSectionHeader: View {
    let title: String
    let glyph: Glyph
    var color: Color = WinPalette.textDim
    let count: Int

    var body: some View {
        HStack(spacing: 6) {
            GlyphView(glyph: glyph, color: color, size: 13)
            Text(title.uppercased()).font(.caption.bold())
            Spacer()
            Text("\(count)").font(.caption.monospacedDigit()).foregroundStyle(.tertiary)
        }
    }
}
