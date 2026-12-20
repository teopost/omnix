// Connessione rapida, comandi, Wake-on-LAN, spazi di lavoro, sessione precedente e gateway SSH.
// La logica sta in omnix-core (la stessa dell'app Windows); qui l'esecuzione e le domande.
import AppKit
import SwiftUI

// MARK: - risultato di un comando

/// Comando in esecuzione con l'output in una finestra.
@MainActor
final class CommandOutput: ObservableObject, Identifiable {
    let id = UUID()
    let title: String
    let commandLine: String
    @Published var text = ""
    @Published var running = true
    @Published var status: Int32?
    private var process: Process?

    init(title: String, commandLine: String) {
        self.title = title
        self.commandLine = commandLine
    }

    func start(_ command: String, env: [String: String]) {
        let p = Process()
        p.executableURL = URL(fileURLWithPath: ProcessInfo.processInfo.environment["SHELL"] ?? "/bin/zsh")
        p.arguments = ["-l", "-c", command]
        p.environment = env
        p.currentDirectoryURL = FileManager.default.homeDirectoryForCurrentUser
        p.standardInput = FileHandle.nullDevice
        let pipe = Pipe()
        p.standardOutput = pipe
        p.standardError = pipe
        pipe.fileHandleForReading.readabilityHandler = { [weak self] h in
            let d = h.availableData
            guard !d.isEmpty else { return }
            let s = String(decoding: d, as: UTF8.self)
            Task { @MainActor in self?.append(s) }
        }
        p.terminationHandler = { [weak self] proc in
            let code = proc.terminationStatus
            Task { @MainActor in
                pipe.fileHandleForReading.readabilityHandler = nil
                if let rest = try? pipe.fileHandleForReading.readToEnd(), !rest.isEmpty { self?.append(String(decoding: rest, as: UTF8.self)) }
                self?.running = false
                self?.status = code
            }
        }
        do {
            try p.run()
            process = p
        } catch {
            text = error.localizedDescription
            running = false
        }
    }

    private func append(_ s: String) {
        // Niente sequenze di colore: è testo semplice.
        text += s.replacingOccurrences(of: "\u{1b}\\[[0-9;?]*[A-Za-z]", with: "", options: .regularExpression)
        if text.count > 2_000_000 { text = String(text.suffix(1_500_000)) }
    }

    func stop() { process?.terminate() }
}

struct OutputSheet: View {
    @EnvironmentObject var model: AppModel
    @ObservedObject var out: CommandOutput

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 10) {
                Image(systemName: "terminal").foregroundStyle(.secondary)
                VStack(alignment: .leading, spacing: 2) {
                    Text(out.title).font(.headline)
                    Text(out.commandLine).font(.caption.monospaced()).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                }
                Spacer()
                if out.running {
                    ProgressView().controlSize(.small)
                } else if let s = out.status {
                    Label(s == 0 ? L("Completato", "Done") : L("Uscita \(s)", "Exit \(s)"), systemImage: s == 0 ? "checkmark.circle.fill" : "xmark.octagon.fill")
                        .foregroundStyle(s == 0 ? .green : .red).font(.callout)
                }
            }
            .padding(14)
            Divider()
            ScrollViewReader { proxy in
                ScrollView {
                    Text(out.text.isEmpty && out.running ? L("In esecuzione…", "Running…") : out.text)
                        .font(.system(size: 12, design: .monospaced))
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .topLeading)
                        .padding(12)
                    Color.clear.frame(height: 1).id("end")
                }
                .background(Color(nsColor: .textBackgroundColor))
                .onChange(of: out.text) { proxy.scrollTo("end") }
            }
            Divider()
            HStack {
                Button(L("Copia", "Copy")) {
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(out.text, forType: .string)
                }
                Spacer()
                if out.running { Button(L("Interrompi", "Stop")) { out.stop() } }
                Button(L("Chiudi", "Close")) {
                    out.stop()
                    model.output = nil
                }
                .keyboardShortcut(.defaultAction)
            }
            .padding(12)
        }
        .frame(minWidth: 640, idealWidth: 760, minHeight: 380, idealHeight: 520)
    }
}

// MARK: - operazioni

extension AppModel {
    // MARK: connessione rapida

    /// "utente@host" (SSH), "host" (RDP), "vnc://host"…: connessione al volo, non salvata.
    func quickConnect(_ text: String, proto: Proto? = nil) {
        var args: [String: Any] = ["text": text]
        if let proto { args["protocol"] = proto.rawValue }
        guard let c = report(Core.action("quick.parse", args, key: "connection", as: Conn.self)) else { return }
        adhoc[c.id] = c
        open(c)
    }

    /// Salva nel file dati una connessione aperta al volo.
    func keepAdhoc(_ c: Conn) {
        guard let r = report(Core.action("quick.keep", ["id": c.id, "group": currentFolder])),
              let id = (r["id"] as? NSNumber)?.uint64Value else { return }
        reload()
        selection = ["c:\(id)"]
        if let saved = conn(id) { editing = saved }
    }

    // MARK: comandi e Wake-on-LAN

    func commands(for c: Conn) -> (list: [CommandRef], wol: Bool) {
        guard let r = report(Core.action("cmd.for", ["id": c.id])) else { return ([], false) }
        let list = (r["commands"] as? [[String: Any]] ?? []).compactMap { d -> CommandRef? in
            guard let i = d["index"] as? Int, let n = d["name"] as? String else { return nil }
            return CommandRef(index: i, name: n, kind: d["kind"] as? String ?? "", confirm: d["confirm"] as? Bool ?? false)
        }
        return (list, r["wol"] as? Bool ?? false)
    }

    func run(_ cmd: CommandRef, on c: Conn) {
        if cmd.confirm {
            let a = NSAlert()
            a.messageText = L("Eseguire «\(cmd.name)» su «\(c.name)»?", "Run \"\(cmd.name)\" on \"\(c.name)\"?")
            a.alertStyle = .warning
            a.addButton(withTitle: L("Esegui", "Run"))
            a.addButton(withTitle: L("Annulla", "Cancel"))
            guard a.runModal() == .alertFirstButtonReturn else { return }
        }
        let id = c.id
        Task.detached {
            // Può leggere 1Password (utente del profilo): fuori dal thread principale.
            let r = Core.action("cmd.prepare", ["id": id, "index": cmd.index])
            await MainActor.run { self.launchCommand(r, cmd: cmd, conn: c) }
        }
    }

