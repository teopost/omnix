// Operazioni sull'albero: cartelle (nuova, rinomina, sposta, elimina, colore, icona) e
// connessioni (sposta, duplica, colore, icona). La logica è in omnix-core (tree.rs), la stessa
// dell'app Windows; qui solo le domande all'utente.
import AppKit
import SwiftUI

/// "A / B//C/" → "A/B/C".
func normGroup(_ g: String) -> String {
    g.split(separator: "/").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }.joined(separator: "/")
}

func parentFolder(_ p: String) -> String {
    guard let i = p.lastIndex(of: "/") else { return "" }
    return String(p[..<i])
}

func folderName(_ p: String) -> String {
    p.split(separator: "/").last.map(String.init) ?? p
}

/// Testo scritto dall'utente in una finestra di dialogo (nil = annullato).
@MainActor
func askText(_ title: String, message: String = "", initial: String = "", ok: String = L("OK", "OK")) -> String? {
    let alert = NSAlert()
    alert.messageText = title
    alert.informativeText = message
    alert.addButton(withTitle: ok)
    alert.addButton(withTitle: L("Annulla", "Cancel"))
    let field = NSTextField(string: initial)
    field.frame = NSRect(x: 0, y: 0, width: 300, height: 24)
    alert.accessoryView = field
    alert.window.initialFirstResponder = field
    guard alert.runModal() == .alertFirstButtonReturn else { return nil }
    let v = field.stringValue.trimmingCharacters(in: .whitespaces)
    return v.isEmpty ? nil : v
}

extension AppModel {
    /// Mostra l'errore, se c'è.
    @discardableResult
    func report<T>(_ r: Result<T, Error>) -> T? {
        switch r {
        case .success(let v): return v
        case .failure(let e): errorText = e.localizedDescription; return nil
        }
    }

    /// Tutte le cartelle, per i menu "Sposta in".
    var folderPaths: [String] { (library.folders ?? []).map(\.path) }

    // MARK: cartelle aperte e chiuse

    static let favoritesKey = "\u{1}preferiti"

    func expansionKey(_ node: Node) -> String {
        node.folder?.path ?? node.id
    }

    /// Sezione del pannello aperta o chiusa (stessa chiave dell'app Windows).
    func sectionExpanded(_ key: String) -> Binding<Bool> {
        Binding {
            !(self.library.collapsed ?? []).contains(key)
        } set: { open in
            var c = self.library.collapsed ?? []
            c.removeAll { $0 == key }
            if !open { c.append(key) }
            self.library.collapsed = c
            Core.action("ui.collapse", ["key": key, "collapsed": !open])
        }
    }

    /// "w:12" / "wfav:12" → 12.
    static func wsID(_ key: String) -> UInt64? {
        guard key.hasPrefix("w:") || key.hasPrefix("wfav:"), let n = key.split(separator: ":").last else { return nil }
        return UInt64(n)
    }

    func isExpanded(_ node: Node) -> Binding<Bool> {
        let key = expansionKey(node)
        return Binding {
            !(self.library.collapsed ?? []).contains(key)
        } set: { open in
            var c = self.library.collapsed ?? []
            c.removeAll { $0 == key }
            if !open { c.append(key) }
            self.library.collapsed = c
            Core.action("ui.collapse", ["key": key, "collapsed": !open])
        }
    }

    // MARK: cartelle

    func newFolder(in parent: String? = nil) {
        let parent = parent ?? currentFolder
        let title = parent.isEmpty ? L("Nuova cartella", "New folder")
            : L("Nuova cartella in \(parent.replacingOccurrences(of: "/", with: " › "))", "New folder in \(parent.replacingOccurrences(of: "/", with: " › "))")
        guard let name = askText(title, message: L("Nome della cartella", "Folder name"), ok: L("Crea", "Create")) else { return }
        if let r = report(Core.action("folder.create", ["parent": parent, "name": name])), let p = r["path"] as? String {
            reload()
            selection = ["f:" + p]
        }
    }

    func renameFolder(_ path: String) {
        guard let name = askText(L("Rinomina cartella", "Rename folder"), initial: folderName(path), ok: L("Rinomina", "Rename")),
              name != folderName(path) else { return }
        if let r = report(Core.action("folder.rename", ["path": path, "name": name])), let p = r["path"] as? String {
            reload()
            selection = ["f:" + p]
        }
    }

    func moveFolder(_ path: String, to target: String) {
        if let r = report(Core.action("folder.move", ["path": path, "target": target])), let p = r["path"] as? String {
            reload()
            selection = ["f:" + p]
        }
    }

