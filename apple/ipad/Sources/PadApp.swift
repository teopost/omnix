// Omnix per iPad: connessioni (le stesse del Mac e di Windows, stesso formato di file) e sessioni
// RDP / VNC integrate. La logica è nella libreria Rust omnix-ffi, come sul Mac.
import COmnix
import SwiftUI

@main
struct OmnixPadApp: App {
    @StateObject private var model = PadModel()

    var body: some Scene {
        WindowGroup {
            PadRoot().environmentObject(model)
        }
    }
}

@MainActor
final class PadModel: ObservableObject {
    @Published var library = Library(data_path: "")
    @Published var search = ""
    @Published var sessions: [PadSession] = []
    @Published var active: PadSession?
    @Published var errorText: String?

    init() {
        Core.setLanguage()
        reload()
    }

    func reload() {
        library = Core.load()
        if let e = library.error { errorText = e }
    }

    var connections: [Conn] { (library.connections ?? []).filter { $0.hidden != true } }
    var favorites: [Conn] { connections.filter(\.favorite).sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending } }

    /// Cartelle di primo livello e connessioni della radice.
    func folders(in parent: String) -> [String] {
        let all = Set((library.folders ?? []).map { normGroup($0.path) } + connections.map { normGroup($0.group) })
        var out = Set<String>()
        for p in all where !p.isEmpty {
            let rest = parent.isEmpty ? p : (p.hasPrefix(parent + "/") ? String(p.dropFirst(parent.count + 1)) : "")
            if let first = rest.split(separator: "/").first { out.insert(parent.isEmpty ? String(first) : parent + "/" + first) }
        }
        return out.sorted { $0.localizedStandardCompare($1) == .orderedAscending }
    }

    func conns(in folder: String) -> [Conn] {
        connections.filter { normGroup($0.group) == folder }.sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
    }

    var results: [Conn] {
        let words = search.lowercased().split(separator: " ")
        return connections.filter { c in
            c.hidden_search != true && words.allSatisfy { "\(c.name) \(c.host) \(c.username) \(c.group) \(c.description)".lowercased().contains($0) }
        }
    }

    func open(_ c: Conn) {
        switch c.protocol {
        case .rdp, .vnc:
            if let s = sessions.first(where: { $0.connID == c.id && $0.phase != .closed("") }) { active = s; return }
            let s = PadSession(conn: c)
            sessions.append(s)
            active = s
        case .ssh, .local:
            errorText = L("Le sessioni SSH sull'iPad non ci sono ancora: servono un client SSH integrato (l'iPad non può avviare ssh) e il terminale. Sono il prossimo passo.",
                          "SSH sessions on iPad are not available yet: they need a built-in SSH client (iPad cannot run ssh) and the terminal. They are the next step.")
        }
    }

    func close(_ s: PadSession) {
        s.disconnect()
        sessions.removeAll { $0 === s }
        if active === s { active = nil }
    }
}

struct PadRoot: View {
    @EnvironmentObject var model: PadModel
    @State private var selection: UInt64?

    var body: some View {
        NavigationSplitView {
            List(selection: $selection) {
                if !model.search.isEmpty {
                    Section(L("Risultati", "Results")) {
                        ForEach(model.results) { ConnLine(conn: $0).tag($0.id) }
                    }
                } else {
                    if !model.sessions.isEmpty {
                        Section(L("Sessioni aperte", "Open sessions")) {
                            ForEach(model.sessions) { s in
                                Button { model.active = s } label: {
                                    Label(s.title, systemImage: "circle.fill").foregroundStyle(.green)
                                }
                            }
                        }
                    }
                    if !model.favorites.isEmpty {
                        Section(L("Preferiti", "Favorites")) {
                            ForEach(model.favorites) { ConnLine(conn: $0).tag($0.id) }
                        }
                    }
                    Section(L("Connessioni", "Connections")) {
                        FolderTree(parent: "")
                    }
                }
            }
            .navigationTitle("Omnix")
            .searchable(text: $model.search, prompt: L("Cerca", "Search"))
            .refreshable { model.reload() }
        } detail: {
            if let c = model.connections.first(where: { $0.id == selection }) {
                ConnDetail(conn: c)
            } else {
                ContentUnavailableView("Omnix", systemImage: "rectangle.connected.to.line.below",
                                       description: Text(L("Scegli una connessione.", "Choose a connection.")))
            }
        }
        .fullScreenCover(item: $model.active) { s in
            PadSessionView(session: s)
        }
        .alert(L("Omnix", "Omnix"), isPresented: Binding { model.errorText != nil } set: { if !$0 { model.errorText = nil } }) {
            Button("OK") {}
        } message: { Text(model.errorText ?? "") }
    }
}

