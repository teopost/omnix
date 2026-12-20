// Profili di credenziali e impostazioni (lingua, cartella dei dati, backup).
import AppKit
import SwiftUI

// MARK: - profili di credenziali

struct CredView: Codable, Identifiable, Hashable {
    var id: UInt64
    var name: String
    var folder: String
    var username: String
    var domain: String
    var source: String
    var op_ref: String
    var op_label: String
    var summary: String
    var has_password: Bool
    var used_by: Int
}

/// Finestra Credenziali: profili riutilizzabili (utente e password nel Portachiavi, oppure un
/// elemento di 1Password), da scegliere nelle connessioni o con le regole.
struct CredentialsView: View {
    @EnvironmentObject var model: AppModel
    @State private var list: [CredView] = []
    @State private var selected: UInt64?
    @State private var draft = CredView(id: 0, name: "", folder: "", username: "", domain: "", source: "local", op_ref: "",
                                        op_label: "", summary: "", has_password: false, used_by: 0)
    @State private var password = ""

    var body: some View {
        NavigationSplitView {
            List(list, selection: $selected) { c in
                VStack(alignment: .leading, spacing: 2) {
                    Text(c.folder.isEmpty ? c.name : "\(c.folder) › \(c.name)")
                    Text(c.summary).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                }
                .tag(c.id)
            }
            .navigationSplitViewColumnWidth(min: 200, ideal: 240)
            .toolbar {
                Button { newProfile() } label: { Label(L("Nuovo profilo", "New profile"), systemImage: "plus") }
            }
        } detail: {
            if selected != nil || editingNew {
                editor
            } else {
                ContentUnavailableView(L("Nessun profilo selezionato", "No profile selected"), systemImage: "person.badge.key",
                                       description: Text(L("I profili si usano in più connessioni: si cambia la password una volta sola.",
                                                           "Profiles are shared by several connections: change the password once.")))
            }
        }
        .frame(minWidth: 640, minHeight: 420)
        .onAppear(perform: reload)
        .onChange(of: selected) {
            editingNew = false
            if let c = list.first(where: { $0.id == selected }) { draft = c; password = "" }
        }
    }

    @State private var editingNew = false

    private var editor: some View {
        Form {
            Section {
                TextField(L("Nome", "Name"), text: $draft.name, prompt: Text("ACME admin"))
                TextField(L("Cartella", "Folder"), text: $draft.folder, prompt: Text(L("(radice)", "(root)")))
                Picker(L("Origine", "Source"), selection: $draft.source) {
                    Text(L("Portachiavi", "Keychain")).tag("local")
                    Text("1Password").tag("1password")
                }
            }
            Section(L("Accesso", "Sign-in")) {
                TextField(L("Utente", "User"), text: $draft.username, prompt: Text(draft.source == "1password" ? L("dall'elemento", "from the item") : ""))
                TextField(L("Dominio", "Domain"), text: $draft.domain)
                if draft.source == "local" {
                    SecureField(draft.has_password ? L("Password (salvata: lascia vuoto per tenerla)", "Password (saved: leave empty to keep it)")
                                : L("Password", "Password"), text: $password)
                } else {
                    TextField(L("Elemento 1Password", "1Password item"), text: $draft.op_ref, prompt: Text("op://Vault/Elemento"))
                    Text(L("Riferimento dell'elemento (op://vault/elemento): utente e password si leggono con la CLI «op» al momento della connessione.",
                           "Item reference (op://vault/item): username and password are read with the «op» CLI when connecting."))
                        .font(.caption).foregroundStyle(.secondary)
                }
            }
            if draft.id != 0 {
                Section {
                    LabeledContent(L("Usato da", "Used by"), value: L("\(draft.used_by) connessioni", "\(draft.used_by) connections"))
                }
            }
            HStack {
                if draft.id != 0 {
                    Button(L("Elimina", "Delete"), role: .destructive) { delete() }
                }
                Spacer()
                Button(L("Salva", "Save")) { save() }.keyboardShortcut(.defaultAction).disabled(draft.name.trimmingCharacters(in: .whitespaces).isEmpty)
            }
        }
        .formStyle(.grouped)
    }

    private func reload() {
        list = (model.report(Core.action("cred.list", key: "credentials", as: [CredView].self)) ?? [])
            .sorted { "\($0.folder)/\($0.name)".localizedStandardCompare("\($1.folder)/\($1.name)") == .orderedAscending }
    }

    private func newProfile() {
        selected = nil
        editingNew = true
        draft = CredView(id: 0, name: "", folder: "", username: "", domain: "", source: "local", op_ref: "", op_label: "", summary: "",
                         has_password: false, used_by: 0)
        password = ""
    }

    private func save() {
        var f: [String: Any] = ["id": draft.id, "name": draft.name.trimmingCharacters(in: .whitespaces), "folder": normGroup(draft.folder),
                                "username": draft.username.trimmingCharacters(in: .whitespaces), "domain": draft.domain.trimmingCharacters(in: .whitespaces),
                                "source": draft.source, "op_ref": draft.op_ref.trimmingCharacters(in: .whitespaces)]
        if draft.source == "local", !password.isEmpty { f["password"] = password }
        guard let r = model.report(Core.action("cred.save", f)) else { return }
        let id = (r["id"] as? NSNumber)?.uint64Value ?? 0
        reload()
        model.reload()
        editingNew = false
        selected = id
        if let c = list.first(where: { $0.id == id }) { draft = c }
        password = ""
    }