    private func launchCommand(_ r: Result<[String: Any], Error>, cmd: CommandRef, conn c: Conn) {
        guard let p = report(r), let line = p["command"] as? String else { return }
        let title = p["title"] as? String ?? cmd.name
        var env = ProcessInfo.processInfo.environment
        for (k, v) in p["env"] as? [String: String] ?? [:] { env[k] = v }
        if env["OMNIX_ASKPASS"] != nil || env["OMNIX_ASKPASS_HOPS"] != nil, let exe = Bundle.main.executablePath {
            env["SSH_ASKPASS"] = exe
        }
        switch cmd.kind {
        case "remote_terminal", "local_console":
            let command = cmd.kind == "local_console" ? "\(line); echo; exec \"${SHELL:-/bin/zsh}\" -l" : line
            let spec = SessionSpec(kind: "terminal", title: title, command: command,
                                   cwd: FileManager.default.homeDirectoryForCurrentUser.path, env: p["env"] as? [String: String])
            let t = TermTab(connID: c.id, spec: spec)
            tabs.append(t)
            activeTab = t.id
        case "local_launch":
            let proc = Process()
            proc.executableURL = URL(fileURLWithPath: env["SHELL"] ?? "/bin/zsh")
            proc.arguments = ["-l", "-c", line]
            proc.environment = env
            do { try proc.run(); notify(L("Avviato: \(cmd.name)", "Started: \(cmd.name)")) } catch { errorText = error.localizedDescription }
        default:
            env["TERM"] = "dumb"
            let out = CommandOutput(title: title, commandLine: p["text"] as? String ?? line)
            out.start(line, env: env)
            output = out
        }
    }

    /// Wake-on-LAN delle connessioni con l'indirizzo MAC.
    func wake(_ list: [Conn]) {
        // In background: l'invio (e la prima richiesta di macOS per la rete locale) non deve
        // bloccare l'interfaccia.
        let ids = list.map(\.id)
        notify(L("Invio del pacchetto Wake-on-LAN…", "Sending the Wake-on-LAN packet…"))
        Task.detached {
            let res = Core.action("wol", ["ids": ids])
            await MainActor.run { self.wakeDone(res) }
        }
    }

    private func wakeDone(_ res: Result<[String: Any], Error>) {
        guard let r = report(res) else { return }
        let sent = r["sent"] as? [String] ?? []
        let errors = r["errors"] as? [String] ?? []
        if !errors.isEmpty { errorText = errors.joined(separator: "\n") }
        if !sent.isEmpty {
            notify(L("Pacchetto Wake-on-LAN inviato: ", "Wake-on-LAN packet sent: ") + sent.joined(separator: "; "))
        } else if errors.isEmpty {
            errorText = L("Nessuna delle connessioni ha un indirizzo MAC (Proprietà › Collegamento).",
                          "None of the connections has a MAC address (Properties › Connection).")
        }
    }

    // MARK: spazi di lavoro

    func workspace(_ id: UInt64?) -> Workspace? { id == Workspace.lastID ? lastSession : workspaces.first { $0.id == id } }

    /// Connessioni delle schede aperte (una volta sola, nell'ordine delle schede).
    var openConnIDs: [UInt64] {
        var seen = Set<UInt64>()
        return tabs.map(\.connID).filter { $0 < (1 << 60) && seen.insert($0).inserted }
    }

