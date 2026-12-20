// Cartelle nelle sezioni Credenziali e Spazi di lavoro (come su Windows): nuova, rinomina,
// elimina (il contenuto sale di un livello), trascinamento dei profili/spazi nelle cartelle;
// «Ordina alfabeticamente» per le sezioni e le cartelle delle connessioni.
import AppKit
import SwiftUI

enum Sec: String {
    case cred, ws

    var sectionKey: String { self == .cred ? SectionKey.credentials : SectionKey.workspaces }
    /// Tag della cartella nell'albero: "kf:A/B" o "wf:A/B".
    func tag(_ path: String) -> String { (self == .cred ? "kf:" : "wf:") + path }
    static func folder(of tag: String) -> (Sec, String)? {
        if tag.hasPrefix("kf:") { return (.cred, String(tag.dropFirst(3))) }
        if tag.hasPrefix("wf:") { return (.ws, String(tag.dropFirst(3))) }
        return nil
    }
}

extension AppModel {
    func secFolders(_ sec: Sec) -> [String] { sec == .cred ? credFolders : wsFolders }

    func loadSecFolders() {
        credFolders = (try? Core.action("secfolder.list", ["sec": "cred"]).get()["folders"] as? [String]) ?? []
        wsFolders = (try? Core.action("secfolder.list", ["sec": "ws"]).get()["folders"] as? [String]) ?? []
    }

    func newSecFolder(_ sec: Sec, in parent: String) {
        let title = parent.isEmpty ? L("Nuova cartella", "New folder")
            : L("Nuova cartella in \(parent.replacingOccurrences(of: "/", with: " › "))", "New folder in \(parent.replacingOccurrences(of: "/", with: " › "))")
        guard let name = askText(title, message: L("Nome della cartella", "Folder name"), ok: L("Crea", "Create")) else { return }
        if let r = report(Core.action("secfolder.create", ["sec": sec.rawValue, "parent": parent, "name": name])), let p = r["path"] as? String {
            reload()
            sectionExpanded(sec.sectionKey).wrappedValue = true
            selection = [sec.tag(p)]
            notify(sec == .cred ? L("Cartella «\(name)» creata: trascinaci dentro le credenziali.", "Folder \"\(name)\" created: drag credentials into it.")
                                : L("Cartella «\(name)» creata: trascinaci dentro gli spazi di lavoro.", "Folder \"\(name)\" created: drag workspaces into it."))
        }
    }

    func renameSecFolder(_ sec: Sec, _ path: String) {
        let old = folderName(path)
        guard let name = askText(L("Rinomina cartella", "Rename folder"), initial: old, ok: L("Rinomina", "Rename")), name != old else { return }
        if let r = report(Core.action("secfolder.rename", ["sec": sec.rawValue, "path": path, "name": name])), let p = r["path"] as? String {
            reload()
            selection = [sec.tag(p)]
        }
    }

    func deleteSecFolder(_ sec: Sec, _ path: String) {
        let n = (try? Core.action("secfolder.count", ["sec": sec.rawValue, "path": path]).get()["count"] as? Int) ?? 0
        if n > 0 {
            let parent = path.split(separator: "/").dropLast().joined(separator: " › ")
            let whereTo = parent.isEmpty ? L("fuori dalle cartelle", "out of folders") : L("nella cartella «\(parent)»", "into the folder \"\(parent)\"")
            let what = sec == .cred ? L("I \(n) profili che contiene", "The \(n) profiles it contains") : L("I \(n) spazi di lavoro che contiene", "The \(n) workspaces it contains")
            guard confirm(L("Eliminare la cartella «\(folderName(path))»?\n\n\(what) non vengono eliminati: passano \(whereTo).",
                            "Delete the folder \"\(folderName(path))\"?\n\n\(what) are not deleted: they move \(whereTo).")) else { return }
        }
        report(Core.action("secfolder.delete", ["sec": sec.rawValue, "path": path]))
        reload()
    }

