// Trasferimento file sulle sessioni SSH, come su Windows: file trascinati sul terminale →
// copiati con scp (cartella remota chiesta, ~ di default); nome di un file selezionato nel
// terminale → «Scarica» dal menu del tasto destro (cartella dal titolo "utente@host: /dir",
// altrimenti chiesta). Stesse credenziali e stesso gateway della sessione (omnix-core).
import AppKit
import SwiftTerm

/// Terminale con trascinamento di file e menu del tasto destro.
final class OmnixTermView: LocalProcessTerminalView {
    weak var tab: TermTab?

    override init(frame: CGRect) {
        super.init(frame: frame)
        registerForDraggedTypes([.fileURL])
    }

    required init?(coder: NSCoder) { fatalError() }

    private func urls(_ info: NSDraggingInfo) -> [URL] {
        info.draggingPasteboard.readObjects(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL] ?? []
    }

    override func draggingEntered(_ sender: NSDraggingInfo) -> NSDragOperation {
        (tab?.canTransfer ?? false) && !urls(sender).isEmpty ? .copy : []
    }

    override func draggingUpdated(_ sender: NSDraggingInfo) -> NSDragOperation { draggingEntered(sender) }

    override func performDragOperation(_ sender: NSDraggingInfo) -> Bool {
        let u = urls(sender)
        guard let tab, !u.isEmpty else { return false }
        DispatchQueue.main.async { tab.upload(u) }
        return true
    }

    override func send(source: TerminalView, data: ArraySlice<UInt8>) {
        // Solo i tasti digitati (thread principale), non le risposte automatiche del terminale.
        if Thread.isMainThread, data.contains(13), let tab {
            // Sessione finita: Invio riconnette (come su Windows).
            if MainActor.assumeIsolated({ !tab.running }) {
                MainActor.assumeIsolated { tab.reconnect() }
                return
            }
            MainActor.assumeIsolated { tab.commandStarted() }
        }
        super.send(source: source, data: data)
    }

    override func menu(for event: NSEvent) -> NSMenu? {
        let m = NSMenu()
        m.autoenablesItems = false
        let sel = (getSelection() ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let copyItem = item(L("Copia", "Copy"), "doc.on.doc") { [weak self] in self?.copy(self as Any) }
        copyItem.isEnabled = !sel.isEmpty
        m.addItem(copyItem)
        m.addItem(item(L("Incolla", "Paste"), "doc.on.clipboard") { [weak self] in self?.paste(self as Any) })
        if let tab, tab.canTransfer {
            m.addItem(.separator())
            let name = sel.components(separatedBy: .newlines).first ?? ""
            if !name.isEmpty, name.count < 512 {
                let short = name.count > 40 ? String(name.prefix(38)) + "…" : name
                m.addItem(item(L("Scarica «\(short)» in Download", "Download \"\(short)\" to Downloads"), "arrow.down.circle") {
                    tab.download(name, to: FileManager.default.urls(for: .downloadsDirectory, in: .userDomainMask)[0])
                })
                m.addItem(item(L("Scarica «\(short)» in…", "Download \"\(short)\" to…"), "folder") {
                    let p = NSOpenPanel()
                    p.canChooseFiles = false
                    p.canChooseDirectories = true
                    p.canCreateDirectories = true
                    p.prompt = L("Scarica qui", "Download here")
                    if p.runModal() == .OK, let u = p.url { tab.download(name, to: u) }
                })
            } else {
                let hint = NSMenuItem(title: L("Seleziona il nome di un file (doppio clic) per scaricarlo", "Select a file name (double-click) to download it"), action: nil, keyEquivalent: "")
                hint.isEnabled = false
                m.addItem(hint)
            }
            m.addItem(item(L("Carica file sulla macchina remota…", "Upload files to the remote machine…"), "arrow.up.circle") {
                let p = NSOpenPanel()
                p.canChooseDirectories = true
                p.allowsMultipleSelection = true
                p.prompt = L("Carica", "Upload")
                if p.runModal() == .OK { tab.upload(p.urls) }
            })
        }
        return m
    }

    private func item(_ title: String, _ symbol: String, _ action: @escaping () -> Void) -> NSMenuItem {
        let i = ClosureMenuItem(title: title, action: action)
        i.image = NSImage(systemSymbolName: symbol, accessibilityDescription: nil)
        return i
    }
}

/// Voce di menu che esegue una closure.
final class ClosureMenuItem: NSMenuItem {
    private let run: () -> Void
    init(title: String, action: @escaping () -> Void) {
        run = action
        super.init(title: title, action: #selector(fire), keyEquivalent: "")
        target = self
    }
    required init(coder: NSCoder) { fatalError() }
    @objc private func fire() { run() }
}

extension TermTab {
    /// Trasferimenti possibili: connessione SSH con un host (serve un ssh/scp separato).
    var canTransfer: Bool {
        guard let c = AppModel.shared?.conn(connID) else { return false }
        return c.protocol == .ssh && !c.host.isEmpty
    }

