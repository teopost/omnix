// Impostazioni dell'iPad: cartella dei dati (condivisa con Mac e Windows via iCloud Drive o
// altro), lingua, aspetto del terminale, chiavi SSH, gateway SSH e profili di credenziali.
import SwiftUI
import UniformTypeIdentifiers

struct PadSettings: View {
    @EnvironmentObject var model: PadModel
    @Environment(\.dismiss) private var dismiss
    @State private var dataPath = ""
    @State private var custom = false
    @State private var pickFolder = false
    @State private var chosen: URL?
    @State private var lang = "it"

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    LabeledContent(L("File dei dati", "Data file"), value: dataPath).font(.caption)
                    Button(L("Usa una cartella condivisa…", "Use a shared folder…")) { pickFolder = true }
                    if custom {
                        Button(L("Torna alla cartella dell'iPad", "Back to the iPad folder")) {
                            model.report(DataFolder.reset())
                            refresh()
                        }
                    }
                } header: { Text(L("Dati", "Data")) } footer: {
                    Text(L("Scegli la cartella di iCloud Drive (o di un altro servizio in File) dove il Mac o Windows tengono connections.json: le connessioni restano le stesse ovunque. Le password restano nel Portachiavi di ogni dispositivo.",
                           "Choose the iCloud Drive folder (or another service in Files) where the Mac or Windows keep connections.json: connections stay the same everywhere. Passwords stay in each device's Keychain."))
                }
                Section(L("Lingua", "Language")) {
                    Picker(L("Lingua", "Language"), selection: $lang) {
                        Text("Italiano").tag("it")
                        Text("English").tag("en")
                    }
                    .onChange(of: lang) {
                        model.report(Core.action("settings.set", ["lang": lang]))
                        model.reload()
                    }
                }
                Section(L("Connessioni SSH", "SSH connections")) {
                    NavigationLink { TermLookView() } label: { Label(L("Aspetto del terminale", "Terminal appearance"), systemImage: "paintpalette") }
                    NavigationLink { KeysView() } label: { Label(L("Chiavi SSH", "SSH keys"), systemImage: "key") }
                    NavigationLink { GatewaysView() } label: { Label(L("Gateway SSH", "SSH gateways"), systemImage: "arrow.triangle.branch") }
                }
                Section(L("Accesso", "Sign-in")) {
                    NavigationLink { CredentialsView() } label: { Label(L("Profili di credenziali", "Credential profiles"), systemImage: Glyph.key.menuSymbol) }
                }
            }
            .navigationTitle(L("Impostazioni", "Settings"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button(L("Fine", "Done")) { dismiss() } } }
            .fileImporter(isPresented: $pickFolder, allowedContentTypes: [.folder]) { r in
                if case .success(let u) = r {
                    if DataFolder.hasData(u) { chosen = u } else { model.report(DataFolder.choose(u, useExisting: false)); refresh() }
                }
            }
            .confirmationDialog(L("Nella cartella c'è già un file connections.json", "The folder already has a connections.json file"),
                                isPresented: Binding { chosen != nil } set: { if !$0 { chosen = nil } }, titleVisibility: .visible) {
                Button(L("Usa le connessioni della cartella", "Use the folder's connections")) {
                    if let u = chosen { model.report(DataFolder.choose(u, useExisting: true)) }
                    refresh()
                }
                Button(L("Sostituiscile con quelle dell'iPad (copia di sicurezza)", "Replace them with the iPad's (backup copy)"), role: .destructive) {
                    if let u = chosen { model.report(DataFolder.choose(u, useExisting: false)) }
                    refresh()
                }
            }
        }
        .onAppear(perform: refresh)
    }

    private func refresh() {
        if case .success(let s) = Core.action("settings.get") {
            dataPath = s["data_path"] as? String ?? ""
            custom = s["custom_dir"] as? String != nil
            lang = s["lang"] as? String ?? (uiEnglish ? "en" : "it")
        }
        model.reload()
    }
}

// MARK: - aspetto del terminale

struct SchemeDef: Codable, Hashable, Identifiable {
    var name: String
    var label: String
    var fg: UInt32
    var bg: UInt32
    var cursor: UInt32
    var ansi: [UInt32]
    var id: String { name }
}

struct TermLookView: View {
    @EnvironmentObject var model: PadModel
    @State private var schemes: [SchemeDef] = []
    @State private var scheme = ""
    @State private var size = 13.0
    @State private var cursor = "block"
    @State private var loaded = false

