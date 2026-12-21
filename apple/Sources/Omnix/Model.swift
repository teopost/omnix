// Stato dell'app: connessioni (da omnix-core), albero delle cartelle e sessioni aperte.
import AppKit
import SwiftTerm
import SwiftUI

/// Voce dell'albero: cartella (con figli) o connessione.
struct Node: Identifiable, Hashable {
    var id: String
    var name: String
    var conn: Conn?
    var folder: Folder?
    var children: [Node]?
}

/// Scheda con un terminale (SSH o locale). La vista resta viva anche quando la scheda non è
/// in primo piano.
@MainActor
final class TermTab: SessionTab, LocalProcessTerminalViewDelegate {
    let view: OmnixTermView
    let spec: SessionSpec
    /// Titolo del terminale ("utente@host: /cartella"): cartella dei download.
    var termTitle = ""
    /// Notifica di fine comando: comando in corso e ultimo output.
    var cmdStart: (Date, String)?
    var cmdTimer: Timer?
    let lastOutput = OutputClock()

    /// Numero della sessione per la connessione (nome della sessione persistente: omnix-<id>-<n>).
    var index = 1
    /// Stato della sessione persistente.
    @Published var phase: PersistPhase = .waiting
    var retryUntil: Date?
    var retryTimer: Timer?
    var phaseTimer: Timer?
    var postTimer: Timer?
    var postQueue: [String] = []
    var killing = false
    var startedAt = Date()

    init(connID: UInt64, spec: SessionSpec, index: Int = 1) {
        self.spec = spec
        self.index = index
        view = OmnixTermView(frame: NSRect(x: 0, y: 0, width: 800, height: 500))
        super.init(connID: connID, title: spec.title ?? "Omnix")
        view.processDelegate = self
        view.tab = self
        view.font = NSFont.monospacedSystemFont(ofSize: 14, weight: .regular)
        let out = lastOutput
        view.setProcessOutputHandler { out.touch() }
        if let s = spec.style { view.apply(s) }
        start()
    }

    func start() {
        var env = ProcessInfo.processInfo.environment
        env["TERM"] = "xterm-256color"
        env["COLORTERM"] = "truecolor"
        env["LANG"] = env["LANG"] ?? "en_US.UTF-8"
        for (k, v) in spec.env ?? [:] { env[k] = v }
        if env["OMNIX_ASKPASS"] != nil || env["OMNIX_ASKPASS_HOPS"] != nil, let exe = Bundle.main.executablePath {
            env["SSH_ASKPASS"] = exe
        }
        let vars = env.map { "\($0.key)=\($0.value)" }
        // Shell di login: PATH dell'utente (Homebrew, ~/.local/bin) anche per ssh, herdr, mosh.
        let shell = ProcessInfo.processInfo.environment["SHELL"] ?? "/bin/zsh"
        view.startProcess(executable: shell, args: ["-l", "-c", spec.command ?? "exec $SHELL -l"], environment: vars, execName: nil, currentDirectory: spec.cwd)
        running = true
        sessionStarted()
    }

    override var hostView: NSView { view }

    override func close() {
        retryTimer?.invalidate(); phaseTimer?.invalidate(); postTimer?.invalidate(); cmdTimer?.invalidate()
        retryUntil = nil
        if running { view.terminate() }
    }

    override func reconnect() {
        guard !running else { return }
        retryTimer?.invalidate()
        retryTimer = nil
        view.feed(text: "\u{1b}c")
        start()
    }

    nonisolated func sizeChanged(source: LocalProcessTerminalView, newCols: Int, newRows: Int) {}
    nonisolated func setTerminalTitle(source: LocalProcessTerminalView, title: String) {
        Task { @MainActor in self.termTitle = title }
    }
    nonisolated func hostCurrentDirectoryUpdate(source: TerminalView, directory: String?) {}
    nonisolated func bellRang(source: LocalProcessTerminalView, style: BellStyle) {
        Task { @MainActor in
            if style.playsSound { source.playDefaultBell() }
            AppModel.shared?.notice(from: self, L("Campanella dal terminale", "Terminal bell"))
        }
    }
    nonisolated func notificationPosted(source: LocalProcessTerminalView, title: String, body: String) {
        Task { @MainActor in AppModel.shared?.notice(from: self, title.isEmpty ? body : "\(title): \(body)") }
    }
    nonisolated func processTerminated(source: TerminalView, exitCode: Int32?) {
        Task { @MainActor in
            self.running = false
            self.sessionEnded(code: exitCode ?? -1)
        }
    }
}