    func openWorkspace(_ w: Workspace, closeOthers: Bool = false) {
        let conns = w.items.compactMap { conn($0) }
        guard !conns.isEmpty else {
            errorText = L("Lo spazio di lavoro «\(w.name)» non ha connessioni.", "The workspace \"\(w.name)\" has no connections.")
            return
        }
        if closeOthers {
            let others = tabs.filter { !w.items.contains($0.connID) }
            if !others.isEmpty {
                let a = NSAlert()
                a.messageText = L("Chiudere le \(others.count) sessioni che non fanno parte di «\(w.name)»?",
                                  "Close the \(others.count) sessions that are not part of \"\(w.name)\"?")
                a.addButton(withTitle: L("Chiudi", "Close"))
                a.addButton(withTitle: L("Annulla", "Cancel"))
                guard a.runModal() == .alertFirstButtonReturn else { return }
                others.forEach(close)
            }
        }
        // Le connessioni già aperte non si riaprono.
        for c in conns where openCount(c.id) == 0 { open(c) }
        Core.action("ws.used", ["id": w.id])
        if w.active != 0 {
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.6) {
                if let t = self.tabs.first(where: { $0.connID == w.active }) { self.activeTab = t.id }
            }
        }
    }

    /// Nuovo spazio di lavoro con le schede aperte (o con le connessioni selezionate).
    func newWorkspace(with ids: [UInt64]? = nil) {
        let items = ids ?? openConnIDs
        let msg = items.isEmpty ? L("Vuoto: aggiungi le connessioni dal menu contestuale › Spazi di lavoro.",
                                    "Empty: add connections from the context menu › Workspaces.")
            : L("Con \(items.count) connessioni.", "With \(items.count) connections.")
        guard let name = askText(L("Nuovo spazio di lavoro", "New workspace"), message: msg, ok: L("Crea", "Create")) else { return }
        let active = activeSession?.connID ?? 0
        if let r = report(Core.action("ws.save", ["id": 0, "name": name, "items": items, "active": active])),
           let id = (r["id"] as? NSNumber)?.uint64Value {
            reload()
            selection = ["w:\(id)"]
        }
    }

    /// Sostituisce le connessioni dello spazio di lavoro con le schede aperte.
    func updateWorkspace(_ w: Workspace) {
        report(Core.action("ws.save", ["id": w.id, "items": openConnIDs, "active": activeSession?.connID ?? 0]))
        reload()
        notify(L("«\(w.name)» aggiornato con \(openConnIDs.count) connessioni.", "\"\(w.name)\" updated with \(openConnIDs.count) connections."))
    }

    func toggle(_ conns: [Conn], in w: Workspace) {
        guard let r = report(Core.action("ws.toggle", ["id": w.id, "ids": conns.map(\.id)])) else { return }
        reload()
        notify((r["added"] as? Bool ?? true) ? L("Aggiunte a «\(w.name)».", "Added to \"\(w.name)\".") : L("Tolte da «\(w.name)».", "Removed from \"\(w.name)\"."))
    }

    func renameWorkspace(_ w: Workspace) {
        guard let n = askText(L("Rinomina spazio di lavoro", "Rename workspace"), initial: w.name, ok: L("Rinomina", "Rename")) else { return }
        report(Core.action("ws.save", ["id": w.id, "name": n]))
        reload()
    }

    func setWorkspaceFavorite(_ w: Workspace, _ on: Bool) {
        report(Core.action("ws.save", ["id": w.id, "favorite": on]))
        reload()
    }

    func deleteWorkspace(_ w: Workspace) {
        let a = NSAlert()
        a.messageText = L("Eliminare lo spazio di lavoro «\(w.name)»?", "Delete the workspace \"\(w.name)\"?")
        a.informativeText = L("Le connessioni restano.", "The connections are kept.")
        a.addButton(withTitle: L("Elimina", "Delete"))
        a.addButton(withTitle: L("Annulla", "Cancel"))
        guard a.runModal() == .alertFirstButtonReturn else { return }
        report(Core.action("ws.delete", ["id": w.id]))
        selection = []
        reload()
    }

    // MARK: sessione precedente

    /// Ricorda le schede aperte (alla chiusura dell'app), come su Windows.
    func rememberSession() {
        Core.action("session.remember", ["ids": openConnIDs, "active": activeSession?.connID ?? 0])
    }

    func reopenLastSession() {
        guard !CommandLine.arguments.contains("--connect"),
              case .success(let r) = Core.action("session.last"), r["reopen"] as? Bool == true else { return }
        let ids = (r["items"] as? [NSNumber] ?? []).map(\.uint64Value)
        let active = (r["active"] as? NSNumber)?.uint64Value ?? 0
        guard !ids.isEmpty else { return }
        DispatchQueue.main.async {
            // Come su Windows: si chiede. "No" non cancella nulla (restano in «Ultima sessione»).
            let n = ids.count
            let a = NSAlert()
            a.messageText = n == 1 ? L("All'ultima chiusura era aperta una sessione. Riaprirla?", "One session was open when Omnix was last closed. Reopen it?")
                : L("All'ultima chiusura erano aperte \(n) sessioni. Riaprirle?", "\(n) sessions were open when Omnix was last closed. Reopen them?")
            a.informativeText = ids.compactMap { self.conn($0)?.name }.joined(separator: ", ")
            a.addButton(withTitle: L("Riapri", "Reopen"))
            a.addButton(withTitle: L("No", "No"))
            NSApp.activate(ignoringOtherApps: true)
            guard a.runModal() == .alertFirstButtonReturn else { return }
            for c in ids.compactMap({ self.conn($0) }) { self.open(c) }
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.8) {
                if let t = self.tabs.first(where: { $0.connID == active }) { self.activeTab = t.id }
            }
        }
    }

    // MARK: gateway e credenziali

    func gateway(_ id: UInt64?) -> Gateway? { gateways.first { $0.id == id } }

    func newGateway() {
        guard let host = askText(L("Nuovo gateway SSH", "New SSH gateway"),
                                 message: L("Host del server di salto (jump host / bastion), es. utente@bastion.example.com:22",
                                            "Jump host (bastion) address, e.g. user@bastion.example.com:22"),
                                 ok: L("Crea", "Create")) else { return }
        var user = "", h = host, port = 0
        if let at = h.lastIndex(of: "@") { user = String(h[..<at]); h = String(h[h.index(after: at)...]) }
        if let colon = h.lastIndex(of: ":"), let p = Int(h[h.index(after: colon)...]) { port = p; h = String(h[..<colon]) }
        if let r = report(Core.action("gw.save", ["id": 0, "name": h, "host": h, "port": port, "username": user])),
           let id = (r["id"] as? NSNumber)?.uint64Value {
            reload()
            activeTab = nil
            selection = ["g:\(id)"]
        }
    }

    func deleteGateway(_ g: Gateway) {
        let a = NSAlert()
        a.messageText = L("Eliminare il gateway SSH «\(g.name)»?", "Delete the SSH gateway \"\(g.name)\"?")
        var info = ""
        if g.used_by > 0 { info += L("\(g.used_by) connessioni torneranno a collegarsi direttamente.", "\(g.used_by) connections will go back to connecting directly.") }
        let chained = gateways.filter { $0.via == g.id }.count
        if chained > 0 { info += L("\n\(chained) gateway smetteranno di passare da questo.", "\n\(chained) gateways will stop going through this one.") }
        a.informativeText = info
        a.addButton(withTitle: L("Elimina", "Delete"))
        a.addButton(withTitle: L("Annulla", "Cancel"))
        guard a.runModal() == .alertFirstButtonReturn else { return }
        report(Core.action("gw.delete", ["id": g.id]))
        selection = []
        reload()
    }

    func newCredential() {
        guard let name = askText(L("Nuovo profilo di credenziali", "New credential profile"),
                                 message: L("Nome del profilo, es. «ACME admin»", "Profile name, e.g. \"ACME admin\""), ok: L("Crea", "Create")) else { return }
        if let r = report(Core.action("cred.save", ["id": 0, "name": name, "source": "local"])), let id = (r["id"] as? NSNumber)?.uint64Value {
            reload()
            activeTab = nil
            selection = ["k:\(id)"]
        }
    }

    func deleteCredential(_ c: CredView) {
        let alert = NSAlert()
        alert.messageText = L("Eliminare il profilo «\(c.name)»?", "Delete the profile \"\(c.name)\"?")
        if c.used_by > 0 {
            alert.informativeText = L("Lo usano \(c.used_by) connessioni: torneranno a utente e password propri.",
                                      "\(c.used_by) connections use it: they go back to their own username and password.")
        }
        alert.alertStyle = .warning
        alert.addButton(withTitle: L("Elimina", "Delete"))
        alert.addButton(withTitle: L("Annulla", "Cancel"))
        guard alert.runModal() == .alertFirstButtonReturn else { return }
        report(Core.action("cred.delete", ["id": c.id]))
        selection = []
        reload()
    }
}

// MARK: - menu Comandi

/// Sottomenu "Comandi" di una connessione: comandi personalizzati e Wake-on-LAN.
struct CommandsMenu: View {
    @EnvironmentObject var model: AppModel
    let conn: Conn