    var body: some View {
        Form {
            Picker(L("Schema di colori", "Color scheme"), selection: $scheme) {
                ForEach(schemes) { Text($0.label).tag($0.name) }
            }
            if let s = schemes.first(where: { $0.name == scheme }) {
                VStack(alignment: .leading, spacing: 6) {
                    Text("utente@server:~$ ls").foregroundStyle(Color(rgb: s.fg))
                    HStack(spacing: 3) {
                        ForEach(0..<16, id: \.self) { i in RoundedRectangle(cornerRadius: 2).fill(Color(rgb: s.ansi[i])).frame(width: 16, height: 12) }
                    }
                }
                .font(.system(size: size, design: .monospaced))
                .padding(12).frame(maxWidth: .infinity, alignment: .leading)
                .background(Color(rgb: s.bg), in: RoundedRectangle(cornerRadius: 8))
            }
            Stepper(L("Dimensione: \(Int(size)) pt", "Size: \(Int(size)) pt"), value: $size, in: 8...32)
            Picker(L("Cursore", "Cursor"), selection: $cursor) {
                Text(L("Blocco", "Block")).tag("block")
                Text(L("Barra verticale", "Vertical bar")).tag("bar")
                Text(L("Sottolineato", "Underline")).tag("underline")
            }
            Text(L("Vale per le nuove sessioni. Le impostazioni sono condivise con il Mac e con Windows.", "Applies to new sessions. Settings are shared with the Mac and Windows."))
                .font(.caption).foregroundStyle(.secondary)
        }
        .navigationTitle(L("Aspetto del terminale", "Terminal appearance"))
        .onAppear {
            guard let r = model.report(Core.action("term.get")) else { return }
            schemes = (try? JSONDecoder().decode([SchemeDef].self, from: JSONSerialization.data(withJSONObject: r["schemes"] ?? []))) ?? []
            let st = r["style"] as? [String: Any] ?? [:]
            scheme = st["scheme"] as? String ?? schemes.first?.name ?? ""
            size = st["size"] as? Double ?? 13
            cursor = st["cursor"] as? String ?? "block"
            DispatchQueue.main.async { loaded = true }
        }
        .onChange(of: scheme) { save() }
        .onChange(of: size) { save() }
        .onChange(of: cursor) { save() }
    }

    private func save() {
        guard loaded else { return }
        model.report(Core.action("term.set", ["style": ["scheme": scheme, "size": size, "cursor": cursor]]))
    }
}

// MARK: - chiavi SSH

struct KeyItem: Identifiable, Hashable {
    var name: String
    var type: String
    var publicKey: String
    var encrypted: Bool
    var id: String { name }
}

struct KeysView: View {
    @EnvironmentObject var model: PadModel
    @State private var keys: [KeyItem] = []
    @State private var importing = false
    @State private var copied: String?

    var body: some View {
        List {
            Section {
                ForEach(keys) { k in
                    VStack(alignment: .leading, spacing: 4) {
                        HStack {
                            Text(k.name).font(.headline)
                            Spacer()
                            Text(k.encrypted ? L("con passphrase", "with passphrase") : k.type).font(.caption).foregroundStyle(.secondary)
                        }
                        if !k.publicKey.isEmpty {
                            Text(k.publicKey).font(.caption2.monospaced()).lineLimit(2).foregroundStyle(.secondary)
                            Button(copied == k.name ? L("Copiata", "Copied") : L("Copia la chiave pubblica", "Copy the public key")) {
                                UIPasteboard.general.string = k.publicKey
                                copied = k.name
                            }
                            .font(.caption).buttonStyle(.borderless)
                        }
                    }
                }
                .onDelete { idx in
                    for i in idx { model.report(Core.action("ssh.key.delete", ["name": keys[i].name])) }
                    load()
                }
            } footer: {
                Text(L("Le connessioni senza una chiave scelta provano tutte queste chiavi, poi la password. Una chiave con passphrase usa come passphrase la password della connessione. La chiave pubblica va aggiunta a ~/.ssh/authorized_keys sul server.",
                       "Connections without a chosen key try all these keys, then the password. A key with a passphrase uses the connection password as passphrase. The public key goes into ~/.ssh/authorized_keys on the server."))
            }
        }
        .navigationTitle(L("Chiavi SSH", "SSH keys"))
        .toolbar {
            Menu {
                Button { generate() } label: { Label(L("Crea una chiave ed25519", "Create an ed25519 key"), systemImage: "plus") }
                Button { importing = true } label: { Label(L("Importa da File…", "Import from Files…"), systemImage: "square.and.arrow.down") }
            } label: { Image(systemName: "plus") }
        }
        .fileImporter(isPresented: $importing, allowedContentTypes: [.item], allowsMultipleSelection: true) { r in
            guard case .success(let urls) = r else { return }
            for u in urls {
                let ok = u.startAccessingSecurityScopedResource()
                model.report(Core.action("ssh.key.import", ["path": u.path]))
                if ok { u.stopAccessingSecurityScopedResource() }
            }
            load()
        }
        .onAppear(perform: load)
    }

