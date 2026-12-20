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
    let view: LocalProcessTerminalView
    let spec: SessionSpec

    init(connID: UInt64, spec: SessionSpec) {
        self.spec = spec
        view = LocalProcessTerminalView(frame: NSRect(x: 0, y: 0, width: 800, height: 500))
        super.init(connID: connID, title: spec.title ?? "Omnix")
        view.processDelegate = self
        view.font = NSFont.monospacedSystemFont(ofSize: 13, weight: .regular)
        start()
    }

    func start() {
        var env = ProcessInfo.processInfo.environment
        env["TERM"] = "xterm-256color"
        env["COLORTERM"] = "truecolor"
        env["LANG"] = env["LANG"] ?? "en_US.UTF-8"
        for (k, v) in spec.env ?? [:] { env[k] = v }
        if env["OMNIX_ASKPASS"] != nil, let exe = Bundle.main.executablePath {
            env["SSH_ASKPASS"] = exe
        }
        let vars = env.map { "\($0.key)=\($0.value)" }
        // Shell di login: PATH dell'utente (Homebrew, ~/.local/bin) anche per ssh, herdr, mosh.
        let shell = ProcessInfo.processInfo.environment["SHELL"] ?? "/bin/zsh"
        view.startProcess(executable: shell, args: ["-l", "-c", spec.command ?? "exec $SHELL -l"], environment: vars, execName: nil, currentDirectory: spec.cwd)
        running = true
    }

    override var hostView: NSView { view }

    override func close() {
        if running { view.terminate() }
    }

    override func reconnect() {
        guard !running else { return }
        view.feed(text: "\u{1b}c")
        start()
    }

    nonisolated func sizeChanged(source: LocalProcessTerminalView, newCols: Int, newRows: Int) {}
    nonisolated func setTerminalTitle(source: LocalProcessTerminalView, title: String) {}
    nonisolated func hostCurrentDirectoryUpdate(source: TerminalView, directory: String?) {}
    nonisolated func processTerminated(source: TerminalView, exitCode: Int32?) {
        Task { @MainActor in
            self.running = false
            let note = L("\r\n[Omnix] Sessione terminata (codice \(exitCode ?? -1)). ⌘R per riconnettere.\r\n",
                         "\r\n[Omnix] Session ended (code \(exitCode ?? -1)). ⌘R to reconnect.\r\n")
            self.view.feed(text: note)
        }
    }
}

@MainActor
final class AppModel: ObservableObject {
    @Published var library = Library(data_path: "")
    @Published var search = ""
    @Published var selection: String?
    @Published var tabs: [SessionTab] = []
    @Published var activeTab: UUID?
    @Published var editing: Conn?
    @Published var errorText: String?

    init() {
        Core.setLanguage()
        reload()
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

    func conn(_ id: UInt64?) -> Conn? { connections.first { $0.id == id } }

    var selectedConn: Conn? {
        guard let s = selection, s.hasPrefix("c:"), let id = UInt64(s.dropFirst(2)) else { return nil }
        return conn(id)
    }

    func reload() {
        library = Core.load()
        if let e = library.error { errorText = e }
    }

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
            let conns = connections.filter { $0.group.trimmingCharacters(in: CharacterSet(charactersIn: "/")) == path }
                .sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
                .map { Node(id: "c:\($0.id)", name: $0.name, conn: $0) }
            return subs + conns
        }
        let favs = connections.filter(\.favorite).sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
        if !favs.isEmpty {
            root.append(Node(id: "favorites", name: L("Preferiti", "Favorites"),
                             children: favs.map { Node(id: "fav:\($0.id)", name: $0.name, conn: $0) }))
        }
        root += children(of: "")
        return root
    }

    /// Risultati della ricerca: nome, host, utente, cartella, descrizione.
    var searchResults: [Node] {
        let words = search.lowercased().split(separator: " ")
        return connections.filter { c in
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
            let t = TermTab(connID: c.id, spec: spec)
            tabs.append(t)
            activeTab = t.id
        case "rdp", "vnc":
            let t = RemoteTab(connID: c.id, proto: spec.kind == "rdp" ? .rdp : .vnc, title: spec.title ?? c.name)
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
        if let i = tabs.firstIndex(where: { $0.id == t.id }) {
            tabs.remove(at: i)
            if activeTab == t.id { activeTab = tabs.indices.contains(i) ? tabs[i].id : tabs.last?.id }
        }
    }

    func reconnect() {
        activeSession?.reconnect()
    }

    // MARK: modifiche

    func newConnection(_ p: Proto) {
        let group = selectedConn?.group ?? (selection?.hasPrefix("f:") == true ? String(selection!.dropFirst(2)) : "")
        editing = Conn(id: 0, name: "", group: group, protocol: p, host: "", port: 0, address: "", username: "", description: "", notes: "",
                       favorite: false, synced: false, color: nil, icon: nil, credential: "", has_password: false, last_used: 0,
                       domain: "", identity_file: "", extra_args: "", persist: .none, start_dir: "")
    }

    func delete(_ c: Conn) {
        let alert = NSAlert()
        alert.messageText = L("Eliminare «\(c.name)»?", "Delete \"\(c.name)\"?")
        alert.alertStyle = .warning
        alert.addButton(withTitle: L("Elimina", "Delete"))
        alert.addButton(withTitle: L("Annulla", "Cancel"))
        guard alert.runModal() == .alertFirstButtonReturn else { return }
        if let e = Core.delete(c.id) { errorText = e }
        reload()
    }

    func toggleFavorite(_ c: Conn) {
        if case .failure(let e) = Core.save(["id": c.id, "favorite": !c.favorite]) { errorText = e.localizedDescription }
        reload()
    }
}