    var body: some View {
        let (list, wol) = model.commands(for: conn)
        Menu(L("Comandi", "Commands"), systemImage: "terminal") {
            if wol {
                Button { model.wake([conn]) } label: { Label(L("Accendi (Wake-on-LAN)", "Wake up (Wake-on-LAN)"), systemImage: "power") }
                if !list.isEmpty { Divider() }
            }
            let remote = list.filter { $0.kind.hasPrefix("remote") }
            let local = list.filter { !$0.kind.hasPrefix("remote") }
            if !remote.isEmpty {
                Section(L("Sul server", "On the server")) {
                    ForEach(remote, id: \.index) { c in Button(c.name + (c.confirm ? "…" : "")) { model.run(c, on: conn) } }
                }
            }
            if !local.isEmpty {
                Section(L("Su questo Mac", "On this Mac")) {
                    ForEach(local, id: \.index) { c in Button(c.name + (c.confirm ? "…" : "")) { model.run(c, on: conn) } }
                }
            }
            if list.isEmpty && !wol {
                Text(L("Nessun comando per questa connessione", "No commands for this connection"))
            }
            Divider()
            SettingsLink { Text(L("Modifica i comandi…", "Edit commands…")) }
        }
    }
}

/// Sottomenu "Spazi di lavoro": aggiunge o toglie le connessioni.
struct WorkspaceMenu: View {
    @EnvironmentObject var model: AppModel
    let conns: [Conn]

    var body: some View {
        Menu(L("Spazi di lavoro", "Workspaces"), systemImage: "square.grid.2x2") {
            ForEach(model.workspaces) { w in
                let all = conns.allSatisfy { w.items.contains($0.id) }
                Button { model.toggle(conns, in: w) } label: {
                    if all { Label(w.name, systemImage: "checkmark") } else { Text(w.name) }
                }
            }
            if !model.workspaces.isEmpty { Divider() }
            Button(L("Nuovo spazio di lavoro con queste…", "New workspace with these…"), systemImage: "plus") { model.newWorkspace(with: conns.map(\.id)) }
        }
    }
}

// MARK: - ricerca rapida (⌘K)

/// Cerca tra connessioni e spazi di lavoro; Invio apre il primo risultato o si collega al
/// volo all'indirizzo scritto (utente@host, vnc://host…).
struct QuickPalette: View {
    @EnvironmentObject var model: AppModel
    @State private var text = ""
    @State private var index = 0
    @FocusState private var focused: Bool

    private enum Hit: Hashable {
        case conn(Conn)
        case workspace(Workspace)
        case quick(String)
    }

    private var hits: [Hit] {
        let words = text.lowercased().split(separator: " ")
        var r: [Hit] = []
        if words.isEmpty {
            r = model.connections.filter { $0.last_used > 0 }.sorted { $0.last_used > $1.last_used }.prefix(8).map { .conn($0) }
        } else {
            r += model.workspaces.filter { w in words.allSatisfy { w.name.lowercased().contains($0) } }.map { .workspace($0) }
            r += model.connections.filter { c in
                let hay = "\(c.name) \(c.host) \(c.username) \(c.group) \(c.description)".lowercased()
                return words.allSatisfy { hay.contains($0) }
            }
            .sorted { ($0.last_used, $1.name) > ($1.last_used, $0.name) }
            .prefix(30).map { .conn($0) }
            let t = text.trimmingCharacters(in: .whitespaces)
            if !t.contains(" ") || t.hasPrefix("ssh ") || t.hasPrefix("rdp ") || t.hasPrefix("vnc ") {
                r.append(.quick(t))
            }
        }
        return r
    }

    var body: some View {
        let list = hits
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Image(systemName: "magnifyingglass").font(.title2).foregroundStyle(.secondary)
                TextField(L("Cerca una connessione o scrivi utente@host", "Search a connection or type user@host"), text: $text)
                    .textFieldStyle(.plain).font(.title2)
                    .focused($focused)
                    .onSubmit { activate(list) }
                    .onChange(of: text) { index = 0 }
            }
            .padding(16)
            Divider()
            ScrollViewReader { proxy in
                ScrollView {
                    VStack(spacing: 2) {
                        if list.isEmpty {
                            Text(L("Nessun risultato", "No results")).foregroundStyle(.secondary).padding(20)
                        }
                        ForEach(Array(list.enumerated()), id: \.offset) { i, h in
                            row(h, selected: i == index)
                                .id(i)
                                .contentShape(Rectangle())
                                .onTapGesture { index = i; activate(list) }
                        }
                    }
                    .padding(8)
                }
                .frame(height: 320)
                .onChange(of: index) { proxy.scrollTo(index) }
            }
            Divider()
            HStack(spacing: 14) {
                Text("↑↓ " + L("scegli", "choose"))
                Text("↩ " + L("apri", "open"))
                Text("esc " + L("chiudi", "close"))
                Spacer()
                Text(L("utente@host = SSH · host = RDP · vnc://host = VNC", "user@host = SSH · host = RDP · vnc://host = VNC"))
            }
            .font(.caption).foregroundStyle(.secondary).padding(.horizontal, 16).padding(.vertical, 8)
        }
        .frame(width: 620)
        .onAppear { focused = true }
        .onKeyPress(.downArrow) { index = min(index + 1, max(list.count - 1, 0)); return .handled }
        .onKeyPress(.upArrow) { index = max(index - 1, 0); return .handled }
        .onExitCommand { model.paletteOpen = false }
    }

    @ViewBuilder private func row(_ h: Hit, selected: Bool) -> some View {
        HStack(spacing: 10) {
            switch h {
            case .conn(let c):
                ConnBadge(conn: c, size: 22)
                VStack(alignment: .leading, spacing: 1) {
                    Text(c.name)
                    Text([c.group.replacingOccurrences(of: "/", with: " › "), c.address].filter { !$0.isEmpty }.joined(separator: "  ·  "))
                        .font(.caption).foregroundStyle(selected ? .white.opacity(0.8) : .secondary)
                }
                Spacer()
                if model.openCount(c.id) > 0 { Circle().fill(.green).frame(width: 7, height: 7) }
                Text(c.protocol.label).font(.caption).foregroundStyle(selected ? .white.opacity(0.8) : .secondary)
            case .workspace(let w):
                GlyphView(glyph: .grid, color: WinPalette.accent, size: 20)
                VStack(alignment: .leading, spacing: 1) {
                    Text(w.name)
                    Text(L("Spazio di lavoro · \(w.items.count) connessioni", "Workspace · \(w.items.count) connections"))
                        .font(.caption).foregroundStyle(selected ? .white.opacity(0.8) : .secondary)
                }
                Spacer()
            case .quick(let t):
                GlyphView(glyph: .bolt, color: WinPalette.accent, size: 20)
                Text(L("Connetti al volo a «\(t)»", "Quick connect to \"\(t)\""))
                Spacer()
            }
        }
        .padding(.horizontal, 10).padding(.vertical, 6)
        .foregroundStyle(selected ? .white : .primary)
        .background(selected ? Color.accentColor : .clear, in: RoundedRectangle(cornerRadius: 6))
    }

    private func activate(_ list: [Hit]) {
        guard list.indices.contains(index) else { return }
        model.paletteOpen = false
        switch list[index] {
        case .conn(let c): model.open(c)
        case .workspace(let w): model.openWorkspace(w)
        case .quick(let t): model.quickConnect(t)
        }
    }
}