@MainActor
final class AppModel: ObservableObject {
    @Published var library = Library(data_path: "")
    @Published var search = ""
    @Published var selection = Set<String>()
    @Published var tabs: [SessionTab] = []
    @Published var activeTab: UUID? {
        didSet { tabs.first { $0.id == activeTab }?.attention = false }
    }
    @Published var editing: Conn?
    /// Gateway e profilo di credenziali aperti in una finestra ("Proprietà…").
    @Published var editingGateway: Gateway?
    @Published var editingCredential: CredView?
    /// Scelta dell'elemento 1Password per le connessioni del menu contestuale.
    @Published var opLinkTarget: OpLinkTarget?
    @Published var errorText: String?
    @Published var gateways: [Gateway] = []
    @Published var workspaces: [Workspace] = []
    /// «Ultima sessione»: le schede aperte all'ultima chiusura (come su Windows), da riaprire.
    @Published var lastSession: Workspace?
    @Published var credentials: [CredView] = []
    /// Cartelle delle sezioni Credenziali e Spazi di lavoro.
    @Published var credFolders: [String] = []
    @Published var wsFolders: [String] = []
    /// Messaggio breve in basso (Wake-on-LAN, salvataggi).
    @Published var toast: String?
    /// Ricerca rapida (⌘K).
    @Published var paletteOpen = false
    /// Righe «VCENTER» delle connessioni (attributi della VM), lette quando servono.
    var vmRowsCache: [UInt64: [VmRow]] = [:]
    /// Panoramica delle sessioni (⌘⇧O).
    @Published var overviewOpen = false
    /// Solo la sessione a schermo intero (senza pannello e schede), come Ctrl+Shift+Invio su Windows.
    @Published var sessionOnly = false
    /// Risultato di un comando in una finestra.
    @Published var output: CommandOutput?
    /// Connessioni al volo (connessione rapida), non salvate nel file dati.
    @Published var adhoc: [UInt64: Conn] = [:]

    nonisolated(unsafe) static weak var shared: AppModel?

    init() {
        Core.setLanguage()
        reload()
        Self.shared = self
        reopenLastSession()
        autoSyncVcenter()
        // Omnix --connect "Nome connessione" (come Omnix.exe su Windows).
        let args = CommandLine.arguments
        if let i = args.firstIndex(of: "--connect"), i + 1 < args.count {
            let name = args[i + 1]
            DispatchQueue.main.async {
                if let c = self.connections.first(where: { $0.name.caseInsensitiveCompare(name) == .orderedSame }) {
                    self.open(c)
                } else {
                    self.errorText = L("Connessione «\(name)» non trovata.", "Connection \"\(name)\" not found.")
                }
            }
        }
    }

    var connections: [Conn] { library.connections ?? [] }

    func conn(_ id: UInt64?) -> Conn? { connections.first { $0.id == id } ?? id.flatMap { adhoc[$0] } }

    /// Connessioni selezionate (anche dai Preferiti).
    var selectedConns: [Conn] {
        selection.compactMap { Self.connID($0) }.compactMap { conn($0) }
    }

    var selectedConn: Conn? { selection.count == 1 ? selectedConns.first : nil }

    /// Cartella selezionata (una sola).
    var selectedFolder: String? {
        guard selection.count == 1, let s = selection.first, s.hasPrefix("f:") else { return nil }
        return String(s.dropFirst(2))
    }

    /// "c:12" / "fav:12" → 12.
    static func connID(_ key: String) -> UInt64? {
        guard key.hasPrefix("c:") || key.hasPrefix("fav:"), let n = key.split(separator: ":").last else { return nil }
        return UInt64(n)
    }