    /// Ultima cartella remota usata per host (come su Windows).
    private static var lastDir: [UInt64: String] = [:]

    private func askDir(title: String, text: String, initial: String, button: String) -> String? {
        let a = NSAlert()
        a.messageText = title
        a.informativeText = text
        let f = NSTextField(frame: NSRect(x: 0, y: 0, width: 360, height: 24))
        f.stringValue = initial
        f.placeholderString = L("~ = cartella home dell'utente", "~ = user's home folder")
        a.accessoryView = f
        a.addButton(withTitle: button)
        a.addButton(withTitle: L("Annulla", "Cancel"))
        a.window.initialFirstResponder = f
        guard a.runModal() == .alertFirstButtonReturn else { return nil }
        let d = f.stringValue.trimmingCharacters(in: .whitespaces)
        return d.isEmpty ? "~" : d
    }

    private func spec(_ op: String, _ args: [String: Any]) -> [String: Any]? {
        var a = args
        a["id"] = connID
        switch Core.action(op, a) {
        case .success(let v): return v
        case .failure(let e): AppModel.shared?.errorText = e.localizedDescription; return nil
        }
    }

    /// Avvia `program args` con l'ambiente della risposta (askpass, gateway).
    private func process(_ v: [String: Any], stdout: FileHandle? = nil) -> Process {
        let p = Process()
        p.executableURL = URL(fileURLWithPath: v["program"] as? String ?? "/usr/bin/ssh")
        p.arguments = v["args"] as? [String] ?? []
        var env = ProcessInfo.processInfo.environment
        let extra = v["env"] as? [String: String] ?? [:]
        for (k, val) in extra { env[k] = val }
        if extra["OMNIX_ASKPASS"] != nil || extra["OMNIX_ASKPASS_HOPS"] != nil, let exe = Bundle.main.executablePath {
            env["SSH_ASKPASS"] = exe
        }
        p.environment = env
        p.standardInput = FileHandle.nullDevice
        if let stdout { p.standardOutput = stdout }
        return p
    }

    // MARK: upload

    func upload(_ urls: [URL]) {
        guard let model = AppModel.shared, canTransfer, !urls.isEmpty, let c = model.conn(connID) else { return }
        let what = urls.count == 1 ? urls[0].lastPathComponent : L("\(urls.count) file", "\(urls.count) files")
        let target = c.username.isEmpty ? c.host : "\(c.username)@\(c.host)"
        guard let dir = askDir(title: L("Copia file sulla macchina remota", "Copy files to the remote machine"),
                               text: L("\(what) verso \(target):", "\(what) to \(target):"),
                               initial: Self.lastDir[connID] ?? "~", button: L("Copia", "Copy")) else { return }
        Self.lastDir[connID] = dir
        guard let v = spec("ssh.upload", ["files": urls.map(\.path), "dir": dir]) else { return }
        let size = v["size_label"] as? String ?? ""
        model.notify(L("Copia di \(what) (\(size)) su \(c.host) in corso…", "Copying \(what) (\(size)) to \(c.host)…"))
        let p = process(v)
        let err = Pipe()
        p.standardError = err
        let start = Date()
        p.terminationHandler = { proc in
            let e = String(data: err.fileHandleForReading.readDataToEndOfFile(), encoding: .utf8) ?? ""
            let ok = proc.terminationStatus == 0
            let secs = String(format: "%.1f", Date().timeIntervalSince(start))
            DispatchQueue.main.async {
                if ok {
                    model.notify(L("\(what) copiat\(urls.count == 1 ? "o" : "i") su \(c.host):\(dir)  (\(size), \(secs) s)", "\(what) copied to \(c.host):\(dir)  (\(size), \(secs) s)"))
                } else {
                    let last = e.split(separator: "\n").map { $0.trimmingCharacters(in: .whitespaces) }.last { !$0.isEmpty } ?? L("errore sconosciuto", "unknown error")
                    model.errorText = L("Copia su \(c.host) non riuscita: \(last)", "Copy to \(c.host) failed: \(last)")
                }
            }
        }
        do { try p.run() } catch { model.errorText = L("Impossibile avviare scp: \(error.localizedDescription)", "Could not start scp: \(error.localizedDescription)") }
    }

    // MARK: download