/// Campo "Connessione rapida" nella barra degli strumenti.
struct QuickConnectField: View {
    @EnvironmentObject var model: AppModel
    @State private var text = ""
    @State private var proto: Proto?

    var body: some View {
        HStack(spacing: 4) {
            Menu {
                Button(L("Automatico (utente@host = SSH, host = RDP)", "Automatic (user@host = SSH, host = RDP)")) { proto = nil }
                Divider()
                ForEach(Proto.allCases.filter { $0 != .local }) { p in
                    Button { proto = p } label: { Label(p.label, systemImage: p.symbol) }
                }
            } label: {
                Image(systemName: proto?.symbol ?? "bolt.fill")
            }
            .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
            .help(L("Protocollo della connessione rapida", "Quick connect protocol"))
            TextField(L("Connessione rapida: utente@host", "Quick connect: user@host"), text: $text)
                .textFieldStyle(.plain)
                .frame(width: 210)
                .onSubmit {
                    let t = text.trimmingCharacters(in: .whitespaces)
                    guard !t.isEmpty else { return }
                    model.quickConnect(t, proto: proto)
                    text = ""
                }
        }
        .padding(.horizontal, 8).padding(.vertical, 4)
        .background(.quaternary.opacity(0.6), in: RoundedRectangle(cornerRadius: 7))
    }
}

// MARK: - editor del gateway SSH

struct GatewayDetail: View {
    @EnvironmentObject var model: AppModel
    let gateway: Gateway
    /// Aperto con "Proprietà…": Salva chiude la finestra, c'è Annulla.
    var inSheet = false
    @Environment(\.dismiss) private var dismiss
    @State private var g: Gateway
    @State private var port = ""
    @State private var password = ""
    @State private var clearPassword = false

    init(gateway: Gateway, inSheet: Bool = false) {
        self.gateway = gateway
        self.inSheet = inSheet
        _g = State(initialValue: gateway)
        _port = State(initialValue: gateway.port == 0 ? "" : String(gateway.port))
    }

    var body: some View {
        VStack(spacing: 0) {
            DetailHeader(glyph: .network, color: WinPalette.ssh, title: g.name.isEmpty ? g.host : g.name,
                         subtitle: L("Gateway SSH", "SSH gateway") + (gateway.route.isEmpty ? "" : "  ·  " + gateway.route))
            Form {
                Section {
                    TextField(L("Nome", "Name"), text: $g.name)
                    TextField("Host", text: $g.host, prompt: Text("bastion.example.com"))
                    TextField(L("Porta", "Port"), text: $port, prompt: Text("22"))
                    Picker(L("Passa da", "Go through"), selection: $g.via) {
                        Text(L("Nessuno (collegamento diretto)", "None (direct connection)")).tag(UInt64(0))
                        ForEach(model.gateways.filter { $0.id != g.id }) { o in Text(o.name).tag(o.id) }
                    }
                } footer: {
                    Text(L("Le connessioni che lo usano passano da qui: SSH con ProxyJump, RDP e VNC con un tunnel locale.",
                           "Connections that use it go through here: SSH with ProxyJump, RDP and VNC with a local tunnel."))
                        .font(.caption).foregroundStyle(.secondary)
                }
                Section(L("Accesso", "Sign-in")) {
                    Picker(L("Credenziale", "Credential"), selection: $g.credential) {
                        Text(L("Utente e password propri", "Own username and password")).tag(UInt64(0))
                        ForEach(model.credentials) { c in Text(c.folder.isEmpty ? c.name : "\(c.folder) › \(c.name)").tag(c.id) }
                    }
                    if g.credential == 0 {
                        TextField(L("Utente", "User"), text: $g.username)
                        SecureField(gateway.has_password ? L("Password (salvata: lascia vuoto per tenerla)", "Password (saved: leave empty to keep it)")
                                    : L("Password (facoltativa)", "Password (optional)"), text: $password)
                        if gateway.has_password { Toggle(L("Togli la password salvata", "Remove the saved password"), isOn: $clearPassword) }
                    }
                    HStack {
                        TextField(L("Chiave privata", "Private key"), text: $g.identity_file, prompt: Text(L("chiavi predefinite / ssh-agent", "default keys / ssh-agent")))
                        Button(L("Scegli…", "Choose…")) { pickKey() }
                    }
                }
                if gateway.used_by > 0 {
                    Section {
                        LabeledContent(L("Usato da", "Used by"), value: L("\(gateway.used_by) connessioni", "\(gateway.used_by) connections"))
                    }
                }
            }
            .formStyle(.grouped)
            HStack {
                Button(L("Elimina", "Delete"), role: .destructive) { if inSheet { dismiss() }; model.deleteGateway(gateway) }
                Spacer()
                if inSheet { Button(L("Annulla", "Cancel")) { dismiss() }.keyboardShortcut(.cancelAction) }
                Button(L("Salva", "Save")) { save() }.keyboardShortcut("s").disabled(g.host.trimmingCharacters(in: .whitespaces).isEmpty)
            }
            .padding()
        }
    }

    private func pickKey() {
        let p = NSOpenPanel()
        p.showsHiddenFiles = true
        p.directoryURL = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(".ssh")
        if p.runModal() == .OK, let u = p.url {
            let home = FileManager.default.homeDirectoryForCurrentUser.path
            g.identity_file = u.path.hasPrefix(home) ? "~" + u.path.dropFirst(home.count) : u.path
        }
    }