    private func generate() {
        var name = "id_ed25519"
        var n = 2
        while keys.contains(where: { $0.name == name }) { name = "id_ed25519_\(n)"; n += 1 }
        model.report(Core.action("ssh.key.generate", ["name": name, "comment": "omnix-ipad"]))
        load()
    }

    private func load() {
        guard let r = model.report(Core.action("ssh.keys")) else { return }
        keys = (r["keys"] as? [[String: Any]] ?? []).map {
            KeyItem(name: $0["name"] as? String ?? "", type: $0["type"] as? String ?? "", publicKey: $0["public"] as? String ?? "", encrypted: $0["encrypted"] as? Bool ?? false)
        }
    }
}

// MARK: - gateway SSH

struct GatewayItem: Codable, Identifiable, Hashable {
    var id: UInt64
    var name: String
    var host: String
    var port: Int
    var username: String
    var credential: UInt64
    var identity_file: String
    var via: UInt64
    var has_password: Bool
    var route: String
    var used_by: Int
}

struct GatewaysView: View {
    @EnvironmentObject var model: PadModel
    @State private var list: [GatewayItem] = []

    var body: some View {
        List {
            ForEach(list) { g in
                NavigationLink {
                    GatewayForm(gateway: g, all: list) { load() }
                } label: {
                    VStack(alignment: .leading) {
                        Text(g.name)
                        Text("\(g.route) · \(g.username.isEmpty ? "" : g.username + "@")\(g.host)").font(.caption).foregroundStyle(.secondary)
                    }
                }
            }
            .onDelete { idx in
                for i in idx { model.report(Core.action("gw.delete", ["id": list[i].id])) }
                load()
            }
        }
        .navigationTitle(L("Gateway SSH", "SSH gateways"))
        .toolbar {
            NavigationLink {
                GatewayForm(gateway: GatewayItem(id: 0, name: "", host: "", port: 0, username: "", credential: 0, identity_file: "", via: 0,
                                                 has_password: false, route: "", used_by: 0), all: list) { load() }
            } label: { Image(systemName: "plus") }
        }
        .overlay {
            if list.isEmpty {
                ContentUnavailableView(L("Nessun gateway", "No gateways"), systemImage: "arrow.triangle.branch",
                                       description: Text(L("Un gateway (jump host) è un server SSH da cui passare per raggiungere le connessioni che non si vedono direttamente.",
                                                           "A gateway (jump host) is an SSH server to go through to reach connections that cannot be reached directly.")))
            }
        }
        .onAppear(perform: load)
    }

    private func load() {
        list = (try? Core.action("gw.list", key: "gateways", as: [GatewayItem].self).get()) ?? []
        model.reload()
    }
}

struct GatewayForm: View {
    @EnvironmentObject var model: PadModel
    @Environment(\.dismiss) private var dismiss
    @State var gateway: GatewayItem
    let all: [GatewayItem]
    let saved: () -> Void
    @State private var port = ""
    @State private var password = ""
    @State private var keys: [String] = []

