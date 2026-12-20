import SwiftUI
import UniformTypeIdentifiers

/// Campi modificabili di una connessione, letti dal file dati (conn.get). Si salvano solo
/// questi: gli altri (vCenter, aspetto del terminale, campi solo Windows) restano com'erano.
/// Elemento 1Password collegato a una connessione (omnix_core::onepass::OpLink).
struct OpLinkV: Codable, Hashable {
    var vault = ""
    var item = ""
    var title = ""
    var vault_name = ""
}

struct ConnEdit: Codable {
    var name = ""
    var group = ""
    var `protocol`: Proto = .ssh
    var host = ""
    var port = 0
    var username = ""
    var domain = ""
    var gateway = ""
    var description = ""
    var ssh_gateway: UInt64 = 0
    var mac = ""
    var admin = false
    var redirect_drives = false
    var redirect_clipboard = true
    var start_program = ""
    var start_dir = ""
    var vnc_fast = false
    var identity_file = ""
    var extra_args = ""
    var launcher = "ssh"
    var launch = ""
    var post_commands = ""
    var persist: Persist = .none
    var notes = ""
    var credential: UInt64 = 0
    var credential_manual = false
    /// Elemento 1Password collegato direttamente alla connessione (come su Windows).
    var op_link: OpLinkV?
    var color = ""
    var icon = ""
    var favorite = false
    var source = ""
    /// Aspetto del terminale solo per questa connessione (vuoto = impostazioni generali).
    var term = TermOverride()

    struct TermOverride: Codable {
        var scheme = ""
        var font = ""
        var size: Double = 0
    }

    init() {}

    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        func v<T: Decodable>(_ k: CodingKeys, _ def: T) -> T { (try? c.decodeIfPresent(T.self, forKey: k)) ?? def }
        name = v(.name, ""); group = v(.group, ""); `protocol` = v(.protocol, .ssh); host = v(.host, ""); port = v(.port, 0)
        username = v(.username, ""); domain = v(.domain, ""); gateway = v(.gateway, ""); description = v(.description, "")
        ssh_gateway = v(.ssh_gateway, 0); mac = v(.mac, ""); admin = v(.admin, false); redirect_drives = v(.redirect_drives, false)
        redirect_clipboard = v(.redirect_clipboard, true); start_program = v(.start_program, ""); start_dir = v(.start_dir, "")
        vnc_fast = v(.vnc_fast, false); identity_file = v(.identity_file, ""); extra_args = v(.extra_args, "")
        launcher = v(.launcher, "ssh"); launch = v(.launch, ""); post_commands = v(.post_commands, ""); persist = v(.persist, .none)
        notes = v(.notes, ""); credential = v(.credential, 0); credential_manual = v(.credential_manual, false)
        op_link = v(.op_link, nil)
        color = v(.color, ""); icon = v(.icon, ""); favorite = v(.favorite, false); source = v(.source, "")
        term = v(.term, TermOverride())
    }

    var synced: Bool { !source.isEmpty }

    /// Campi da salvare (merge in Rust: il resto non cambia).
    func patch() -> [String: Any] {
        var f: [String: Any] = [
            "protocol": `protocol`.rawValue, "name": name.trimmingCharacters(in: .whitespaces), "group": normGroup(group),
            "description": description, "notes": notes, "color": color, "icon": icon, "favorite": favorite,
            "port": port, "username": username.trimmingCharacters(in: .whitespaces), "domain": domain.trimmingCharacters(in: .whitespaces),
            "mac": mac.trimmingCharacters(in: .whitespaces), "credential": credential, "credential_manual": credential_manual,
            "start_dir": start_dir, "post_commands": post_commands,
            "op_link": op_link.map { ["vault": $0.vault, "item": $0.item, "title": $0.title, "vault_name": $0.vault_name] as [String: Any] } ?? NSNull(),
        ]
        if !synced { f["host"] = host.trimmingCharacters(in: .whitespaces) }
        switch `protocol` {
        case .rdp:
            f["gateway"] = gateway.trimmingCharacters(in: .whitespaces)
            f["admin"] = admin
            f["redirect_drives"] = redirect_drives
            f["redirect_clipboard"] = redirect_clipboard
            f["start_program"] = start_program
        case .ssh:
            f["identity_file"] = identity_file
            f["extra_args"] = extra_args
            f["persist"] = persist.rawValue
            f["launcher"] = launcher
            f["launch"] = launch
            f["ssh_gateway"] = ssh_gateway
        case .vnc:
            f["vnc_fast"] = vnc_fast
        case .local:
            break
        }
        if `protocol` == .ssh || `protocol` == .local {
            f["term"] = ["scheme": term.scheme, "font": term.font, "size": term.size]
        }
        return f
    }
}