    private func save() {
        var f: [String: Any] = ["id": g.id, "name": g.name.trimmingCharacters(in: .whitespaces), "host": g.host.trimmingCharacters(in: .whitespaces),
                                "port": Int(port) ?? 0, "username": g.username.trimmingCharacters(in: .whitespaces), "credential": g.credential,
                                "identity_file": g.identity_file.trimmingCharacters(in: .whitespaces), "via": g.via]
        if !password.isEmpty { f["password"] = password } else if clearPassword { f["password"] = "" }
        guard model.report(Core.action("gw.save", f)) != nil else { return }
        password = ""
        clearPassword = false
        model.reload()
        model.notify(L("Gateway «\(g.name)» salvato.", "Gateway \"\(g.name)\" saved."))
        if inSheet { dismiss() }
    }
}

// MARK: - pannelli di dettaglio (stile "dashboard")

/// Intestazione dei pannelli: icona grande, titolo, sottotitolo.
struct DetailHeader<Trailing: View>: View {
    let glyph: Glyph
    let color: SwiftUI.Color
    let title: String
    let subtitle: String
    @ViewBuilder var trailing: () -> Trailing

    init(glyph: Glyph, color: SwiftUI.Color, title: String, subtitle: String, @ViewBuilder trailing: @escaping () -> Trailing = { EmptyView() }) {
        self.glyph = glyph
        self.color = color
        self.title = title
        self.subtitle = subtitle
        self.trailing = trailing
    }

    var body: some View {
        HStack(spacing: 14) {
            GlyphView(glyph: glyph, color: color, size: 34)
            VStack(alignment: .leading, spacing: 3) {
                Text(title).font(.title2.bold()).lineLimit(1)
                Text(subtitle).foregroundStyle(.secondary).lineLimit(1)
            }
            Spacer()
            trailing()
        }
        .padding(.horizontal, 24).padding(.vertical, 18)
        .background(LinearGradient(colors: [color.opacity(0.14), color.opacity(0.03)], startPoint: .leading, endPoint: .trailing))
        .overlay(alignment: .bottom) { Divider() }
    }
}

/// Elenco delle connessioni di una cartella o di uno spazio di lavoro, con ricerca.
struct ConnTable: View {
    @EnvironmentObject var model: AppModel
    let conns: [Conn]
    @State private var filter = ""
    @State private var sel = Set<UInt64>()
    @State private var order = [KeyPathComparator(\Conn.name, comparator: .localizedStandard)]

    var body: some View {
        let words = filter.lowercased().split(separator: " ")
        let rows = conns.filter { c in
            words.allSatisfy { "\(c.name) \(c.host) \(c.username) \(c.description) \(c.group)".lowercased().contains($0) }
        }.sorted(using: order)
        VStack(spacing: 0) {
            HStack {
                Image(systemName: "line.3.horizontal.decrease.circle").foregroundStyle(.secondary)
                TextField(L("Filtra", "Filter"), text: $filter).textFieldStyle(.plain)
                Spacer()
                Text(L("\(rows.count) connessioni", "\(rows.count) connections")).font(.caption).foregroundStyle(.secondary)
            }
            .padding(.horizontal, 24).padding(.vertical, 8)
            Table(rows, selection: $sel, sortOrder: $order) {
                TableColumn(L("Nome", "Name"), value: \.name) { c in
                    HStack(spacing: 8) {
                        ConnBadge(conn: c, size: 16)
                        Text(c.name)
                        if model.openCount(c.id) > 0 { Circle().fill(.green).frame(width: 6, height: 6) }
                    }
                }
                .width(min: 140, ideal: 200)
                TableColumn(L("Protocollo", "Protocol"), value: \.protocol.rawValue) { c in Text(c.protocol.label) }.width(70)
                TableColumn(L("Indirizzo", "Address"), value: \.address).width(min: 120, ideal: 180)
                TableColumn(L("Utente", "User"), value: \.username).width(min: 70, ideal: 100)
                TableColumn(L("Cartella", "Folder"), value: \.group) { c in Text(c.group.replacingOccurrences(of: "/", with: " › ")) }
                TableColumn(L("Descrizione", "Description"), value: \.description)
            }
            .contextMenu(forSelectionType: UInt64.self) { ids in
                let list = ids.compactMap { model.conn($0) }
                if !list.isEmpty {
                    Button(L("Connetti", "Connect"), systemImage: "play") { model.openAll(list) }
                    if list.count == 1, let c = list.first {
                        Button(L("Modifica…", "Edit…"), systemImage: "pencil") { model.editing = c }
                        CommandsMenu(conn: c)
                    }
                    Button(L("Mostra nell'albero", "Show in tree"), systemImage: "sidebar.left") { model.selection = Set(list.map { "c:\($0.id)" }) }
                }
            } primaryAction: { ids in
                model.openAll(ids.compactMap { model.conn($0) })
            }
        }
    }
}

struct FolderDashboard: View {
    @EnvironmentObject var model: AppModel
    let path: String

    var body: some View {
        let conns = model.connections.filter { normGroup($0.group) == path || normGroup($0.group).hasPrefix(path + "/") }
        let f = model.library.folders?.first { $0.path == path }
        VStack(spacing: 0) {
            DetailHeader(glyph: Glyph.icon(f?.icon) ?? .folderOpen, color: WinPalette.hex(f?.color) ?? WinPalette.folder, title: folderName(path),
                         subtitle: parentFolder(path).isEmpty ? L("Cartella", "Folder") : parentFolder(path).replacingOccurrences(of: "/", with: " › ")) {
                Button { model.openAll(conns) } label: { Label(L("Connetti tutte", "Connect all"), systemImage: "play.fill") }
                    .disabled(conns.isEmpty)
                Menu {
                    ForEach(Proto.allCases) { p in Button { model.newConnection(p, in: path) } label: { Label(p.label, systemImage: p.symbol) } }
                    Divider()
                    Button(L("Nuova sottocartella…", "New subfolder…")) { model.newFolder(in: path) }
                } label: { Label(L("Nuova", "New"), systemImage: "plus") }
                    .fixedSize()
            }
            if conns.isEmpty {
                ContentUnavailableView(L("Cartella vuota", "Empty folder"), systemImage: "folder",
                                       description: Text(L("Trascina qui le connessioni o creane una nuova.", "Drag connections here or create a new one.")))
            } else {
                ConnTable(conns: conns)
            }
        }
    }
}