    private func delete() {
        let alert = NSAlert()
        alert.messageText = L("Eliminare il profilo «\(draft.name)»?", "Delete the profile \"\(draft.name)\"?")
        if draft.used_by > 0 {
            alert.informativeText = L("Lo usano \(draft.used_by) connessioni: torneranno a utente e password propri.",
                                      "\(draft.used_by) connections use it: they go back to their own username and password.")
        }
        alert.alertStyle = .warning
        alert.addButton(withTitle: L("Elimina", "Delete"))
        alert.addButton(withTitle: L("Annulla", "Cancel"))
        guard alert.runModal() == .alertFirstButtonReturn else { return }
        model.report(Core.action("cred.delete", ["id": draft.id]))
        selected = nil
        reload()
        model.reload()
    }
}

// MARK: - impostazioni

struct SettingsView: View {
    @EnvironmentObject var model: AppModel
    @State private var lang = ""
    @State private var dataPath = ""
    @State private var customDir: String?
    @State private var backupDir = ""
    @State private var backupKeep = 30

    var body: some View {
        Form {
            Section(L("Generale", "General")) {
                Picker(L("Lingua · Language", "Language · Lingua"), selection: $lang) {
                    Text(L("Come il sistema", "Same as system")).tag("")
                    Text("Italiano").tag("it")
                    Text("English").tag("en")
                }
                .onChange(of: lang) { _, v in
                    model.report(Core.action("settings.set", ["lang": v]))
                    if v.isEmpty { Core.setLanguage() }
                    model.reload()
                }
            }
            Section(L("Dati", "Data")) {
                LabeledContent(L("File delle connessioni", "Connections file")) {
                    Text(dataPath).textSelection(.enabled).lineLimit(2).truncationMode(.middle)
                }
                Text(L("Una cartella sincronizzata (iCloud Drive, Dropbox, OneDrive…) condivide le connessioni con altri computer, anche con Omnix per Windows. Le password restano nel Portachiavi di ogni computer.",
                       "A synced folder (iCloud Drive, Dropbox, OneDrive…) shares the connections with other computers, Omnix for Windows included. Passwords stay in each computer's Keychain."))
                    .font(.caption).foregroundStyle(.secondary)
                HStack {
                    Button(L("Scegli cartella…", "Choose folder…")) { chooseDataDir() }
                    if customDir != nil {
                        Button(L("Torna alla cartella locale", "Back to the local folder")) { moveData(to: "") }
                    }
                    Button(L("Mostra nel Finder", "Show in Finder")) {
                        NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: dataPath)])
                    }
                }
            }
            Section(L("Backup", "Backup")) {
                LabeledContent(L("Cartella", "Folder")) { Text(backupDir).textSelection(.enabled).lineLimit(2).truncationMode(.middle) }
                Stepper(L("Copie giornaliere da tenere: \(backupKeep)", "Daily copies to keep: \(backupKeep)"), value: $backupKeep, in: 1...365)
                    .onChange(of: backupKeep) { _, v in model.report(Core.action("settings.set", ["backup_keep": v])) }
                HStack {
                    Button(L("Scegli cartella…", "Choose folder…")) {
                        if let u = pickFolder() {
                            model.report(Core.action("settings.set", ["backup_dir": u.path]))
                            reload()
                        }
                    }
                    Button(L("Predefinita", "Default")) {
                        model.report(Core.action("settings.set", ["backup_dir": ""]))
                        reload()
                    }
                }
            }
        }
        .formStyle(.grouped)
        .frame(width: 560, height: 520)
        .onAppear(perform: reload)
    }

    private func reload() {
        guard let s = model.report(Core.action("settings.get")) else { return }
        lang = s["lang"] as? String ?? ""
        dataPath = s["data_path"] as? String ?? ""
        customDir = s["custom_dir"] as? String
        backupDir = s["backup_dir_effective"] as? String ?? ""
        backupKeep = s["backup_keep"] as? Int ?? 30
    }

    private func pickFolder() -> URL? {
        let p = NSOpenPanel()
        p.canChooseFiles = false
        p.canChooseDirectories = true
        p.canCreateDirectories = true
        return p.runModal() == .OK ? p.url : nil
    }

    private func chooseDataDir() {
        guard let u = pickFolder() else { return }
        moveData(to: u.path)
    }

    /// Come su Windows: se nella cartella c'è già un file di connessioni si sceglie se usarlo
    /// o sostituirlo (quello presente va in "backup").
    private func moveData(to dir: String) {
        var mode = "replace"
        if !dir.isEmpty, let c = model.report(Core.action("data.check", ["dir": dir])), c["exists"] as? Bool == true {
            let alert = NSAlert()
            alert.messageText = L("Nella cartella c'è già un file di connessioni", "The folder already contains a connections file")
            alert.informativeText = L("Per esempio salvato da un altro computer. Usare quelle connessioni o sostituirle con quelle attuali? (Il file sostituito viene salvato in «backup».)",
                                      "For example saved by another computer. Use those connections or replace them with the current ones? (The replaced file is saved in \"backup\".)")
            alert.addButton(withTitle: L("Usa quelle", "Use those"))
            alert.addButton(withTitle: L("Sostituisci", "Replace"))
            alert.addButton(withTitle: L("Annulla", "Cancel"))
            switch alert.runModal() {
            case .alertFirstButtonReturn:
                guard c["readable"] as? Bool == true else {
                    model.errorText = L("Il file in quella cartella non è leggibile: non lo uso.", "The file in that folder cannot be read: not using it.")
                    return
                }
                mode = "use"
            case .alertSecondButtonReturn: mode = "replace"
            default: return
            }
        }
        model.report(Core.action("data.move", ["dir": dir, "mode": mode]))
        model.reload()
        reload()
    }
}