    /// Sposta profili/spazi di lavoro in una cartella ("" = fuori dalle cartelle).
    func putInSecFolder(_ sec: Sec, ids: [UInt64], folder: String) {
        guard !ids.isEmpty else { return }
        report(Core.action("secfolder.put", ["sec": sec.rawValue, "ids": ids, "folder": folder]))
        reload()
    }

    /// Trascinamento nella sezione: "k:<id>"/"w:<id>" → cartella.
    @discardableResult
    func dropSec(_ sec: Sec, _ items: [String], into folder: String) -> Bool {
        let prefix = sec == .cred ? "k:" : "w:"
        let ids = items.filter { $0.hasPrefix(prefix) }.compactMap { UInt64($0.dropFirst(prefix.count)) }
        guard !ids.isEmpty else { return false }
        putInSecFolder(sec, ids: ids, folder: folder)
        return true
    }

    func sortAlpha(_ what: String, path: String = "") {
        report(Core.action("sort.alpha", ["what": what, "path": path]))
        reload()
        notify(L("Ordine alfabetico ripristinato.", "Alphabetical order restored."))
    }
}

/// Contenuto di una sezione con cartelle: sottocartelle e poi elementi della cartella `path`.
struct SecTree<Item: Identifiable, Row: View>: View {
    @EnvironmentObject var model: AppModel
    let sec: Sec
    let path: String
    let items: [Item]
    let folderOf: (Item) -> String
    let tagOf: (Item) -> String
    @ViewBuilder let row: (Item) -> Row

    var body: some View {
        let folders = model.secFolders(sec).filter { parentPath($0) == path }
        ForEach(folders, id: \.self) { f in
            let inside = items.filter { folderOf($0) == f || folderOf($0).hasPrefix(f + "/") }.count
            DisclosureGroup(isExpanded: model.sectionExpanded(sec.sectionKey + "/" + f)) {
                AnyView(SecTree(sec: sec, path: f, items: items, folderOf: folderOf, tagOf: tagOf, row: row))
            } label: {
                HStack(spacing: 7) {
                    GlyphView(glyph: .folder, color: WinPalette.folder)
                    Text(folderName(f)).lineLimit(1)
                    Spacer(minLength: 4)
                    if inside > 0 { Text("\(inside)").font(.caption.monospacedDigit()).foregroundStyle(.tertiary) }
                }
                .tag(sec.tag(f))
                .dropDestination(for: String.self) { ids, _ in model.dropSec(sec, ids, into: f) }
            }
        }
        ForEach(items.filter { folderOf($0) == path }) { i in
            row(i).tag(tagOf(i)).draggable(tagOf(i))
        }
    }

    private func parentPath(_ p: String) -> String {
        guard let i = p.lastIndex(of: "/") else { return "" }
        return String(p[..<i])
    }
}

/// «Sposta nella cartella» per profili e spazi di lavoro.
struct SecMoveMenu: View {
    @EnvironmentObject var model: AppModel
    let sec: Sec
    let ids: [UInt64]
    let current: String

    var body: some View {
        Menu(L("Sposta nella cartella", "Move to folder"), systemImage: "folder") {
            Button(L("(fuori dalle cartelle)", "(no folder)") + (current.isEmpty ? "  ✓" : "")) { model.putInSecFolder(sec, ids: ids, folder: "") }
            if !model.secFolders(sec).isEmpty { Divider() }
            ForEach(model.secFolders(sec), id: \.self) { f in
                Button(f.replacingOccurrences(of: "/", with: " › ") + (current == f ? "  ✓" : "")) { model.putInSecFolder(sec, ids: ids, folder: f) }
            }
            Divider()
            Button(L("Nuova cartella…", "New folder…"), systemImage: "folder.badge.plus") { model.newSecFolder(sec, in: "") }
        }
    }
}