struct WorkspaceDashboard: View {
    @EnvironmentObject var model: AppModel
    let workspace: Workspace

    var body: some View {
        let conns = workspace.items.compactMap { model.conn($0) }
        VStack(spacing: 0) {
            DetailHeader(glyph: workspace.isLast ? .history : .grid, color: WinPalette.accent, title: workspace.name,
                         subtitle: workspace.isLast ? L("Sessioni aperte all'ultima chiusura · \(conns.count)", "Sessions open at the last exit · \(conns.count)")
                             : L("Spazio di lavoro · \(conns.count) connessioni", "Workspace · \(conns.count) connections")) {
                Button { model.openWorkspace(workspace) } label: { Label(L("Apri", "Open"), systemImage: "play.fill") }
                    .keyboardShortcut(.defaultAction).disabled(conns.isEmpty)
                if workspace.isLast {
                    Button(L("Apri chiudendo le altre sessioni", "Open closing the other sessions")) { model.openWorkspace(workspace, closeOthers: true) }
                } else { Menu {
                    Button(L("Apri chiudendo le altre sessioni", "Open closing the other sessions")) { model.openWorkspace(workspace, closeOthers: true) }
                    Button(L("Aggiorna con le schede aperte", "Update with the open tabs")) { model.updateWorkspace(workspace) }
                        .disabled(model.openConnIDs.isEmpty)
                    Divider()
                    Button(L("Rinomina…", "Rename…")) { model.renameWorkspace(workspace) }
                    Button(workspace.favorite ? L("Togli dai Preferiti", "Remove from Favorites") : L("Aggiungi ai Preferiti", "Add to Favorites")) {
                        model.setWorkspaceFavorite(workspace, !workspace.favorite)
                    }
                    Divider()
                    Button(L("Elimina…", "Delete…"), role: .destructive) { model.deleteWorkspace(workspace) }
                } label: { Image(systemName: "ellipsis.circle") }
                    .menuIndicator(.hidden).fixedSize() }
            }
            if conns.isEmpty {
                ContentUnavailableView(L("Nessuna connessione", "No connections"), systemImage: "square.stack.3d.up",
                                       description: Text(L("Aggiungile dal menu contestuale di una connessione › Spazi di lavoro, oppure apri le sessioni e scegli «Aggiorna con le schede aperte».",
                                                           "Add them from a connection's context menu › Workspaces, or open the sessions and choose \"Update with the open tabs\".")))
            } else {
                ConnTable(conns: conns)
            }
        }
    }
}

/// Pagina iniziale: connessione rapida, recenti, sessioni aperte, spazi di lavoro.
struct HomeDashboard: View {
    @EnvironmentObject var model: AppModel
    @State private var quick = ""

    var body: some View {
        let recent = model.connections.filter { $0.last_used > 0 }.sorted { $0.last_used > $1.last_used }.prefix(12)
        ScrollView {
            VStack(alignment: .leading, spacing: 26) {
                VStack(alignment: .leading, spacing: 10) {
                    Text("Omnix").font(.largeTitle.bold())
                    HStack(spacing: 8) {
                        Image(systemName: "bolt.fill").foregroundStyle(.pink)
                        TextField(L("Connessione rapida: utente@host (SSH), host (RDP), vnc://host", "Quick connect: user@host (SSH), host (RDP), vnc://host"), text: $quick)
                            .textFieldStyle(.plain).font(.title3)
                            .onSubmit {
                                let t = quick.trimmingCharacters(in: .whitespaces)
                                if !t.isEmpty { model.quickConnect(t); quick = "" }
                            }
                        Text("⌘K").font(.caption.monospaced()).foregroundStyle(.secondary)
                            .padding(.horizontal, 6).padding(.vertical, 2).background(.quaternary, in: RoundedRectangle(cornerRadius: 4))
                    }
                    .padding(12)
                    .background(.background, in: RoundedRectangle(cornerRadius: 10))
                    .overlay(RoundedRectangle(cornerRadius: 10).stroke(.separator))
                    .frame(maxWidth: 640)
                }
                if !recent.isEmpty {
                    section(L("Recenti", "Recent")) {
                        LazyVGrid(columns: [GridItem(.adaptive(minimum: 190), spacing: 12)], spacing: 12) {
                            ForEach(Array(recent)) { c in Tile(conn: c) }
                        }
                    }
                }
                if !model.workspaces.isEmpty {
                    section(L("Spazi di lavoro", "Workspaces")) {
                        LazyVGrid(columns: [GridItem(.adaptive(minimum: 190), spacing: 12)], spacing: 12) {
                            ForEach(model.workspaces) { w in
                                Button { model.openWorkspace(w) } label: {
                                    HStack(spacing: 10) {
                                        GlyphView(glyph: .grid, color: WinPalette.accent, size: 26)
                                        VStack(alignment: .leading, spacing: 2) {
                                            Text(w.name).lineLimit(1)
                                            Text(L("\(w.items.count) connessioni", "\(w.items.count) connections")).font(.caption).foregroundStyle(.secondary)
                                        }
                                        Spacer(minLength: 0)
                                    }
                                    .padding(10)
                                    .background(.background, in: RoundedRectangle(cornerRadius: 9))
                                    .overlay(RoundedRectangle(cornerRadius: 9).stroke(.separator))
                                }
                                .buttonStyle(.plain)
                            }
                        }
                    }
                }
                if recent.isEmpty && model.workspaces.isEmpty {
                    Text(L("Doppio clic su una connessione nell'elenco per aprirla, oppure scrivi un indirizzo qui sopra.",
                           "Double-click a connection in the list to open it, or type an address above."))
                        .foregroundStyle(.secondary)
                }
            }
            .padding(32)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    @ViewBuilder private func section(_ title: String, @ViewBuilder content: () -> some View) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(title.uppercased()).font(.caption.bold()).foregroundStyle(.secondary)
            content()
        }
    }

    private struct Tile: View {
        @EnvironmentObject var model: AppModel
        let conn: Conn
        @State private var hover = false

