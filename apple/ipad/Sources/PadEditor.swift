// Proprietà di una connessione sull'iPad (nuova o esistente): si salvano solo i campi mostrati,
// il resto (vCenter, campi solo Windows) resta com'era.
import SwiftUI

struct PadEditor: View {
    @EnvironmentObject var model: PadModel
    @Environment(\.dismiss) private var dismiss
    let target: EditTarget

    @State private var proto: Proto = .ssh
    @State private var name = ""
    @State private var group = ""
    @State private var host = ""
    @State private var port = ""
    @State private var username = ""
    @State private var domain = ""
    @State private var description = ""
    @State private var notes = ""
    @State private var favorite = false
    @State private var color = ""
    @State private var icon = ""
    @State private var credential: UInt64 = 0
    @State private var credentialManual = false
    @State private var password = ""
    @State private var hasPassword = false
    @State private var clearPassword = false
    @State private var identity = ""
    @State private var persist: Persist = .none
    @State private var sshGateway: UInt64 = 0
    @State private var postCommands = ""
    @State private var rdGateway = ""
    @State private var admin = false
    @State private var redirectClipboard = true
    @State private var vncFast = false
    @State private var synced = false
    @State private var meta = Meta()
    @State private var keys: [String] = []
    @State private var loaded = false
    @State private var confirmDelete = false

    private var credChoice: Binding<String> {
        Binding {
            !credentialManual ? "auto" : (credential == 0 ? "own" : String(credential))
        } set: { v in
            switch v {
            case "auto": credentialManual = false
            case "own": credentialManual = true; credential = 0
            default: credentialManual = true; credential = UInt64(v) ?? 0
            }
        }
    }