    func download(_ name: String, to dest: URL, dir: String? = nil, why: String? = nil) {
        guard let model = AppModel.shared, let c = model.conn(connID) else { return }
        var dir = dir
        if dir == nil, why != nil { return }
        var v = spec("ssh.download", ["name": name, "dir": dir ?? "", "title": termTitle])
        if v?["need_dir"] as? Bool == true {
            guard let d = askDir(title: L("Scarica dalla macchina remota", "Download from the remote machine"),
                                 text: L("In quale cartella di \(c.host) si trova «\(name)»?\nOmnix non riesce a saperlo da solo: scrivi la cartella (es. quella che mostra pwd).",
                                         "Which folder of \(c.host) contains \"\(name)\"?\nOmnix cannot tell on its own: type the folder (e.g. the one shown by pwd)."),
                                 initial: Self.lastDir[connID] ?? "~", button: L("Scarica", "Download")) else { return }
            Self.lastDir[connID] = d
            dir = d
            v = spec("ssh.download", ["name": name, "dir": d])
        }
        guard let v else { return }
        let local = v["local_name"] as? String ?? "download"
        let tried = v["dir"] as? String ?? ""
        let fm = FileManager.default
        let part = freeURL(dest, local + ".omnix-part")
        guard fm.createFile(atPath: part.path, contents: nil), let out = try? FileHandle(forWritingTo: part) else {
            model.errorText = L("Impossibile scrivere in \(dest.path).", "Cannot write to \(dest.path).")
            return
        }
        model.notify(L("Scaricamento di \(local) da \(c.host) in corso…", "Downloading \(local) from \(c.host)…"))
        let p = process(v, stdout: out)
        let err = Pipe()
        p.standardError = err
        let start = Date()
        p.terminationHandler = { proc in
            try? out.close()
            let e = String(data: err.fileHandleForReading.readDataToEndOfFile(), encoding: .utf8) ?? ""
            let lines = e.split(separator: "\n").map { $0.trimmingCharacters(in: .whitespaces) }
            let ok = proc.terminationStatus == 0
            let secs = String(format: "%.1f", Date().timeIntervalSince(start))
            DispatchQueue.main.async {
                let fm = FileManager.default
                if ok {
                    let isDir = lines.contains("OMNIX:DIR")
                    let final = self.freeURL(dest, isDir ? local + ".tar" : local)
                    let size = ByteCountFormatter.string(fromByteCount: Int64((try? fm.attributesOfItem(atPath: part.path)[.size] as? Int) ?? 0), countStyle: .file)
                    do {
                        try fm.moveItem(at: part, to: final)
                        model.notify(L("\(final.lastPathComponent) scaricato in \(dest.path)  (\(size), \(secs) s)", "\(final.lastPathComponent) downloaded to \(dest.path)  (\(size), \(secs) s)"))
                        NSWorkspace.shared.activateFileViewerSelecting([final])
                    } catch {
                        model.errorText = L("Scaricamento riuscito ma impossibile rinominare il file: \(error.localizedDescription)", "Download succeeded but the file could not be renamed: \(error.localizedDescription)")
                    }
                    return
                }
                try? fm.removeItem(at: part)
                let nodir = lines.first { $0.hasPrefix("OMNIX:NODIR") }.map { String($0.dropFirst(11)).trimmingCharacters(in: .whitespaces) }
                let nofile = lines.first { $0.hasPrefix("OMNIX:NOFILE") }.map { String($0.dropFirst(12)).trimmingCharacters(in: .whitespaces) }
                if nodir != nil || nofile != nil {
                    // Cartella o file non trovati: si chiede la cartella giusta e si riprova.
                    let t = tried.isEmpty ? (nofile ?? nodir ?? "") : tried
                    let why = nodir != nil ? L("La cartella «\(t)» non esiste su \(c.host).", "Folder \"\(t)\" does not exist on \(c.host).")
                        : L("«\(name)» non c'è in \(nofile ?? "").", "\"\(name)\" is not in \(nofile ?? "").")
                    guard let d = self.askDir(title: L("Scarica dalla macchina remota", "Download from the remote machine"),
                                              text: why + L("\nIn quale cartella di \(c.host) si trova «\(name)»? (es. quella che mostra pwd)", "\nWhich folder of \(c.host) contains \"\(name)\"? (e.g. the one shown by pwd)"),
                                              initial: t, button: L("Scarica", "Download")) else { return }
                    Self.lastDir[self.connID] = d
                    self.download(name, to: dest, dir: d)
                    return
                }
                let last = lines.last { !$0.isEmpty && !$0.hasPrefix("OMNIX:") } ?? L("errore sconosciuto", "unknown error")
                model.errorText = L("Scaricamento da \(c.host) non riuscito: \(last)", "Download from \(c.host) failed: \(last)")
            }
        }
        do { try p.run() } catch {
            try? out.close()
            try? fm.removeItem(at: part)
            model.errorText = L("Impossibile avviare ssh: \(error.localizedDescription)", "Could not start ssh: \(error.localizedDescription)")
        }
    }

    /// "nome.ext", poi "nome (2).ext"… se esiste già.
    func freeURL(_ dir: URL, _ name: String) -> URL {
        let fm = FileManager.default
        var u = dir.appendingPathComponent(name)
        guard fm.fileExists(atPath: u.path) else { return u }
        let ext = (name as NSString).pathExtension
        let stem = (name as NSString).deletingPathExtension
        for n in 2... {
            u = dir.appendingPathComponent(ext.isEmpty ? "\(stem) (\(n))" : "\(stem) (\(n)).\(ext)")
            if !fm.fileExists(atPath: u.path) { return u }
        }
        return u
    }
}