    func reload() {
        vmRowsCache.removeAll()
        library = Core.load()
        if let e = library.error { errorText = e; return }
        gateways = (try? Core.action("gw.list", key: "gateways", as: [Gateway].self).get()) ?? []
        // Ordine del file dati (come su Windows): «Ordina alfabeticamente» lo ripristina.
        workspaces = (try? Core.action("ws.list", key: "workspaces", as: [Workspace].self).get()) ?? []
        if case .success(let r) = Core.action("session.last"), let ids = (r["items"] as? [NSNumber])?.map(\.uint64Value), !ids.isEmpty {
            lastSession = Workspace(id: Workspace.lastID, name: L("Ultima sessione", "Last session"), folder: "", favorite: false,
                                    active: (r["active"] as? NSNumber)?.uint64Value ?? 0, last_used: 0, items: ids)
        } else {
            lastSession = nil
        }
        credentials = (try? Core.action("cred.list", key: "credentials", as: [CredView].self).get()) ?? []
        loadSecFolders()
    }

    /// Mostra un messaggio breve che sparisce da solo.
    func notify(_ text: String) {
        toast = text
        DispatchQueue.main.asyncAfter(deadline: .now() + 4) { [weak self] in
            if self?.toast == text { self?.toast = nil }
        }
    }

    /// Sessioni aperte per connessione (pallino verde nell'albero).
    func openCount(_ id: UInt64) -> Int { tabs.filter { $0.connID == id }.count }

    // MARK: albero

    var tree: [Node] {
        var root: [Node] = []
        let folders = library.folders ?? []
        func children(of path: String) -> [Node] {
            let depth = path.isEmpty ? 0 : path.split(separator: "/").count
            let subs = folders.filter { f in
                let parts = f.path.split(separator: "/")
                return parts.count == depth + 1 && (path.isEmpty || f.path.hasPrefix(path + "/"))
            }
            .sorted { $0.path.localizedStandardCompare($1.path) == .orderedAscending }
            .map { f in Node(id: "f:" + f.path, name: String(f.path.split(separator: "/").last ?? ""), folder: f, children: children(of: f.path)) }
            let conns = connections.filter { normGroup($0.group) == path && $0.hidden != true }
                .sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
                .map { Node(id: "c:\($0.id)", name: $0.name, conn: $0) }
            // Ordine scelto a mano (come su Windows), poi cartelle e connessioni in ordine alfabetico.
            let order = library.order?[path] ?? []
            func rank(_ n: Node) -> Int {
                let key = n.folder != nil ? "f:\(n.name)" : n.id
                return order.firstIndex(of: key) ?? Int.max
            }
            return (subs + conns).enumerated().sorted { a, b in
                let (ra, rb) = (rank(a.element), rank(b.element))
                return ra != rb ? ra < rb : a.offset < b.offset
            }.map(\.element)
        }
        root += children(of: "")
        return root
    }

    var favorites: [Conn] {
        connections.filter(\.favorite).sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
    }

    /// Risultati della ricerca: nome, host, utente, cartella, descrizione.
    var searchResults: [Node] {
        let words = search.lowercased().split(separator: " ")
        return connections.filter { c in
            if c.hidden_search == true { return false }
            let hay = "\(c.name) \(c.host) \(c.username) \(c.group) \(c.description)".lowercased()
            return words.allSatisfy { hay.contains($0) }
        }
        .sorted { ($0.last_used, $1.name) > ($1.last_used, $0.name) }
        .map { Node(id: "c:\($0.id)", name: $0.name, conn: $0) }
    }

    // MARK: sessioni

    func open(_ c: Conn) {
        let tab = tabs.filter { $0.connID == c.id }.count + 1
        let id = c.id
        Task.detached {
            let spec = Core.session(id, tab: tab)
            await MainActor.run { self.launch(c, spec) }
        }
    }