    private var ownCredentials: Bool { credChoice.wrappedValue == "own" || (credChoice.wrappedValue == "auto" && credential == 0) }

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    if target.connID == 0 {
                        Picker(L("Tipo", "Type"), selection: $proto) {
                            ForEach([Proto.ssh, .rdp, .vnc]) { Text($0.label).tag($0) }
                        }
                        .pickerStyle(.segmented)
                    }
                    TextField(L("Nome", "Name"), text: $name, prompt: Text(L("come l'host", "same as the host")))
                    Picker(L("Cartella", "Folder"), selection: $group) {
                        Text(L("(radice)", "(root)")).tag("")
                        ForEach(model.allFolders, id: \.self) { Text($0.replacingOccurrences(of: "/", with: " › ")).tag($0) }
                    }
                    Toggle(L("Preferita", "Favorite"), isOn: $favorite)
                }
                Section(L("Collegamento", "Connection")) {
                    TextField(L("Host", "Host"), text: $host, prompt: Text("server.example.com"))
                        .textInputAutocapitalization(.never).autocorrectionDisabled().keyboardType(.URL)
                        .disabled(synced)
                    TextField(L("Porta", "Port"), text: $port, prompt: Text(String(proto.defaultPort))).keyboardType(.numberPad)
                    if proto == .ssh {
                        Picker(L("Gateway SSH", "SSH gateway"), selection: $sshGateway) {
                            Text(L("Nessuno (collegamento diretto)", "None (direct connection)")).tag(UInt64(0))
                            ForEach(meta.gateways, id: \.id) { g in Text(g.name).tag(g.id) }
                        }
                    }
                }
                Section(L("Accesso", "Sign-in")) {
                    Picker(L("Credenziali", "Credentials"), selection: credChoice) {
                        Text(L("Automatiche (regole)", "Automatic (rules)")).tag("auto")
                        Text(L("Utente e password propri", "Own username and password")).tag("own")
                        ForEach(meta.credentials, id: \.id) { c in Text(c.folder.map { $0.isEmpty ? c.name : "\($0) › \(c.name)" } ?? c.name).tag(String(c.id)) }
                    }
                    if ownCredentials {
                        TextField(L("Utente", "Username"), text: $username).textInputAutocapitalization(.never).autocorrectionDisabled()
                        if proto == .rdp {
                            TextField(L("Dominio", "Domain"), text: $domain).textInputAutocapitalization(.never).autocorrectionDisabled()
                        }
                        SecureField(hasPassword ? L("Password salvata (scrivi per cambiarla)", "Saved password (type to change it)") : L("Password", "Password"), text: $password)
                        if hasPassword {
                            Toggle(L("Cancella la password salvata", "Remove the saved password"), isOn: $clearPassword)
                        }
                    }
                    if proto == .ssh {
                        Picker(L("Chiave privata", "Private key"), selection: $identity) {
                            Text(L("Automatica (tutte le chiavi dell'app)", "Automatic (all the app's keys)")).tag("")
                            ForEach(keys, id: \.self) { Text($0).tag($0) }
                            if !identity.isEmpty && !keys.contains(identity) { Text(identity).tag(identity) }
                        }
                    }
                }
                switch proto {
                case .ssh:
                    Section("SSH") {
                        Picker(L("Sessione persistente", "Persistent session"), selection: $persist) {
                            ForEach(Persist.allCases) { Text($0.label).tag($0) }
                        }
                        VStack(alignment: .leading) {
                            Text(L("Comandi iniziali (uno per riga)", "Startup commands (one per line)")).font(.caption).foregroundStyle(.secondary)
                            TextEditor(text: $postCommands).font(.system(.body, design: .monospaced)).frame(minHeight: 60)
                                .textInputAutocapitalization(.never).autocorrectionDisabled()
                        }
                    }
                case .rdp:
                    Section("RDP") {
                        TextField(L("Gateway Desktop remoto", "Remote Desktop gateway"), text: $rdGateway, prompt: Text(L("nessuno", "none")))
                            .textInputAutocapitalization(.never).autocorrectionDisabled()
                        Toggle(L("Sessione amministrativa (console)", "Administrative session (console)"), isOn: $admin)
                        Toggle(L("Appunti condivisi", "Shared clipboard"), isOn: $redirectClipboard)
                    }
                case .vnc:
                    Section("VNC") {
                        Toggle(L("Colori ridotti (più veloce)", "Reduced colors (faster)"), isOn: $vncFast)
                    }
                case .local:
                    EmptyView()
                }
                Section(L("Aspetto", "Appearance")) {
                    Picker(L("Colore", "Color"), selection: $color) {
                        Text(L("(automatico)", "(automatic)")).tag("")
                        ForEach(meta.colors, id: \.key) { c in
                            Label { Text(c.name) } icon: { Image(systemName: "circle.fill").foregroundStyle(Color(hexString: c.hex) ?? .gray) }.tag(c.key)
                        }
                    }
                    Picker(L("Icona", "Icon"), selection: $icon) {
                        Text(L("(automatica)", "(automatic)")).tag("")
                        ForEach(meta.icons, id: \.key) { c in Label(c.name, systemImage: sfSymbol(forIcon: c.key) ?? "questionmark").tag(c.key) }
                    }
                }
                Section(L("Descrizione e note", "Description and notes")) {
                    TextField(L("Descrizione", "Description"), text: $description)
                    TextEditor(text: $notes).frame(minHeight: 80)
                }
                if target.connID != 0 {
                    Section {
                        Button(L("Elimina connessione", "Delete connection"), role: .destructive) { confirmDelete = true }
                    }
                }
            }
            .navigationTitle(target.connID == 0 ? L("Nuova connessione", "New connection") : name)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button(L("Annulla", "Cancel")) { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    Button(L("Salva", "Save"), action: save).disabled(host.trimmingCharacters(in: .whitespaces).isEmpty)
                }
            }
            .confirmationDialog(L("Eliminare «\(name)»?", "Delete \"\(name)\"?"), isPresented: $confirmDelete, titleVisibility: .visible) {
                Button(L("Elimina", "Delete"), role: .destructive) {
                    if let c = model.connections.first(where: { $0.id == target.connID }) { model.delete(c) }
                    dismiss()
                }
            }
        }
        .onAppear(perform: load)
    }

    private func load() {
        guard !loaded else { return }
        loaded = true
        meta = Meta.load()
        if case .success(let r) = Core.action("ssh.keys") {
            keys = (r["keys"] as? [[String: Any]] ?? []).compactMap { $0["name"] as? String }
        }
        guard target.connID != 0 else {
            proto = target.proto
            group = target.folder
            return
        }
        guard let r = model.report(Core.action("conn.get", ["id": target.connID])), let c = r["connection"] as? [String: Any] else { return }
        hasPassword = r["has_password"] as? Bool ?? false
        func str(_ k: String) -> String { c[k] as? String ?? "" }
        func bool(_ k: String, _ d: Bool = false) -> Bool { c[k] as? Bool ?? d }
        proto = Proto(rawValue: str("protocol")) ?? .ssh
        name = str("name"); group = normGroup(str("group")); host = str("host")
        let p = c["port"] as? Int ?? 0
        port = p == 0 ? "" : String(p)
        username = str("username"); domain = str("domain"); description = str("description"); notes = str("notes")
        favorite = bool("favorite"); color = str("color"); icon = str("icon")
        credential = (c["credential"] as? NSNumber)?.uint64Value ?? 0
        credentialManual = bool("credential_manual")
        identity = str("identity_file")
        persist = Persist(rawValue: str("persist")) ?? .none
        sshGateway = (c["ssh_gateway"] as? NSNumber)?.uint64Value ?? 0
        postCommands = str("post_commands")
        rdGateway = str("gateway"); admin = bool("admin"); redirectClipboard = bool("redirect_clipboard", true)
        vncFast = bool("vnc_fast")
        synced = !str("source").isEmpty
    }

    private func save() {
        var f: [String: Any] = [
            "id": target.connID, "protocol": proto.rawValue, "name": name.trimmingCharacters(in: .whitespaces), "group": normGroup(group),
            "port": Int(port) ?? 0, "username": username.trimmingCharacters(in: .whitespaces), "domain": domain.trimmingCharacters(in: .whitespaces),
            "description": description, "notes": notes, "favorite": favorite, "color": color, "icon": icon,
            "credential": credential, "credential_manual": credentialManual,
        ]
        if !synced { f["host"] = host.trimmingCharacters(in: .whitespaces) }
        switch proto {
        case .ssh:
            f["identity_file"] = identity; f["persist"] = persist.rawValue; f["ssh_gateway"] = sshGateway; f["post_commands"] = postCommands
        case .rdp:
            f["gateway"] = rdGateway.trimmingCharacters(in: .whitespaces); f["admin"] = admin; f["redirect_clipboard"] = redirectClipboard
        case .vnc:
            f["vnc_fast"] = vncFast
        case .local: break
        }
        switch Core.save(f) {
        case .success(let id):
            if ownCredentials {
                if !password.isEmpty { Core.setPassword(id, password) } else if clearPassword { Core.setPassword(id, nil) }
            }
            model.reload()
            model.selection = id
            dismiss()
        case .failure(let e):
            model.errorText = e.localizedDescription
        }
    }
}