    var body: some View {
        Form {
            Section {
                TextField(L("Nome", "Name"), text: $gateway.name)
                TextField(L("Host", "Host"), text: $gateway.host).textInputAutocapitalization(.never).autocorrectionDisabled().keyboardType(.URL)
                TextField(L("Porta", "Port"), text: $port, prompt: Text("22")).keyboardType(.numberPad)
                TextField(L("Utente", "Username"), text: $gateway.username).textInputAutocapitalization(.never).autocorrectionDisabled()
                SecureField(gateway.has_password ? L("Password salvata (scrivi per cambiarla)", "Saved password (type to change it)") : L("Password (facoltativa)", "Password (optional)"), text: $password)
                Picker(L("Chiave privata", "Private key"), selection: $gateway.identity_file) {
                    Text(L("Automatica", "Automatic")).tag("")
                    ForEach(keys, id: \.self) { Text($0).tag($0) }
                    if !gateway.identity_file.isEmpty && !keys.contains(gateway.identity_file) { Text(gateway.identity_file).tag(gateway.identity_file) }
                }
                Picker(L("Passa da", "Go through"), selection: $gateway.via) {
                    Text(L("Nessuno (diretto)", "None (direct)")).tag(UInt64(0))
                    ForEach(all.filter { $0.id != gateway.id }) { Text($0.name).tag($0.id) }
                }
            }
        }
        .navigationTitle(gateway.id == 0 ? L("Nuovo gateway", "New gateway") : gateway.name)
        .toolbar {
            Button(L("Salva", "Save")) {
                var f: [String: Any] = ["id": gateway.id, "name": gateway.name, "host": gateway.host.trimmingCharacters(in: .whitespaces), "port": Int(port) ?? 0,
                                        "username": gateway.username, "identity_file": gateway.identity_file, "via": gateway.via]
                if !password.isEmpty { f["password"] = password }
                if model.report(Core.action("gw.save", f)) != nil { saved(); dismiss() }
            }
            .disabled(gateway.host.trimmingCharacters(in: .whitespaces).isEmpty)
        }
        .onAppear {
            port = gateway.port == 0 ? "" : String(gateway.port)
            if case .success(let r) = Core.action("ssh.keys") { keys = (r["keys"] as? [[String: Any]] ?? []).compactMap { $0["name"] as? String } }
        }
    }
}

// MARK: - profili di credenziali

struct CredItem: Codable, Identifiable, Hashable {
    var id: UInt64
    var name: String
    var folder: String
    var username: String
    var domain: String
    var summary: String
    var has_password: Bool
    var used_by: Int
}

struct CredentialsView: View {
    @EnvironmentObject var model: PadModel
    @State private var list: [CredItem] = []

    var body: some View {
        List {
            ForEach(list) { c in
                NavigationLink { CredForm(cred: c) { load() } } label: {
                    VStack(alignment: .leading) {
                        Text(c.folder.isEmpty ? c.name : "\(c.folder) › \(c.name)")
                        Text("\(c.summary) · " + L("usato da \(c.used_by)", "used by \(c.used_by)")).font(.caption).foregroundStyle(.secondary)
                    }
                }
            }
            .onDelete { idx in
                for i in idx { model.report(Core.action("cred.delete", ["id": list[i].id])) }
                load()
            }
        }
        .navigationTitle(L("Profili di credenziali", "Credential profiles"))
        .toolbar {
            NavigationLink {
                CredForm(cred: CredItem(id: 0, name: "", folder: "", username: "", domain: "", summary: "", has_password: false, used_by: 0)) { load() }
            } label: { Image(systemName: "plus") }
        }
        .onAppear(perform: load)
    }

    private func load() {
        list = (try? Core.action("cred.list", key: "credentials", as: [CredItem].self).get()) ?? []
        model.reload()
    }
}

struct CredForm: View {
    @EnvironmentObject var model: PadModel
    @Environment(\.dismiss) private var dismiss
    @State var cred: CredItem
    let saved: () -> Void
    @State private var password = ""

    var body: some View {
        Form {
            Section {
                TextField(L("Nome", "Name"), text: $cred.name)
                TextField(L("Cartella", "Folder"), text: $cred.folder, prompt: Text(L("facoltativa", "optional")))
            }
            Section {
                TextField(L("Utente", "Username"), text: $cred.username).textInputAutocapitalization(.never).autocorrectionDisabled()
                TextField(L("Dominio", "Domain"), text: $cred.domain).textInputAutocapitalization(.never).autocorrectionDisabled()
                SecureField(cred.has_password ? L("Password salvata (scrivi per cambiarla)", "Saved password (type to change it)") : L("Password", "Password"), text: $password)
            } footer: {
                Text(L("La password resta nel Portachiavi di questo iPad.", "The password stays in this iPad's Keychain."))
            }
        }
        .navigationTitle(cred.id == 0 ? L("Nuovo profilo", "New profile") : cred.name)
        .toolbar {
            Button(L("Salva", "Save")) {
                var f: [String: Any] = ["id": cred.id, "name": cred.name, "folder": cred.folder, "username": cred.username, "domain": cred.domain]
                if !password.isEmpty { f["password"] = password }
                if model.report(Core.action("cred.save", f)) != nil { saved(); dismiss() }
            }
            .disabled(cred.name.trimmingCharacters(in: .whitespaces).isEmpty)
        }
    }
}