    private func launch(_ c: Conn, _ spec: SessionSpec) {
        if let e = spec.error {
            errorText = e
            return
        }
        switch spec.kind {
        case "terminal":
            let t = TermTab(connID: c.id, spec: spec, index: tabs.filter { $0.connID == c.id }.count + 1)
            t.via = spec.via
            tabs.append(t)
            activeTab = t.id
        case "rdp", "vnc":
            let t = RemoteTab(connID: c.id, proto: spec.kind == "rdp" ? .rdp : .vnc, title: spec.title ?? c.name)
            if let v = spec.via { t.via = v }
            tabs.append(t)
            activeTab = t.id
        default:
            errorText = "?"
        }
        reload()
    }

    /// Apre la connessione con l'app esterna: Windows App (RDP) o Condivisione schermo (VNC).
    func openExternal(_ c: Conn) {
        let id = c.id
        Task.detached {
            let spec = Core.session(id, tab: 1)
            await MainActor.run {
                if let e = spec.error { self.errorText = e; return }
                if spec.kind == "rdp" {
                    let url = FileManager.default.temporaryDirectory.appendingPathComponent("Omnix-\(id).rdp")
                    do {
                        try (spec.rdp_file ?? "").write(to: url, atomically: true, encoding: .utf8)
                        if !NSWorkspace.shared.open(url) {
                            self.errorText = L("Nessuna app per i file .rdp: installa «Windows App» di Microsoft dal Mac App Store.",
                                               "No app for .rdp files: install Microsoft \"Windows App\" from the Mac App Store.")
                        }
                    } catch { self.errorText = error.localizedDescription }
                } else if let u = spec.url.flatMap(URL.init(string:)) {
                    NSWorkspace.shared.open(u)
                }
            }
        }
    }

    var activeSession: SessionTab? { tabs.first { $0.id == activeTab } }

    func close(_ t: SessionTab) {
        t.close()
        if let w = t.detachedWindow {
            t.detachedWindow = nil
            w.delegate = nil
            w.close()
        }
        if let i = tabs.firstIndex(where: { $0.id == t.id }) {
            tabs.remove(at: i)
            if activeTab == t.id { activeTab = tabs.indices.contains(i) ? tabs[i].id : tabs.last?.id }
        }
    }

    func cycleTab(_ d: Int) {
        guard !tabs.isEmpty else { return }
        let i = tabs.firstIndex { $0.id == activeTab } ?? (d > 0 ? -1 : tabs.count)
        let t = tabs[(i + d + tabs.count) % tabs.count]
        activeTab = t.id
        t.focus()
    }

    func reconnect() {
        activeSession?.reconnect()
    }

    // MARK: modifiche

    /// Cartella in cui creare: quella selezionata o quella della connessione selezionata.
    var currentFolder: String { selectedFolder ?? selectedConn.map { normGroup($0.group) } ?? "" }

    func newConnection(_ p: Proto, in folder: String? = nil) {
        let group = folder ?? currentFolder
        editing = Conn(id: 0, name: "", group: group, protocol: p, host: "", port: 0, address: "", username: "", description: "", notes: "",
                       favorite: false, synced: false, color: nil, icon: nil, credential: "", has_password: false, last_used: 0,
                       domain: "", identity_file: "", extra_args: "", persist: .none, start_dir: "")
    }

    func delete(_ list: [Conn]) {
        guard !list.isEmpty else { return }
        let alert = NSAlert()
        alert.messageText = list.count == 1 ? L("Eliminare «\(list[0].name)»?", "Delete \"\(list[0].name)\"?")
            : L("Eliminare le \(list.count) connessioni selezionate?", "Delete the \(list.count) selected connections?")
        alert.informativeText = L("Anche le password salvate nel Portachiavi.", "Their passwords saved in the Keychain too.")
        alert.alertStyle = .warning
        alert.addButton(withTitle: L("Elimina", "Delete"))
        alert.addButton(withTitle: L("Annulla", "Cancel"))
        guard alert.runModal() == .alertFirstButtonReturn else { return }
        report(Core.action("conn.delete", ["ids": list.map(\.id)]))
        selection = []
        reload()
    }

    func toggleFavorite(_ c: Conn) {
        if case .failure(let e) = Core.save(["id": c.id, "favorite": !c.favorite]) { errorText = e.localizedDescription }
        reload()
    }
}
