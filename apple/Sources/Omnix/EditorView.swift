import SwiftUI

/// Proprietà di una connessione (nuova o esistente). Salva solo i campi mostrati: gli altri
/// (regole, vCenter, impostazioni di Windows) restano com'erano.
struct EditorView: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.dismiss) private var dismiss
    @State var conn: Conn
    @State private var port = ""
    @State private var password = ""
    @State private var clearPassword = false

    var body: some View {
        VStack(spacing: 0) {
            Form {
                Section {
                    Picker(L("Protocollo", "Protocol"), selection: $conn.protocol) {
                        ForEach(Proto.allCases) { Text($0.label).tag($0) }
                    }
                    .disabled(conn.id != 0)
                    TextField(L("Nome", "Name"), text: $conn.name)
                    TextField(L("Cartella", "Folder"), text: $conn.group, prompt: Text("Clienti/ACME"))
                    TextField(L("Descrizione", "Description"), text: $conn.description)
                }
                if conn.protocol != .local {
                    Section(L("Collegamento", "Connection")) {
                        TextField("Host", text: $conn.host).disabled(conn.synced)
                        TextField(L("Porta", "Port"), text: $port, prompt: Text(String(conn.protocol.defaultPort)))
                        TextField(L("Utente", "User"), text: $conn.username)
                        if conn.protocol == .rdp {
                            TextField(L("Dominio", "Domain"), text: $conn.domain)
                        }
                        SecureField(conn.has_password ? L("Password (salvata: lascia vuoto per tenerla)", "Password (saved: leave empty to keep it)")
                                    : L("Password", "Password"), text: $password)
                        if conn.has_password {
                            Toggle(L("Togli la password salvata", "Remove the saved password"), isOn: $clearPassword)
                        }
                        if !conn.credential.isEmpty {
                            LabeledContent(L("Credenziale", "Credential"), value: conn.credential)
                        }
                    }
                }
                if conn.protocol == .ssh {
                    Section("SSH") {
                        TextField(L("Chiave privata", "Private key"), text: $conn.identity_file, prompt: Text("~/.ssh/id_ed25519"))
                        TextField(L("Argomenti ssh", "ssh arguments"), text: $conn.extra_args)
                        Picker(L("Sessione persistente", "Persistent session"), selection: $conn.persist) {
                            ForEach(Persist.allCases) { Text($0.label).tag($0) }
                        }
                    }
                }
                if conn.protocol == .local {
                    Section(L("Terminale locale", "Local terminal")) {
                        TextField(L("Cartella di partenza", "Start folder"), text: $conn.start_dir, prompt: Text("~"))
                    }
                }
                Section(L("Note", "Notes")) {
                    TextEditor(text: $conn.notes).frame(minHeight: 60)
                }
            }
            .formStyle(.grouped)
            HStack {
                Spacer()
                Button(L("Annulla", "Cancel")) { dismiss() }.keyboardShortcut(.cancelAction)
                Button(L("Salva", "Save")) { save() }.keyboardShortcut(.defaultAction)
                    .disabled(conn.protocol != .local && conn.host.trimmingCharacters(in: .whitespaces).isEmpty)
            }
            .padding()
        }
        .frame(width: 480, height: 600)
        .onAppear { port = conn.port == 0 ? "" : String(conn.port) }
    }

    private func save() {
        var f: [String: Any] = [
            "id": conn.id, "protocol": conn.protocol.rawValue, "name": conn.name, "group": conn.group,
            "description": conn.description, "notes": conn.notes,
        ]
        if conn.protocol != .local {
            if !conn.synced { f["host"] = conn.host.trimmingCharacters(in: .whitespaces) }
            f["port"] = Int(port) ?? 0
            f["username"] = conn.username
            f["domain"] = conn.domain
        }
        if conn.protocol == .ssh {
            f["identity_file"] = conn.identity_file
            f["extra_args"] = conn.extra_args
            f["persist"] = conn.persist.rawValue
        }
        if conn.protocol == .local { f["start_dir"] = conn.start_dir }
        switch Core.save(f) {
        case .success(let id):
            if !password.isEmpty { Core.setPassword(id, password) } else if clearPassword { Core.setPassword(id, nil) }
            model.reload()
            model.selection = "c:\(id)"
            dismiss()
        case .failure(let e):
            model.errorText = e.localizedDescription
        }
    }
}