/// Proprietà di una connessione (nuova o esistente).
struct EditorView: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.dismiss) private var dismiss
    let conn: Conn
    @State private var e = ConnEdit()
    @State private var meta = Meta()
    @State private var port = ""
    @State private var password = ""
    @State private var hasPassword = false
    @State private var clearPassword = false
    @State private var pickingOp = false
    @State private var loaded = false
    @State private var schemes: [SchemeDef] = []
    @State private var fonts: [String] = []

    /// Scelta della credenziale: auto (regole), own (utente e password propri), id del profilo.
    private var credChoice: Binding<String> {
        Binding {
            e.op_link != nil ? "op" : (!e.credential_manual ? "auto" : (e.credential == 0 ? "own" : String(e.credential)))
        } set: { v in
            if v != "op" { e.op_link = nil }
            switch v {
            case "auto": e.credential_manual = false
            case "own": e.credential_manual = true; e.credential = 0
            case "op":
                // Si sceglie subito l'elemento (come su Windows).
                if e.op_link == nil { pickingOp = true }
            default: e.credential_manual = true; e.credential = UInt64(v) ?? 0
            }
        }
    }

    private var ownCredentials: Bool { credChoice.wrappedValue == "own" || (credChoice.wrappedValue == "auto" && e.credential == 0) }

    var body: some View {
        VStack(spacing: 0) {
            Form {
                general
                if e.protocol != .local { access }
                switch e.protocol {
                case .rdp: rdp
                case .ssh: ssh
                case .vnc: vnc
                case .local: local
                }
                if e.protocol == .ssh || e.protocol == .local { appearance }
                Section(L("Note", "Notes")) {
                    TextEditor(text: $e.notes).frame(minHeight: 70).font(.body)
                }
            }
            .formStyle(.grouped)
            HStack {
                if e.synced {
                    Label(L("VM di vCenter: host e cartella li decide la sincronizzazione.", "vCenter VM: host and folder are set by the sync."),
                          systemImage: "arrow.triangle.2.circlepath").font(.caption).foregroundStyle(.secondary)
                }
                Spacer()
                Button(L("Annulla", "Cancel")) { dismiss() }.keyboardShortcut(.cancelAction)
                Button(L("Salva", "Save")) { save() }.keyboardShortcut(.defaultAction)
                    .disabled(e.name.trimmingCharacters(in: .whitespaces).isEmpty
                              || (e.protocol != .local && e.host.trimmingCharacters(in: .whitespaces).isEmpty))
            }
            .padding()
        }
        .frame(width: 540, height: 700)
        .onAppear(perform: load)
        .sheet(isPresented: $pickingOp) {
            OnePasswordPicker(current: e.op_link.map { "op://\($0.vault)/\($0.item)" } ?? "") { item in
                e.op_link = OpLinkV(vault: item.vault, item: item.id, title: item.title, vault_name: item.vault_name)
                e.credential = 0
                e.credential_manual = true
            }
        }
    }

    // MARK: sezioni

    private var general: some View {
        Section {
            Picker(L("Protocollo", "Protocol"), selection: $e.protocol) {
                ForEach(Proto.allCases) { Label($0.label, systemImage: $0.symbol).tag($0) }
            }
            .disabled(conn.id != 0)
            TextField(L("Nome", "Name"), text: $e.name)
            HStack {
                TextField(L("Cartella", "Folder"), text: $e.group, prompt: Text(L("(radice)", "(root)")))
                    .disabled(e.synced)
                Menu {
                    Button(L("(radice)", "(root)")) { e.group = "" }
                    Divider()
                    ForEach(model.folderPaths, id: \.self) { p in Button(p.replacingOccurrences(of: "/", with: " › ")) { e.group = p } }
                } label: { Image(systemName: "folder") }
                    .menuStyle(.borderlessButton).fixedSize().disabled(e.synced)
            }
            TextField(L("Descrizione", "Description"), text: $e.description)
            Picker(L("Colore", "Color"), selection: $e.color) {
                Text(L("Come la cartella", "Same as folder")).tag("")
                ForEach(meta.colors, id: \.key) { c in
                    Label { Text(c.name) } icon: { Image(systemName: "circle.fill").foregroundStyle(SwiftUI.Color(hex: c.hex) ?? .gray) }.tag(c.key)
                }
            }
            Picker(L("Icona", "Icon"), selection: $e.icon) {
                Label(L("Del protocollo", "Protocol's"), systemImage: e.protocol.symbol).tag("")
                ForEach(meta.icons, id: \.key) { i in Label(i.name, systemImage: sfSymbol(forIcon: i.key) ?? "questionmark").tag(i.key) }
            }
            Toggle(L("Nei Preferiti", "In Favorites"), isOn: $e.favorite)
        }
    }

    private var access: some View {
        Section(L("Collegamento", "Connection")) {
            TextField("Host", text: $e.host).disabled(e.synced)
            TextField(L("Porta", "Port"), text: $port, prompt: Text(String(e.protocol.defaultPort)))
            Picker(L("Credenziale", "Credential"), selection: credChoice) {
                Text(L("Automatica (regole, 1Password)", "Automatic (rules, 1Password)")).tag("auto")
                Text(L("Utente e password propri", "Own username and password")).tag("own")
                Text(L("Elemento 1Password", "1Password item")).tag("op")
                if !meta.credentials.isEmpty { Divider() }
                ForEach(meta.credentials, id: \.id) { c in
                    Text(c.folder.map { $0.isEmpty ? c.name : "\($0) › \(c.name)" } ?? c.name).tag(String(c.id))
                }
            }
            if credChoice.wrappedValue == "op" {
                LabeledContent("1Password") {
                    HStack {
                        Text(e.op_link.map { $0.vault_name.isEmpty ? $0.title : "\($0.vault_name) › \($0.title)" } ?? L("nessun elemento", "no item"))
                            .foregroundStyle(e.op_link == nil ? .secondary : .primary).lineLimit(1)
                        Button(L("Scegli…", "Choose…")) { pickingOp = true }
                    }
                }
            }
            if !conn.credential.isEmpty && credChoice.wrappedValue == "auto" {
                LabeledContent(L("In uso", "In use"), value: conn.credential)
            }
            if ownCredentials {
                TextField(L("Utente", "User"), text: $e.username)
                if e.protocol == .rdp {
                    TextField(L("Dominio", "Domain"), text: $e.domain)
                }
                SecureField(hasPassword ? L("Password (salvata: lascia vuoto per tenerla)", "Password (saved: leave empty to keep it)")
                            : L("Password", "Password"), text: $password)
                if hasPassword {
                    Toggle(L("Togli la password salvata", "Remove the saved password"), isOn: $clearPassword)
                }
            }
            TextField(L("Indirizzo MAC (Wake-on-LAN)", "MAC address (Wake-on-LAN)"), text: $e.mac, prompt: Text("00:11:22:AA:BB:CC"))
        }
    }

    private var rdp: some View {
        Section("RDP") {
            TextField("Remote Desktop Gateway", text: $e.gateway, prompt: Text(L("nessuno", "none")))
            Toggle(L("Sessione amministrativa (console)", "Administrative session (console)"), isOn: $e.admin)
            Toggle(L("Appunti condivisi", "Shared clipboard"), isOn: $e.redirect_clipboard)
            Toggle(L("Dischi locali", "Local drives"), isOn: $e.redirect_drives)
            TextField(L("Programma all'avvio", "Start program"), text: $e.start_program, prompt: Text("mmc.exe dsa.msc"))
            if !e.start_program.isEmpty {
                TextField(L("Cartella del programma", "Program folder"), text: $e.start_dir)
            }
        }
    }

    private var ssh: some View {
        Section("SSH") {
            HStack {
                TextField(L("Chiave privata", "Private key"), text: $e.identity_file, prompt: Text(L("chiavi predefinite / ssh-agent", "default keys / ssh-agent")))
                Button(L("Scegli…", "Choose…")) { pickKey() }
            }
            TextField(L("Argomenti ssh", "ssh arguments"), text: $e.extra_args, prompt: Text("-o ForwardAgent=yes"))
            Picker(L("Sessione persistente", "Persistent session"), selection: $e.persist) {
                ForEach(Persist.allCases) { Text($0.label).tag($0) }
            }
            Picker(L("Apri con", "Open with"), selection: $e.launcher) {
                Text("OpenSSH (ssh)").tag("ssh")
                Text(L("herdr remoto (herdr --remote)", "Remote herdr (herdr --remote)")).tag("herdr")
                Text(L("Comando personalizzato", "Custom command")).tag("custom")
            }
            if e.launcher != "ssh" {
                TextField(e.launcher == "herdr" ? L("Sessione herdr", "herdr session") : L("Comando", "Command"), text: $e.launch,
                          prompt: Text(e.launcher == "herdr" ? L("facoltativa", "optional") : "{ssh} {sshargs} {target}"))
            }
            Picker(L("Gateway SSH", "SSH gateway"), selection: $e.ssh_gateway) {
                Text(L("Nessuno (collegamento diretto)", "None (direct connection)")).tag(UInt64(0))
                ForEach(meta.gateways, id: \.id) { g in Text(g.name).tag(g.id) }
            }
            VStack(alignment: .leading) {
                Text(L("Comandi iniziali (uno per riga)", "Startup commands (one per line)")).font(.caption).foregroundStyle(.secondary)
                TextEditor(text: $e.post_commands).font(.system(.body, design: .monospaced)).frame(minHeight: 50)
            }
        }
    }

    private var vnc: some View {
        Section("VNC") {
            Toggle(L("Colori ridotti (più veloce)", "Reduced colors (faster)"), isOn: $e.vnc_fast)
        }
    }

    private var local: some View {
        Section(L("Terminale locale", "Local terminal")) {
            TextField(L("Cartella di partenza", "Start folder"), text: $e.start_dir, prompt: Text("~"))
            VStack(alignment: .leading) {
                Text(L("Comandi iniziali (uno per riga)", "Startup commands (one per line)")).font(.caption).foregroundStyle(.secondary)
                TextEditor(text: $e.post_commands).font(.system(.body, design: .monospaced)).frame(minHeight: 50)
            }
        }
    }

    private var appearance: some View {
        Section(L("Aspetto", "Appearance")) {
            Picker(L("Schema di colori", "Color scheme"), selection: $e.term.scheme) {
                Text(L("Come nelle impostazioni", "As in settings")).tag("")
                ForEach(schemes) { Text($0.label).tag($0.name) }
            }
            Picker(L("Font", "Font"), selection: $e.term.font) {
                Text(L("Come nelle impostazioni", "As in settings")).tag("")
                ForEach(fonts, id: \.self) { Text($0).tag($0) }
            }
            Picker(L("Dimensione", "Size"), selection: $e.term.size) {
                Text(L("Come nelle impostazioni", "As in settings")).tag(0.0)
                ForEach([9.0, 10, 11, 12, 13, 14, 15, 16, 18, 20, 24, 28], id: \.self) { Text("\(Int($0)) pt").tag($0) }
            }
            if !e.term.scheme.isEmpty {
                SchemePreview(scheme: schemes.first { $0.name == e.term.scheme }, font: e.term.font, size: e.term.size > 0 ? e.term.size : 13)
            }
        }
    }

    // MARK: azioni

    private func load() {
        guard !loaded else { return }
        loaded = true
        meta = Meta.load()
        if case .success(let t) = Core.action("term.get"), let d = try? JSONSerialization.data(withJSONObject: t["schemes"] ?? []) {
            schemes = (try? JSONDecoder().decode([SchemeDef].self, from: d)) ?? []
        }
        fonts = monospaceFonts()
        if conn.id != 0, let obj = model.report(Core.action("conn.get", ["id": conn.id])),
           let raw = obj["connection"], let d = try? JSONSerialization.data(withJSONObject: raw),
           let c = try? JSONDecoder().decode(ConnEdit.self, from: d) {
            e = c
            hasPassword = obj["has_password"] as? Bool ?? false
        } else {
            e.protocol = conn.protocol
            e.group = conn.group
        }
        port = e.port == 0 ? "" : String(e.port)
    }

    private func pickKey() {
        let p = NSOpenPanel()
        p.showsHiddenFiles = true
        p.directoryURL = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(".ssh")
        if p.runModal() == .OK, let u = p.url {
            let home = FileManager.default.homeDirectoryForCurrentUser.path
            e.identity_file = u.path.hasPrefix(home) ? "~" + u.path.dropFirst(home.count) : u.path
        }
    }

    private func save() {
        e.port = Int(port) ?? 0
        var f = e.patch()
        f["id"] = conn.id
        switch Core.save(f) {
        case .success(let id):
            if ownCredentials {
                if !password.isEmpty { Core.setPassword(id, password) } else if clearPassword { Core.setPassword(id, nil) }
            }
            model.reload()
            model.selection = ["c:\(id)"]
            dismiss()
        case .failure(let err):
            model.errorText = err.localizedDescription
        }
    }
}