        var body: some View {
            Button { model.open(conn) } label: {
                HStack(spacing: 10) {
                    ConnBadge(conn: conn, size: 30)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(conn.name).lineLimit(1)
                        Text(conn.address).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                    }
                    Spacer(minLength: 0)
                    if model.openCount(conn.id) > 0 { Circle().fill(.green).frame(width: 7, height: 7) }
                }
                .padding(10)
                .background(hover ? AnyShapeStyle(.quaternary) : AnyShapeStyle(.background), in: RoundedRectangle(cornerRadius: 9))
                .overlay(RoundedRectangle(cornerRadius: 9).stroke(.separator))
            }
            .buttonStyle(.plain)
            .onHover { hover = $0 }
            .contextMenu {
                Button(L("Mostra nell'albero", "Show in tree"), systemImage: "sidebar.left") { model.selection = ["c:\(conn.id)"] }
                Button(L("Modifica…", "Edit…"), systemImage: "pencil") { model.editing = conn }
            }
        }
    }
}

// MARK: - icone

/// Icona quadrata colorata con il simbolo bianco (come le icone dei tipi di connessione).
struct Badge: View {
    let symbol: String
    let color: SwiftUI.Color
    var size: CGFloat = 18

    var body: some View {
        RoundedRectangle(cornerRadius: size * 0.24, style: .continuous)
            .fill(color.gradient)
            .frame(width: size, height: size)
            .overlay(Image(systemName: symbol).font(.system(size: size * 0.54, weight: .semibold)).foregroundStyle(.white))
            .shadow(color: .black.opacity(0.12), radius: 0.5, y: 0.5)
    }
}

struct ConnBadge: View {
    let conn: Conn
    var size: CGFloat = 15

    var body: some View {
        GlyphView(glyph: conn.glyph, color: conn.glyphColor, size: size)
    }
}



// MARK: - azioni del menu contestuale (come su Windows)

/// Connessioni scelte nel menu contestuale per cui scegliere un elemento 1Password.
struct OpLinkTarget: Identifiable {
    let id = UUID()
    let conns: [UInt64]
}

extension AppModel {
    /// Copia utente o password della connessione (credenziale effettiva: profilo, 1Password,
    /// regole). La password si toglie dagli appunti dopo 30 secondi, se nel frattempo non sono
    /// cambiati.
    func copyLogin(_ c: Conn, password: Bool) {
        if password { notify(L("Lettura della password…", "Reading the password…")) }
        Task.detached {
            let r = Core.action("conn.copy", ["id": c.id, "what": password ? "password" : "user"])
            await MainActor.run {
                switch r {
                case .success(let v):
                    let text = v["text"] as? String ?? ""
                    let pb = NSPasteboard.general
                    pb.clearContents()
                    pb.setString(text, forType: .string)
                    if password {
                        // Gestori di appunti: non registrare la password.
                        pb.setData(Data(), forType: NSPasteboard.PasteboardType("org.nspasteboard.ConcealedType"))
                        let count = pb.changeCount
                        DispatchQueue.main.asyncAfter(deadline: .now() + 30) {
                            if NSPasteboard.general.changeCount == count { NSPasteboard.general.clearContents() }
                        }
                        self.notify(L("Password di \(c.name) copiata: gli appunti si svuotano tra 30 secondi.",
                                      "Password of \(c.name) copied: the clipboard will be cleared in 30 seconds."))
                    } else {
                        self.notify(L("Nome utente di \(c.name) copiato: \(text)", "Username of \(c.name) copied: \(text)"))
                    }
                case .failure(let e): self.errorText = e.localizedDescription
                }
            }
        }
    }

    func copyText(_ text: String, _ message: String) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
        notify(message)
    }

    /// Credenziale (0 = automatica) su più connessioni, con conferma se sono più di una.
    func assignCredential(_ cid: UInt64, to conns: [Conn]) {
        let name = cid == 0 ? L("Automatica", "Automatic") : (credentials.first { $0.id == cid }?.name ?? "?")
        if conns.count > 1, !confirm(L("Impostare la credenziale «\(name)» su \(conns.count) connessioni?", "Set the credential \"\(name)\" on \(conns.count) connections?")) { return }
        guard report(Core.action("conn.bulk", ["ids": conns.map(\.id), "credential": cid])) != nil else { return }
        reload()
        notify(conns.count == 1 ? L("Credenziale «\(name)» impostata su \(conns[0].name).", "Credential \"\(name)\" set on \(conns[0].name).")
               : L("Credenziale «\(name)» impostata su \(conns.count) connessioni.", "Credential \"\(name)\" set on \(conns.count) connections."))
    }

    /// Gateway SSH (0 = nessuno) su più connessioni.
    func assignGateway(_ gid: UInt64, to conns: [Conn]) {
        let name = gid == 0 ? L("nessuno", "none") : (gateway(gid)?.name ?? "?")
        if conns.count > 1, !confirm(L("Impostare il gateway SSH «\(name)» su \(conns.count) connessioni?", "Set the SSH gateway \"\(name)\" on \(conns.count) connections?")) { return }
        guard report(Core.action("conn.bulk", ["ids": conns.map(\.id), "ssh_gateway": gid])) != nil else { return }
        reload()
        notify(L("Gateway SSH «\(name)» impostato.", "SSH gateway \"\(name)\" set."))
    }

    /// Elemento 1Password (nil = scollega) su più connessioni.
    func assignOpLink(_ item: OpItem?, to ids: [UInt64]) {
        let link: Any = item.map { ["vault": $0.vault, "item": $0.id, "title": $0.title, "vault_name": $0.vault_name] as [String: Any] } ?? NSNull()
        guard report(Core.action("conn.bulk", ["ids": ids, "op_link": link])) != nil else { return }
        reload()
        notify(item.map { L("Elemento 1Password «\($0.label)» collegato.", "1Password item \"\($0.label)\" linked.") } ?? L("Elemento 1Password scollegato.", "1Password item unlinked."))
    }

    func duplicateCredential(_ c: CredView) {
        guard let r = report(Core.action("cred.duplicate", ["id": c.id])), let id = (r["id"] as? NSNumber)?.uint64Value else { return }
        reload()
        selection = ["k:\(id)"]
    }

    func confirm(_ text: String) -> Bool {
        let a = NSAlert()
        a.messageText = text
        a.addButton(withTitle: L("Sì", "Yes"))
        a.addButton(withTitle: L("No", "No"))
        return a.runModal() == .alertFirstButtonReturn
    }
}
