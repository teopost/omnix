// Sessioni aperte sull'iPad (SSH, RDP, VNC): stato comune, schede e domande (accesso,
// certificato o chiave dell'host).
import COmnix
import SwiftUI

@MainActor
class PadTab: ObservableObject, Identifiable {
    enum Phase: Equatable {
        case connecting(String)
        case connected
        case closed(String)
    }

    struct Ask: Identifiable {
        enum Kind { case login, password, cert }
        let id = UUID()
        var kind: Kind
        var wrong = false
        var detail = ""
        /// Certificato RDP o chiave dell'host SSH (JSON della libreria).
        var info: [String: Any] = [:]
        /// Password di un gateway SSH (id e nome), non della destinazione.
        var hop: String?
        var hopName: String?
    }

    let id = UUID()
    let connID: UInt64
    let title: String
    let proto: Proto
    @Published var phase: Phase = .connecting("")
    @Published var ask: Ask?

    init(conn: Conn) {
        connID = conn.id
        title = conn.name
        proto = conn.protocol
    }

    var isClosed: Bool { if case .closed = phase { true } else { false } }

    func connect(user: String? = nil, password: String? = nil, save: Bool = false) {}
    func disconnect() {}
    func answerCert(accept: Bool, remember: Bool) {}

    /// Risposta alla richiesta di accesso.
    func answerLogin(_ a: Ask, user: String?, password: String, save: Bool) {
        ask = nil
        connect(user: user, password: password, save: save)
    }

    func cancelAsk() {
        if ask?.kind == .cert {
            answerCert(accept: false, remember: false)
        } else {
            ask = nil
            phase = .closed(L("Accesso annullato.", "Sign-in cancelled."))
        }
    }
}

/// Schermo intero con le sessioni: barra delle schede in alto, la sessione attiva sotto.
struct SessionsView: View {
    @EnvironmentObject var model: PadModel

    var body: some View {
        VStack(spacing: 0) {
            TabBar()
            ZStack {
                Color.black.ignoresSafeArea()
                // Tutte le sessioni restano vive: si mostra solo quella attiva.
                ForEach(model.tabs) { t in
                    SessionContent(tab: t)
                        .opacity(model.active === t ? 1 : 0)
                        .allowsHitTesting(model.active === t)
                }
            }
        }
        .background(Color.black)
    }
}

struct TabBar: View {
    @EnvironmentObject var model: PadModel

    var body: some View {
        HStack(spacing: 8) {
            Button { model.showSessions = false } label: { Image(systemName: "sidebar.left") }
                .accessibilityLabel(L("Connessioni", "Connections"))
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 6) {
                    ForEach(model.tabs) { t in TabChip(tab: t) }
                }
            }
            if let t = model.active { ActiveActions(tab: t) }
        }
        .font(.body)
        .tint(.white)
        .padding(.horizontal, 12).padding(.vertical, 8)
        .background(Color(white: 0.12))
    }
}

struct TabChip: View {
    @EnvironmentObject var model: PadModel
    @ObservedObject var tab: PadTab

    var body: some View {
        let active = model.active === tab
        HStack(spacing: 6) {
            Circle().fill(tab.phase == .connected ? Color.green : (tab.isClosed ? .gray : .orange)).frame(width: 7, height: 7)
            Image(systemName: tab.proto.symbol).font(.caption)
            Text(tab.title).lineLimit(1)
            Button { model.close(tab) } label: { Image(systemName: "xmark").font(.caption2.bold()) }
        }
        .foregroundStyle(.white)
        .padding(.horizontal, 10).padding(.vertical, 5)
        .background(RoundedRectangle(cornerRadius: 8).fill(active ? tab.proto.tint.opacity(0.8) : Color.white.opacity(0.1)))
        .onTapGesture { model.active = tab }
    }
}

/// Azioni della sessione attiva.
struct ActiveActions: View {
    @ObservedObject var tab: PadTab

    var body: some View {
        HStack(spacing: 14) {
            if let r = tab as? PadSession {
                Button { r.keyboard.toggle() } label: { Image(systemName: "keyboard") }
                if r.proto == .rdp {
                    Button { r.ctrlAltDel() } label: { Text("Ctrl+Alt+Canc").font(.caption) }
                }
                Button { r.pasteClipboard() } label: { Image(systemName: "doc.on.clipboard") }
                    .accessibilityLabel(L("Incolla gli appunti dell'iPad", "Paste the iPad clipboard"))
            }
            if let t = tab as? PadTermSession {
                Button { t.pasteClipboard() } label: { Image(systemName: "doc.on.clipboard") }
                Button { t.focus() } label: { Image(systemName: "keyboard") }
            }
            if tab.isClosed {
                Button { tab.connect() } label: { Image(systemName: "arrow.clockwise") }
            }
        }
    }
}

struct SessionContent: View {
    @ObservedObject var tab: PadTab