    /// Elimina la cartella: se contiene connessioni si sceglie se spostarle su di un livello
    /// o eliminare tutto, come su Windows.
    func deleteFolder(_ path: String) {
        let name = folderName(path)
        let parent = parentFolder(path)
        let info = report(Core.action("folder.info", ["path": path])) ?? [:]
        let n = info["connections"] as? Int ?? 0
        let synced = info["synced"] as? Int ?? 0
        var mode = "all"
        let alert = NSAlert()
        alert.alertStyle = .warning
        if n == 0 {
            alert.messageText = L("Eliminare la cartella «\(name)»?", "Delete the folder \"\(name)\"?")
            alert.addButton(withTitle: L("Elimina", "Delete"))
            alert.addButton(withTitle: L("Annulla", "Cancel"))
            guard alert.runModal() == .alertFirstButtonReturn else { return }
        } else {
            let up = parent.isEmpty ? L("radice", "root") : "«\(folderName(parent))»"
            alert.messageText = L("Elimina cartella", "Delete folder")
            var text = L("La cartella «\(name)» contiene \(n) connessioni (sottocartelle comprese).\n\nPuoi spostarle nella cartella superiore (\(up)) ed eliminare solo la cartella, oppure eliminare tutto.",
                         "The folder \"\(name)\" contains \(n) connections (subfolders included).\n\nYou can move them to the parent folder (\(up)) and delete only the folder, or delete everything.")
            if synced > 0 {
                text += L("\n\n\(synced) sono VM di vCenter: la loro cartella la decide la sincronizzazione, quindi non si spostano.",
                          "\n\n\(synced) are vCenter VMs: their folder is set by the sync, so they are not moved.")
            }
            alert.informativeText = text
            alert.addButton(withTitle: L("Sposta in \(up)", "Move to \(up)"))
            alert.addButton(withTitle: L("Elimina tutto (\(n))", "Delete everything (\(n))"))
            alert.addButton(withTitle: L("Annulla", "Cancel"))
            switch alert.runModal() {
            case .alertFirstButtonReturn: mode = "move_up"
            case .alertSecondButtonReturn:
                let confirm = NSAlert()
                confirm.alertStyle = .critical
                confirm.messageText = L("Eliminare definitivamente la cartella «\(name)» con \(n) connessioni e le loro password salvate?",
                                        "Permanently delete the folder \"\(name)\" with \(n) connections and their saved passwords?")
                confirm.addButton(withTitle: L("Elimina tutto", "Delete everything"))
                confirm.addButton(withTitle: L("Annulla", "Cancel"))
                guard confirm.runModal() == .alertFirstButtonReturn else { return }
            default: return
            }
        }
        report(Core.action("folder.delete", ["path": path, "mode": mode]))
        reload()
        selection = parent.isEmpty ? [] : ["f:" + parent]
    }

    func setFolderStyle(_ path: String, color: String? = nil, icon: String? = nil) {
        let f = library.folders?.first { $0.path == path }
        // Il colore della cartella arriva come #RRGGBB: si ritrova la chiave.
        let meta = Meta.load()
        let curColor = meta.colors.first { $0.hex.caseInsensitiveCompare(f?.color ?? "") == .orderedSame }?.key ?? ""
        report(Core.action("folder.style", ["path": path, "color": color ?? curColor, "icon": icon ?? (f?.icon ?? "")]))
        reload()
    }

    // MARK: connessioni

    func moveConnections(_ ids: [UInt64], to target: String) {
        guard let r = report(Core.action("conn.move", ["ids": ids, "target": target])) else { return }
        if (r["synced"] as? Int ?? 0) > 0 {
            errorText = L("Le VM importate da vCenter restano nelle cartelle decise dalla sincronizzazione.",
                          "VMs imported from vCenter stay in the folders set by the sync.")
        }
        reload()
    }

    func duplicate(_ c: Conn) {
        if let r = report(Core.action("conn.duplicate", ["id": c.id])), let id = r["id"] as? UInt64 ?? (r["id"] as? Int).map(UInt64.init) {
            reload()
            selection = ["c:\(id)"]
        }
    }

    func setStyle(_ list: [Conn], color: String? = nil, icon: String? = nil) {
        for c in list {
            var f: [String: Any] = ["id": c.id]
            if let color { f["color"] = color }
            if let icon { f["icon"] = icon }
            report(Core.save(f))
        }
        reload()
    }

    func openAll(_ list: [Conn]) {
        for c in list { open(c) }
    }

    // MARK: trascinamento

    /// Voci trascinate ("c:<id>", "fav:<id>", "f:<percorso>") rilasciate nella cartella `target`.
    func drop(_ items: [String], into target: String) -> Bool {
        let ids = items.compactMap(Self.connID)
        if !ids.isEmpty { moveConnections(ids, to: target) }
        for f in items where f.hasPrefix("f:") {
            let path = String(f.dropFirst(2))
            if path != target { moveFolder(path, to: target) }
        }
        return true
    }
}

// MARK: - menu

/// Sottomenu "Sposta in": radice e tutte le cartelle.
struct MoveMenu: View {
    @EnvironmentObject var model: AppModel
    let exclude: String?
    let action: (String) -> Void

    var body: some View {
        Menu(L("Sposta in", "Move to")) {
            Button(L("(radice)", "(root)")) { action("") }
            Divider()
            ForEach(model.folderPaths.filter { p in exclude.map { p != $0 && !p.hasPrefix($0 + "/") } ?? true }, id: \.self) { p in
                Button(p.replacingOccurrences(of: "/", with: " › ")) { action(p) }
            }
        }
    }
}

struct ColorMenu: View {
    let meta: Meta
    let action: (String) -> Void

    var body: some View {
        Menu(L("Colore", "Color")) {
            Button(L("Nessuno", "None")) { action("") }
            Divider()
            ForEach(meta.colors, id: \.key) { c in
                Button { action(c.key) } label: {
                    Label { Text(c.name) } icon: { Image(systemName: "circle.fill").foregroundStyle(SwiftUI.Color(hex: c.hex) ?? .gray) }
                }
            }
        }
    }
}

struct IconMenu: View {
    let meta: Meta
    let action: (String) -> Void

    var body: some View {
        Menu(L("Icona", "Icon")) {
            Button(L("Predefinita", "Default")) { action("") }
            Divider()
            ForEach(meta.icons, id: \.key) { i in
                Button { action(i.key) } label: { Label(i.name, systemImage: sfSymbol(forIcon: i.key) ?? "questionmark") }
            }
        }
    }
}
