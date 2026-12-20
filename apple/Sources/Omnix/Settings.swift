// Profili di credenziali e impostazioni (lingua, cartella dei dati, backup).
import AppKit
import ServiceManagement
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

/// Profilo di credenziali nel pannello di dettaglio: utente e password nel Portachiavi oppure un
/// elemento di 1Password, da scegliere nelle connessioni, nei gateway o con le regole.
struct CredentialDetail: View {
    @EnvironmentObject var model: AppModel
    let cred: CredView
    /// Aperto con "Proprietà…": Salva chiude la finestra, c'è Annulla.
    var inSheet = false
    @Environment(\.dismiss) private var dismiss
    @State private var draft: CredView
    @State private var password = ""
    @State private var picking = false
    @State private var chosenRef = ""
    @State private var testing = false

    init(cred: CredView, inSheet: Bool = false) {
        self.cred = cred
        self.inSheet = inSheet
        _draft = State(initialValue: cred)
    }

    var body: some View {
        VStack(spacing: 0) {
            DetailHeader(glyph: draft.source == "1password" ? .onePassword : .key, color: WinPalette.textDim,
                         title: draft.name, subtitle: L("Profilo di credenziali", "Credential profile") + (cred.summary.isEmpty ? "" : "  ·  " + cred.summary))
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
                        SecureField(cred.has_password ? L("Password (salvata: lascia vuoto per tenerla)", "Password (saved: leave empty to keep it)")
                                    : L("Password", "Password"), text: $password)
                    } else {
                        LabeledContent(L("Elemento", "Item")) {
                            HStack {
                                Text(draft.op_label.isEmpty ? (draft.op_ref.isEmpty ? L("nessuno", "none") : draft.op_ref) : draft.op_label)
                                    .foregroundStyle(draft.op_ref.isEmpty ? .secondary : .primary).lineLimit(1)
                                Button(L("Scegli…", "Choose…")) { picking = true }
                            }
                        }
                        TextField(L("Riferimento", "Reference"), text: $draft.op_ref, prompt: Text("op://Vault/Elemento"))
                            .onChange(of: draft.op_ref) { _, new in if new != chosenRef { draft.op_label = "" } }
                        Text(L("Scegli vault ed elemento con «Scegli…». Utente e password si leggono con la CLI «op» al momento della connessione.",
                               "Pick vault and item with \"Choose…\". Username and password are read with the «op» CLI when connecting."))
                            .font(.caption).foregroundStyle(.secondary)
                    }
                }
                Section {
                    LabeledContent(L("Usato da", "Used by"), value: L("\(cred.used_by) connessioni", "\(cred.used_by) connections"))
                }
            }
            .formStyle(.grouped)
            HStack {
                Button(L("Elimina", "Delete"), role: .destructive) { if inSheet { dismiss() }; model.deleteCredential(cred) }
                Button(L("Verifica", "Test")) { test() }.disabled(testing)
                if testing { ProgressView().controlSize(.small) }
                Spacer()
                if inSheet { Button(L("Annulla", "Cancel")) { dismiss() }.keyboardShortcut(.cancelAction) }
                Button(L("Salva", "Save")) { save() }.keyboardShortcut("s").disabled(draft.name.trimmingCharacters(in: .whitespaces).isEmpty)
            }
            .padding()
        }
        .sheet(isPresented: $picking) {
            OnePasswordPicker(current: draft.op_ref) { item in
                chosenRef = item.reference
                draft.op_ref = item.reference
                draft.op_label = item.label
            }
            .environmentObject(model)
        }
    }

    private func fields() -> [String: Any] {
        ["id": draft.id, "name": draft.name.trimmingCharacters(in: .whitespaces), "folder": normGroup(draft.folder),
         "username": draft.username.trimmingCharacters(in: .whitespaces), "domain": draft.domain.trimmingCharacters(in: .whitespaces),
         "source": draft.source, "op_ref": draft.op_ref.trimmingCharacters(in: .whitespaces), "op_label": draft.op_label]
    }

    /// Come «Verifica» su Windows: utente risolto e se la password si legge.
    private func test() {
        if draft.source == "local", !password.isEmpty {
            let u = draft.domain.isEmpty ? draft.username : "\(draft.domain)\\\(draft.username)"
            alert(L("Utente: \(u.isEmpty ? "-" : u)\npassword disponibile (\(password.count) caratteri)", "Username: \(u.isEmpty ? "-" : u)\npassword available (\(password.count) characters)"))
            return
        }
        testing = true
        let f = fields()
        Task.detached {
            let r = Core.action("cred.test", f)
            await MainActor.run {
                testing = false
                switch r {
                case .success(let v):
                    let u = (v["user"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "-"
                    let n = (v["password_len"] as? NSNumber)?.intValue ?? 0
                    alert(L("Utente: \(u)\n", "Username: \(u)\n") + (n > 0 ? L("password disponibile (\(n) caratteri)", "password available (\(n) characters)") : L("nessuna password", "no password")))
                case .failure(let e): alert(e.localizedDescription, warning: true)
                }
            }
        }
    }

    private func alert(_ text: String, warning: Bool = false) {
        let a = NSAlert()
        a.messageText = L("Verifica credenziali", "Test credentials")
        a.informativeText = text
        a.alertStyle = warning ? .warning : .informational
        a.runModal()
    }

    private func save() {
        var f = fields()
        if draft.source == "local", !password.isEmpty { f["password"] = password }
        guard model.report(Core.action("cred.save", f)) != nil else { return }
        password = ""
        model.reload()
        model.notify(L("Profilo «\(draft.name)» salvato.", "Profile \"\(draft.name)\" saved."))
        if inSheet { dismiss() }
    }
}

// MARK: - impostazioni

struct SettingsView: View {
    @EnvironmentObject var model: AppModel

    var body: some View {
        TabView {
            GeneralSettings().tabItem { Label(L("Generale", "General"), systemImage: "gearshape") }
            TerminalSettings().tabItem { Label(L("Terminale", "Terminal"), systemImage: "terminal") }
            CommandsSettings().tabItem { Label(L("Comandi", "Commands"), systemImage: "command") }
            RulesSettings().tabItem { Label(L("Regole", "Rules"), systemImage: "wand.and.stars") }
            VcenterSettings().tabItem { Label("vCenter", systemImage: "server.rack") }
        }
        .environmentObject(model)
        .frame(width: 760, height: 600)
    }
}

struct GeneralSettings: View {
    @EnvironmentObject var model: AppModel
    @State private var reopen = false
    @State private var retry = true
    @State private var notify = true
    @State private var dropPaste = true
    @State private var serverCheck = true
    @State private var loginItem = SMAppService.mainApp.status == .enabled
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
                Toggle(L("All'avvio riapri le sessioni lasciate aperte", "On launch, reopen the sessions left open"), isOn: $reopen)
                    .onChange(of: reopen) { _, v in model.report(Core.action("settings.set", ["reopen_last": v])) }
                Toggle(L("Avvia Omnix all'accesso al Mac", "Start Omnix when you log in"), isOn: $loginItem)
                    .onChange(of: loginItem) { _, v in
                        do {
                            if v { try SMAppService.mainApp.register() } else { try SMAppService.mainApp.unregister() }
                        } catch {
                            model.errorText = error.localizedDescription
                            loginItem = SMAppService.mainApp.status == .enabled
                        }
                    }
            }
            Section(L("Notifiche", "Notifications")) {
                Toggle(L("Avvisa quando finisce un comando lungo (almeno 10 secondi) o suona il campanello in una sessione che non stai guardando", "Notify when a long command (10 seconds or more) finishes or the bell rings in a session you are not looking at"), isOn: $notify)
                    .onChange(of: notify) { _, v in model.report(Core.action("settings.set", ["notify_off": !v])) }
            }
            Section(L("Sessioni RDP", "RDP sessions")) {
                Toggle(L("Riconnetti automaticamente le sessioni cadute (ogni 15 secondi, fino a 15 minuti)", "Automatically reconnect dropped sessions (every 15 seconds, up to 15 minutes)"), isOn: $retry)
                    .onChange(of: retry) { _, v in model.report(Core.action("settings.set", ["rdp_no_retry": !v])) }
                Toggle(L("Incolla subito i file trascinati sulla sessione (altrimenti solo negli appunti)", "Paste files dropped on the session right away (otherwise clipboard only)"), isOn: $dropPaste)
                    .onChange(of: dropPaste) { _, v in model.report(Core.action("settings.set", ["rdp_drop_manual": !v])) }
                Toggle(L("Avvisa se l'identità del server non è verificabile (certificato autofirmato)", "Warn if the server identity cannot be verified (self-signed certificate)"), isOn: $serverCheck)
                    .onChange(of: serverCheck) { _, v in model.report(Core.action("settings.set", ["rdp_no_server_check": !v])) }
                Text(L("Un certificato diverso da quello già accettato si segnala sempre.", "A certificate different from the one already accepted is always reported."))
                    .font(.caption).foregroundStyle(.secondary)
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
        .onAppear(perform: reload)
    }

    private func reload() {
        guard let s = model.report(Core.action("settings.get")) else { return }
        lang = s["lang"] as? String ?? ""
        reopen = s["reopen_last"] as? Bool ?? false
        retry = !(s["rdp_no_retry"] as? Bool ?? false)
        notify = !(s["notify_off"] as? Bool ?? false)
        dropPaste = !(s["rdp_drop_manual"] as? Bool ?? false)
        serverCheck = !(s["rdp_no_server_check"] as? Bool ?? false)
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

// MARK: - comandi personalizzati

/// Elenco dei comandi del menu Comandi (condiviso con Windows; quelli solo Windows restano
/// nel file ma qui non compaiono).
struct CommandsSettings: View {
    @EnvironmentObject var model: AppModel
    @State private var list: [CommandDef] = []
    @State private var selected: CommandDef.ID?
    @State private var help = ""
    @State private var missing = 0
    @State private var dirty = false

    var body: some View {
        HSplitView {
            VStack(spacing: 0) {
                List(selection: $selected) {
                    ForEach(list) { c in
                        VStack(alignment: .leading, spacing: 2) {
                            Text(c.name.isEmpty ? L("(senza nome)", "(unnamed)") : c.name)
                            Text(c.template.split(separator: "\n").first.map(String.init) ?? "").font(.caption.monospaced()).foregroundStyle(.secondary).lineLimit(1)
                        }
                        .tag(c.id)
                        .contextMenu {
                            Button(L("Duplica", "Duplicate"), systemImage: "plus.square.on.square") { duplicate(c.id) }
                            Button(L("Elimina", "Delete"), systemImage: "trash", role: .destructive) { selected = c.id; remove() }
                        }
                    }
                    .onMove { list.move(fromOffsets: $0, toOffset: $1); dirty = true }
                }
                .onDeleteCommand { remove() }
                Divider()
                HStack(spacing: 6) {
                    Button { add() } label: { Label(L("Nuovo", "New"), systemImage: "plus") }
                        .help(L("Nuovo comando", "New command"))
                    Button { duplicate(selected) } label: { Label(L("Duplica", "Duplicate"), systemImage: "plus.square.on.square") }
                        .disabled(selected == nil)
                        .help(L("Duplica il comando selezionato", "Duplicate the selected command"))
                    Button { remove() } label: { Label(L("Elimina", "Delete"), systemImage: "trash") }
                        .disabled(selected == nil)
                        .help(L("Elimina il comando selezionato", "Delete the selected command"))
                    Spacer()
                    if missing > 0 {
                        Button(L("Ripristina predefiniti (\(missing))", "Restore defaults (\(missing))")) {
                            model.report(Core.action("cmd.restore"))
                            load()
                        }
                        .controlSize(.small)
                    }
                }
                .controlSize(.small).padding(6)
            }
            .frame(minWidth: 240, idealWidth: 260, maxWidth: 320)
            Group {
                if let i = list.firstIndex(where: { $0.id == selected }) {
                    Form {
                        TextField(L("Nome", "Name"), text: bind(i, \.name))
                        Picker(L("Dove", "Where"), selection: bind(i, \.kind)) {
                            ForEach(CommandDef.kinds, id: \.self) { Text(CommandDef.kindLabel($0)).tag($0) }
                        }
                        VStack(alignment: .leading, spacing: 4) {
                            Text(L("Comando", "Command")).font(.caption).foregroundStyle(.secondary)
                            TextEditor(text: bind(i, \.template)).font(.system(.body, design: .monospaced)).frame(minHeight: 70)
                            Text(help).font(.caption).foregroundStyle(.secondary)
                        }
                        LabeledContent(L("Connessioni", "Connections")) {
                            HStack {
                                ForEach(Proto.allCases) { p in
                                    Toggle(p.label, isOn: Binding {
                                        list[i].protocols.isEmpty || list[i].protocols.contains(p)
                                    } set: { on in
                                        var ps = list[i].protocols.isEmpty ? Proto.allCases : list[i].protocols
                                        if on { if !ps.contains(p) { ps.append(p) } } else { ps.removeAll { $0 == p } }
                                        list[i].protocols = ps.count == Proto.allCases.count ? [] : ps
                                        dirty = true
                                    })
                                    .toggleStyle(.checkbox)
                                }
                            }
                        }
                        Toggle(L("Chiedi conferma prima di eseguirlo", "Ask for confirmation before running it"), isOn: bind(i, \.confirm))
                    }
                    .formStyle(.grouped)
                } else {
                    ContentUnavailableView(L("Nessun comando selezionato", "No command selected"), systemImage: "terminal",
                                           description: Text(L("I comandi compaiono nel menu contestuale delle connessioni › Comandi.",
                                                               "Commands appear in the connections' context menu › Commands.")))
                }
            }
            .frame(minWidth: 360, maxWidth: .infinity, maxHeight: .infinity)
        }
        .safeAreaInset(edge: .bottom) {
            HStack {
                Spacer()
                Button(L("Annulla modifiche", "Discard changes")) { load() }.disabled(!dirty)
                Button(L("Salva", "Save")) { save() }.keyboardShortcut("s").disabled(!dirty)
            }
            .padding(10)
        }
        .onAppear(perform: load)
    }

    private func bind<T>(_ i: Int, _ kp: WritableKeyPath<CommandDef, T>) -> Binding<T> {
        Binding { list.indices.contains(i) ? list[i][keyPath: kp] : CommandDef(name: "", kind: "", template: "", protocols: [], confirm: false)[keyPath: kp] }
            set: { if list.indices.contains(i) { list[i][keyPath: kp] = $0; dirty = true } }
    }

    private func load() {
        guard let r = model.report(Core.action("cmd.list")) else { return }
        let all = (try? JSONDecoder().decode([CommandDef].self, from: JSONSerialization.data(withJSONObject: r["commands"] ?? []))) ?? []
        list = all.filter { $0.portable ?? true }
        help = r["help"] as? String ?? ""
        missing = r["missing_defaults"] as? Int ?? 0
        dirty = false
    }

    private func add() {
        let c = CommandDef(name: L("Nuovo comando", "New command"), kind: "remote_output", template: "uptime", protocols: [.ssh], confirm: false)
        list.append(c)
        selected = c.id
        dirty = true
    }

    /// Copia del comando subito sotto l'originale, con " (copia)" nel nome.
    private func duplicate(_ id: CommandDef.ID?) {
        guard let i = list.firstIndex(where: { $0.id == id }) else { return }
        var c = CommandDef(name: list[i].name + L(" (copia)", " (copy)"), kind: list[i].kind, template: list[i].template,
                           protocols: list[i].protocols, confirm: list[i].confirm)
        c.portable = list[i].portable
        list.insert(c, at: i + 1)
        selected = c.id
        dirty = true
    }

    private func remove() {
        list.removeAll { $0.id == selected }
        selected = nil
        dirty = true
    }

    private func save() {
        let enc = list.map { c -> [String: Any] in
            ["name": c.name, "kind": c.kind, "template": c.template, "protocols": c.protocols.map(\.rawValue), "confirm": c.confirm]
        }
        guard model.report(Core.action("cmd.save", ["commands": enc])) != nil else { return }
        load()
    }
}

// MARK: - scelta di un elemento 1Password

struct OpItem: Codable, Identifiable, Hashable {
    var vault: String
    var id: String
    var title: String
    var vault_name: String
    var username: String
    var reference: String
    var label: String
    var key: String { vault + "/" + id }
}

struct OpVault: Codable, Hashable {
    var id: String
    var name: String
}

/// Come il selettore di Windows: vault (o tutti), ricerca per titolo, utente o vault, elenco.
/// Vault ed elementi vengono dalla cache (solo metadati); «Aggiorna» li rilegge da 1Password.
struct OnePasswordPicker: View {
    let current: String
    let onPick: (OpItem) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var vaults: [OpVault] = []
    @State private var vault = ""
    @State private var items: [OpItem] = []
    @State private var query = ""
    @State private var selected: String?
    @State private var busy = false
    @State private var error: String?

    private var shown: [OpItem] {
        let q = query.lowercased()
        return q.isEmpty ? items : items.filter { $0.title.lowercased().contains(q) || $0.username.lowercased().contains(q) || $0.vault_name.lowercased().contains(q) }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(L("Elemento 1Password", "1Password item")).font(.headline)
            HStack {
                Picker("Vault", selection: $vault) {
                    Label(L("Tutti i vault", "All vaults"), systemImage: "square.grid.2x2").tag("")
                    ForEach(vaults, id: \.id) { v in Label(v.name, systemImage: "lock").tag(v.id) }
                }
                .onChange(of: vault) { loadItems(refresh: false) }
                if busy { ProgressView().controlSize(.small) }
            }
            TextField(L("Cerca: titolo, utente o vault", "Search: title, user or vault"), text: $query)
                .textFieldStyle(.roundedBorder)
            if let e = error {
                ScrollView { Text(e).foregroundStyle(.red).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading) }
                    .frame(maxHeight: .infinity)
            } else {
                List(shown, selection: $selected) { i in
                    HStack {
                        GlyphView(glyph: .onePassword, size: 13)
                        Text(i.title).lineLimit(1)
                        Spacer()
                        Text(i.username).foregroundStyle(.secondary).lineLimit(1)
                        if vault.isEmpty { Text(i.vault_name).font(.caption).foregroundStyle(.tertiary).lineLimit(1) }
                    }
                    .tag(i.key)
                }
                .contextMenu(forSelectionType: String.self) { _ in } primaryAction: { _ in choose() }
            }
            HStack {
                Button(L("Aggiorna", "Refresh")) { loadVaults(refresh: true) }.disabled(busy)
                Spacer()
                Button(L("Annulla", "Cancel")) { dismiss() }.keyboardShortcut(.cancelAction)
                Button(L("Scegli", "Choose")) { choose() }.keyboardShortcut(.defaultAction).disabled(selected == nil)
            }
        }
        .padding()
        .frame(width: 620, height: 520)
        .onAppear {
            // Si parte dal vault dell'elemento attuale (op://vault/elemento).
            let parts = current.replacingOccurrences(of: "op://", with: "").split(separator: "/").map(String.init)
            if parts.count >= 2 { vault = parts[0]; selected = parts[0] + "/" + parts[1] }
            loadVaults(refresh: false)
        }
    }

    private func choose() {
        guard let k = selected, let i = items.first(where: { $0.key == k }) else { return }
        onPick(i)
        dismiss()
    }

    private func loadVaults(refresh: Bool) {
        busy = true
        error = nil
        Task.detached {
            let r = Core.action("op.vaults", ["refresh": refresh])
            await MainActor.run {
                switch r {
                case .success(let v):
                    vaults = (try? JSONDecoder().decode([OpVault].self, from: JSONSerialization.data(withJSONObject: v["vaults"] ?? []))) ?? []
                    if !vault.isEmpty, !vaults.contains(where: { $0.id == vault }) { vault = "" }
                    loadItems(refresh: refresh)
                case .failure(let e):
                    busy = false
                    error = e.localizedDescription
                }
            }
        }
    }

    private func loadItems(refresh: Bool) {
        busy = true
        error = nil
        let v = vault
        Task.detached {
            let r = Core.action("op.items", ["vault": v, "refresh": refresh])
            await MainActor.run {
                busy = false
                guard v == vault else { return }
                switch r {
                case .success(let x):
                    items = (try? JSONDecoder().decode([OpItem].self, from: JSONSerialization.data(withJSONObject: x["items"] ?? []))) ?? []
                case .failure(let e): error = e.localizedDescription
                }
            }
        }
    }
}