    var body: some View {
        ZStack {
            if let r = tab as? PadSession {
                RemoteContent(session: r)
            } else if let t = tab as? PadTermSession {
                TermContent(session: t)
            }
            switch tab.phase {
            case .connecting(let s):
                ProgressView(s.isEmpty ? L("Connessione…", "Connecting…") : s)
                    .tint(.white).foregroundStyle(.white).padding()
                    .background(.ultraThinMaterial, in: RoundedRectangle(cornerRadius: 12))
            case .closed(let s):
                VStack(spacing: 12) {
                    Text(s).multilineTextAlignment(.center)
                    Button(L("Riconnetti", "Reconnect")) { tab.connect() }.buttonStyle(.borderedProminent)
                }
                .padding().background(.regularMaterial, in: RoundedRectangle(cornerRadius: 12)).padding(40)
            case .connected:
                EmptyView()
            }
        }
        .sheet(item: $tab.ask) { a in AskSheet(tab: tab, ask: a) }
    }
}

/// Utente e password, oppure conferma del certificato (RDP) o della chiave dell'host (SSH).
struct AskSheet: View {
    @ObservedObject var tab: PadTab
    let ask: PadTab.Ask
    @State private var user = ""
    @State private var password = ""
    @State private var save = false

    var body: some View {
        NavigationStack {
            Form {
                switch ask.kind {
                case .cert:
                    let host = ask.info["host"] as? String ?? tab.title
                    let changed = ask.info["changed"] as? Bool ?? false
                    let ssh = tab.proto == .ssh
                    Section {
                        if changed {
                            Label(ssh ? L("La chiave dell'host «\(host)» è CAMBIATA rispetto a quella accettata in precedenza: può essere stato reinstallato, oppure qualcuno si sta mettendo in mezzo.",
                                          "The host key of \"\(host)\" has CHANGED since it was accepted: it may have been reinstalled, or someone may be intercepting the connection.")
                                      : L("Il certificato di «\(host)» è CAMBIATO rispetto a quello accettato in precedenza.",
                                          "The certificate of \"\(host)\" has CHANGED since it was accepted."),
                                  systemImage: "exclamationmark.triangle.fill").foregroundStyle(.red)
                        } else {
                            Text(ssh ? L("Prima connessione a «\(host)»: controlla che l'impronta della chiave sia quella del server.",
                                         "First connection to \"\(host)\": check that the key fingerprint is the server's.")
                                     : L("Il certificato di «\(host)» non è verificabile (normale se è autofirmato).",
                                         "The certificate of \"\(host)\" cannot be verified (normal if self-signed)."))
                        }
                        if let t = ask.info["type"] as? String, !t.isEmpty { LabeledContent(L("Tipo", "Type"), value: t) }
                        Text(ask.info["fingerprint"] as? String ?? "").font(.caption.monospaced()).textSelection(.enabled)
                    }
                    Section {
                        Button(L("Connetti e ricorda", "Connect and remember")) { tab.answerCert(accept: true, remember: true) }
                        Button(L("Connetti solo questa volta", "Connect this time only")) { tab.answerCert(accept: true, remember: false) }
                        Button(L("Annulla", "Cancel"), role: .cancel) { tab.answerCert(accept: false, remember: false) }
                    }
                case .login, .password:
                    if ask.wrong {
                        Section { Text(ask.detail.isEmpty || ask.hop != nil ? L("Accesso rifiutato.", "Access denied.") : ask.detail).foregroundStyle(.red) }
                    }
                    if let h = ask.hopName {
                        Section { Text(L("Password del gateway SSH «\(h)».", "Password of the SSH gateway \"\(h)\".")) }
                    }
                    Section {
                        if ask.kind == .login {
                            TextField(tab.proto == .rdp ? L("utente o DOMINIO\\utente", "user or DOMAIN\\user") : L("utente", "user"), text: $user)
                                .textInputAutocapitalization(.never).autocorrectionDisabled()
                        }
                        SecureField(L("password", "password"), text: $password)
                            .onSubmit(send)
                        if ask.hop == nil {
                            Toggle(L("Salva nel Portachiavi", "Save in Keychain"), isOn: $save)
                        }
                    }
                    Section {
                        Button(L("Connetti", "Connect"), action: send)
                    }
                }
            }
            .navigationTitle(ask.kind == .cert ? (tab.proto == .ssh ? L("Chiave dell'host", "Host key") : L("Certificato del server", "Server certificate"))
                             : (ask.wrong ? L("Credenziali rifiutate", "Credentials rejected") : L("Accesso a \(tab.title)", "Sign in to \(tab.title)")))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(L("Annulla", "Cancel")) { tab.cancelAsk() }
                }
            }
        }
        .interactiveDismissDisabled()
    }

    private func send() {
        let u = ask.kind == .login ? user.trimmingCharacters(in: .whitespaces) : nil
        tab.answerLogin(ask, user: u, password: password, save: save)
        password = ""
    }
}