struct FolderTree: View {
    @EnvironmentObject var model: PadModel
    let parent: String

    var body: some View {
        ForEach(model.folders(in: parent), id: \.self) { f in
            DisclosureGroup {
                FolderTree(parent: f)
            } label: {
                Label(String(f.split(separator: "/").last ?? ""), systemImage: "folder")
            }
        }
        ForEach(model.conns(in: parent)) { ConnLine(conn: $0).tag($0.id) }
    }
}

struct ConnLine: View {
    let conn: Conn

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: sfSymbol(forIcon: conn.icon) ?? conn.protocol.symbol)
                .foregroundStyle(.white)
                .frame(width: 26, height: 26)
                .background(RoundedRectangle(cornerRadius: 6).fill(Color(hexString: conn.color) ?? .accentColor))
            VStack(alignment: .leading) {
                Text(conn.name)
                Text(conn.address).font(.caption).foregroundStyle(.secondary)
            }
        }
    }
}

struct ConnDetail: View {
    @EnvironmentObject var model: PadModel
    let conn: Conn

    var body: some View {
        Form {
            Section {
                HStack(spacing: 14) {
                    Image(systemName: conn.protocol.symbol).font(.largeTitle).foregroundStyle(.tint)
                    VStack(alignment: .leading) {
                        Text(conn.name).font(.title2.bold())
                        Text("\(conn.protocol.label) · \(conn.address)").foregroundStyle(.secondary)
                    }
                    Spacer()
                    Button(L("Connetti", "Connect")) { model.open(conn) }.buttonStyle(.borderedProminent)
                }
            }
            Section {
                if !conn.group.isEmpty { LabeledContent(L("Cartella", "Folder"), value: conn.group.replacingOccurrences(of: "/", with: " › ")) }
                if !conn.username.isEmpty { LabeledContent(L("Utente", "User"), value: conn.domain.isEmpty ? conn.username : "\(conn.domain)\\\(conn.username)") }
                if !conn.credential.isEmpty { LabeledContent(L("Credenziale", "Credential"), value: conn.credential) }
                if !conn.description.isEmpty { LabeledContent(L("Descrizione", "Description"), value: conn.description) }
                if let vm = conn.vm {
                    LabeledContent("vCenter", value: "\(vm.vcenter) · \(vm.on ? L("accesa", "on") : L("spenta", "off"))")
                    if !vm.os.isEmpty { LabeledContent(L("Sistema", "OS"), value: vm.os) }
                }
            }
            if !conn.notes.isEmpty {
                Section(L("Note", "Notes")) { Text(conn.notes) }
            }
        }
        .navigationTitle(conn.name)
    }
}

extension Color {
    init?(hexString: String?) {
        guard let h = hexString?.trimmingCharacters(in: CharacterSet(charactersIn: "#")), h.count == 6, let v = UInt32(h, radix: 16) else { return nil }
        self.init(red: Double((v >> 16) & 0xFF) / 255, green: Double((v >> 8) & 0xFF) / 255, blue: Double(v & 0xFF) / 255)
    }
}
