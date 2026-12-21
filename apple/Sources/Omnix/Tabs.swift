// Schede come su Windows: notifiche (fine dei comandi lunghi, campanello) con pallino sulla
// scheda, colore della scheda, riordino trascinandole, scheda staccata in una finestra propria
// e Panoramica con le miniature delle sessioni aperte (⌘⇧O).
import AppKit
import SwiftTerm
import SwiftUI
import UserNotifications

// MARK: - notifiche

/// Riceve il clic sulle notifiche: porta in primo piano la scheda che l'ha mandata.
final class NoticeCenter: NSObject, UNUserNotificationCenterDelegate {
    static let shared = NoticeCenter()
    private var asked = false

    func post(title: String, body: String, tab: UUID) {
        let c = UNUserNotificationCenter.current()
        c.delegate = self
        let send = {
            let n = UNMutableNotificationContent()
            n.title = title
            n.body = body
            n.sound = .default
            n.userInfo = ["tab": tab.uuidString]
            c.add(UNNotificationRequest(identifier: UUID().uuidString, content: n, trigger: nil))
        }
        if asked { send(); return }
        c.requestAuthorization(options: [.alert, .sound]) { ok, _ in
            self.asked = true
            if ok { send() }
        }
    }

    func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse) async {
        guard let s = response.notification.request.content.userInfo["tab"] as? String, let id = UUID(uuidString: s) else { return }
        await MainActor.run {
            NSApp.activate(ignoringOtherApps: true)
            AppModel.shared?.show(tabID: id)
        }
    }

    // Anche con l'app in primo piano (la scheda che l'ha mandata non è quella che stai guardando).
    func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification) async -> UNNotificationPresentationOptions {
        [.banner, .sound]
    }
}

extension AppModel {
    /// La scheda è quella che stai guardando (finestra in primo piano, scheda attiva).
    func watching(_ t: SessionTab) -> Bool {
        guard NSApp.isActive, let w = t.hostView.window, w.isKeyWindow, !w.isMiniaturized else { return false }
        return t.detachedWindow != nil || activeTab == t.id
    }

    /// Notifica da una sessione (come su Windows): se non la stai guardando, notifica di macOS,
    /// icona del Dock che salta e pallino sulla scheda. Impostazioni › Notifiche per spegnerle.
    func notice(from t: SessionTab, _ text: String) {
        guard !watching(t), !RemoteTab.setting("notify_off") else { return }
        t.attention = true
        NoticeCenter.shared.post(title: t.title, body: text, tab: t.id)
        NSApp.requestUserAttention(.informationalRequest)
    }

    /// Mostra una scheda (anche staccata) e toglie il pallino.
    func show(tabID: UUID) {
        guard let t = tabs.first(where: { $0.id == tabID }) else { return }
        if let w = t.detachedWindow {
            w.makeKeyAndOrderFront(nil)
        } else {
            activeTab = t.id
            t.hostView.window?.makeKeyAndOrderFront(nil)
        }
        t.attention = false
        DispatchQueue.main.async { t.focus() }
    }

    // MARK: schede staccate

    /// Sposta la scheda in una finestra propria (chiudendola torna tra le schede).
    func detach(_ t: SessionTab) {
        guard t.detachedWindow == nil else { t.detachedWindow?.makeKeyAndOrderFront(nil); return }
        let w = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1100, height: 720),
                         styleMask: [.titled, .closable, .miniaturizable, .resizable], backing: .buffered, defer: false)
        w.isReleasedWhenClosed = false
        w.title = t.title
        w.tabbingMode = .disallowed
        let delegate = DetachedDelegate(tab: t, model: self)
        t.detachedDelegate = delegate
        w.delegate = delegate
        t.detachedWindow = w
        if activeTab == t.id { activeTab = tabs.first { $0.detachedWindow == nil && $0.id != t.id }?.id }
        // La vista della sessione può stare in una sola finestra: la principale la toglie
        // (le schede staccate non sono nello ZStack), poi la si mette qui.
        DispatchQueue.main.async {
            w.contentView = NSHostingView(rootView: DetachedSession(tab: t).environmentObject(self))
            w.center()
            w.makeKeyAndOrderFront(nil)
            t.focus()
        }
        objectWillChange.send()
    }

    /// Riporta la scheda staccata tra le schede della finestra principale.
    func reattach(_ t: SessionTab) {
        guard let w = t.detachedWindow else { return }
        t.detachedWindow = nil
        w.delegate = nil
        t.detachedDelegate = nil
        w.contentView = NSView()
        w.close()
        objectWillChange.send()
        DispatchQueue.main.async {
            self.activeTab = t.id
            let detached = self.tabs.compactMap(\.detachedWindow)
            NSApp.windows.first { w in w.isVisible && w.canBecomeMain && !detached.contains { $0 === w } }?.makeKeyAndOrderFront(nil)
            t.focus()
        }
    }

    // MARK: riordino

    /// Sposta la scheda `id` prima di `target` (trascinamento nella barra delle schede).
    func moveTab(_ id: UUID, before target: UUID) {
        guard id != target, let from = tabs.firstIndex(where: { $0.id == id }) else { return }
        let t = tabs.remove(at: from)
        let to = tabs.firstIndex { $0.id == target } ?? tabs.count
        tabs.insert(t, at: to)
    }
}

/// Finestra di una scheda staccata: chiudendola la scheda torna nella finestra principale.
final class DetachedDelegate: NSObject, NSWindowDelegate {
    weak var tab: SessionTab?
    weak var model: AppModel?
    init(tab: SessionTab, model: AppModel) {
        self.tab = tab
        self.model = model
    }
    func windowShouldClose(_ sender: NSWindow) -> Bool {
        MainActor.assumeIsolated {
            if let t = tab { model?.reattach(t) }
        }
        return false
    }
    func windowDidBecomeKey(_ notification: Notification) {
        MainActor.assumeIsolated { tab?.attention = false }
    }
}

struct DetachedSession: View {
    @EnvironmentObject var model: AppModel
    @ObservedObject var tab: SessionTab

    var body: some View {
        Group {
            if let r = tab as? RemoteTab { RemoteTabView(tab: r) } else if let t = tab as? TermTab { TermTabView(tab: t) } else { SessionHost(view: tab.hostView) }
        }
        .frame(minWidth: 400, minHeight: 260)
        .toolbar {
            ToolbarItem {
                Button { model.reattach(tab) } label: { Label(L("Riporta nella finestra principale", "Back to the main window"), systemImage: "rectangle.on.rectangle") }
                    .help(L("Riporta nella finestra principale", "Back to the main window"))
            }
        }
    }
}

// MARK: - colore della scheda

struct TabColorMenu: View {
    @ObservedObject var tab: SessionTab
    @State private var meta = Meta.load()

    var body: some View {
        Menu(L("Colore della scheda", "Tab color"), systemImage: "paintpalette") {
            Button(L("Come la connessione", "Same as the connection")) { tab.color = nil }
            Divider()
            ForEach(meta.colors, id: \.key) { c in
                Button { tab.color = c.hex } label: {
                    Label { Text(c.name) } icon: { Image(systemName: "circle.fill").foregroundStyle(SwiftUI.Color(hex: c.hex) ?? .gray) }
                }
            }
        }
    }
}

// MARK: - panoramica

/// Miniature delle sessioni aperte: clic per andarci (come la Panoramica di Windows, Ctrl+Shift+O).
struct OverviewView: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.dismiss) private var dismiss
    @State private var shots: [UUID: NSImage] = [:]

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text(L("Panoramica delle sessioni", "Sessions overview")).font(.title2.bold())
                Spacer()
                Button(L("Chiudi", "Close")) { dismiss() }.keyboardShortcut(.cancelAction)
            }
            if model.tabs.isEmpty {
                ContentUnavailableView(L("Nessuna sessione aperta", "No open sessions"), systemImage: "rectangle.on.rectangle")
            } else {
                ScrollView {
                    LazyVGrid(columns: [GridItem(.adaptive(minimum: 260, maximum: 360), spacing: 14)], spacing: 14) {
                        ForEach(model.tabs) { t in card(t) }
                    }
                    .padding(2)
                }
            }
        }
        .padding(20)
        .frame(minWidth: 760, minHeight: 520)
        .onAppear { for t in model.tabs { shots[t.id] = t.snapshot() } }
    }

    private func card(_ t: SessionTab) -> some View {
        let conn = model.conn(t.connID)
        return Button {
            dismiss()
            model.show(tabID: t.id)
        } label: {
            VStack(alignment: .leading, spacing: 6) {
                ZStack {
                    Rectangle().fill(.black)
                    if let img = shots[t.id] {
                        Image(nsImage: img).resizable().aspectRatio(contentMode: .fit)
                    } else {
                        Image(systemName: "rectangle.dashed").font(.largeTitle).foregroundStyle(.secondary)
                    }
                }
                .aspectRatio(16 / 10, contentMode: .fit)
                .clipShape(RoundedRectangle(cornerRadius: 6))
                .overlay(RoundedRectangle(cornerRadius: 6).stroke(t.id == model.activeTab ? Color.accentColor : Color.secondary.opacity(0.3), lineWidth: t.id == model.activeTab ? 2 : 1))
                HStack(spacing: 6) {
                    if let c = conn { ConnBadge(conn: c, size: 14) }
                    Text(t.title).lineLimit(1)
                    if t.attention { Circle().fill(.orange).frame(width: 7, height: 7) }
                    if t.detachedWindow != nil { Image(systemName: "macwindow").foregroundStyle(.secondary) }
                    Spacer()
                    Circle().fill(t.running ? Color.green : Color.secondary.opacity(0.6)).frame(width: 7, height: 7)
                }
            }
        }
        .buttonStyle(.plain)
    }
}

extension SessionTab {
    /// Immagine della sessione per la Panoramica.
    @objc func snapshot() -> NSImage? {
        let v = hostView
        guard v.bounds.width > 10, v.bounds.height > 10, let rep = v.bitmapImageRepForCachingDisplay(in: v.bounds) else { return nil }
        v.cacheDisplay(in: v.bounds, to: rep)
        let img = NSImage(size: v.bounds.size)
        img.addRepresentation(rep)
        return img
    }
}

// MARK: - fine dei comandi lunghi

/// Momento dell'ultimo output del processo (scritto dal thread di I/O del terminale).
final class OutputClock: @unchecked Sendable {
    private let lock = NSLock()
    private var last = Date.distantPast
    func touch() { lock.lock(); last = Date(); lock.unlock() }
    var value: Date { lock.lock(); defer { lock.unlock() }; return last }
}

extension OmnixTermView {
    /// Terminale di SwiftTerm (la proprietà non è pubblica: si legge per riflessione).
    var swiftTerm: Terminal? {
        var m: Mirror? = Mirror(reflecting: self)
        while let cur = m {
            if let t = cur.children.first(where: { $0.label == "terminal" })?.value {
                if let term = t as? Terminal { return term }
                if let opt = t as? Terminal? { return opt }
            }
            m = cur.superclassMirror
        }
        return nil
    }

    /// Riga del cursore (il prompt con il comando digitato, di solito) e programma a schermo
    /// intero attivo (vim, htop, less: schermo alternativo).
    func cursorLine() -> (line: String, fullScreen: Bool)? {
        guard let t = swiftTerm else { return nil }
        return t.terminalLock.withLock {
            let y = t.getCursorLocation().y
            let line = t.getLine(row: y)?.translateToString(trimRight: true) ?? ""
            return (line, t.isCurrentBufferAlternate)
        }
    }
}

extension TermTab {
    /// Invio digitato: se la riga è un prompt con un comando, se ne misura la durata (come su Windows).
    func commandStarted(typed: String? = nil) {
        // Dentro tmux/screen (schermo alternativo) il prompt è comunque riconoscibile.
        let persistent = phase == .new || phase == .resumed
        guard let (line, full) = view.cursorLine(), !full || persistent,
              case .success(let v) = Core.action("term.line", ["line": line]) else { return }
        let cmd = typed ?? (v["command"] as? String ?? "")
        if cmd.isEmpty || (typed == nil && v["user_prompt"] as? Bool == true) { return }
        cmdStart = (Date(), cmd)
        cmdTimer?.invalidate()
        cmdTimer = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.cmdTick() }
        }
    }

    /// Il comando è finito quando l'output tace da 1,5 s e sul cursore c'è di nuovo il prompt;
    /// notifica solo dopo almeno 10 s.
    private func cmdTick() {
        guard let (start, cmd) = cmdStart, running else { stopCmd(); return }
        let last = lastOutput.value
        let persistent = phase == .new || phase == .resumed
        guard last > start, Date().timeIntervalSince(last) >= 1.5, let (line, full) = view.cursorLine(), !full || persistent,
              case .success(let v) = Core.action("term.line", ["line": line]), v["prompt"] as? Bool == true else { return }
        stopCmd()
        let secs = Int(last.timeIntervalSince(start))
        guard secs >= 10, case .success(let r) = Core.action("term.finished", ["command": cmd, "secs": secs]) else { return }
        AppModel.shared?.notice(from: self, r["text"] as? String ?? cmd)
    }

    private func stopCmd() {
        cmdStart = nil
        cmdTimer?.invalidate()
        cmdTimer = nil
    }
}

// MARK: - terminale con barra di stato

/// Terminale con la barra di stato in basso (persistenza tmux, gateway, riconnessione).
struct TermTabView: View {
    @ObservedObject var tab: TermTab

    var body: some View {
        VStack(spacing: 0) {
            SessionHost(view: tab.view)
            if tab.spec.persist != nil || tab.via != nil {
                HStack(spacing: 14) {
                    if let s = tab.persistStatus {
                        Label(s, systemImage: tab.phase == .missing ? "exclamationmark.triangle" : "infinity")
                            .foregroundStyle(tab.phase == .missing ? AnyShapeStyle(.orange) : AnyShapeStyle(.secondary))
                    }
                    if let v = tab.via {
                        Label(L("Via \(v)", "Through \(v)"), systemImage: Glyph.network.menuSymbol).foregroundStyle(.secondary)
                    }
                    Spacer()
                    if !tab.running {
                        Text(tab.retryUntil != nil ? L("Riconnessione automatica…", "Reconnecting automatically…") : L("Sessione terminata", "Session ended"))
                            .foregroundStyle(.orange)
                        Button(L("Riconnetti", "Reconnect")) { tab.reconnect() }.controlSize(.small)
                    }
                }
                .font(.caption)
                .lineLimit(1)
                .padding(.horizontal, 10).frame(height: 22)
                .background(.bar)
                .overlay(alignment: .top) { Divider() }
            }
        }
    }
}

// MARK: - tooltip della scheda

extension AppModel {
    /// Dati della sessione mostrati passando sulla scheda: gli stessi della barra di stato di
    /// Windows (stato, descrizione, protocollo, utente@indirizzo, persistenza) più gateway,
    /// credenziale, cartella e da quanto è aperta.
    func tabInfo(_ t: SessionTab) -> String {
        var lines: [String] = []
        let c = conn(t.connID)
        lines.append(t.title)
        if let c, !c.description.trimmingCharacters(in: .whitespaces).isEmpty { lines.append(c.description) }
        var state: String
        if t.running {
            state = L("Connessa", "Connected")
            if let r = t as? RemoteTab, case .connecting = r.phase { state = L("Connessione in corso", "Connecting") }
        } else {
            state = L("Disconnessa", "Disconnected")
        }
        let f = DateComponentsFormatter()
        f.allowedUnits = [.hour, .minute]
        f.unitsStyle = .abbreviated
        if let d = f.string(from: Date().timeIntervalSince(t.openedAt)), t.running { state += L(" · aperta da \(d)", " · open for \(d)") }
        lines.append(L("Stato: ", "State: ") + state)
        if let c {
            let user = c.username.isEmpty ? "" : "\(c.username)@"
            lines.append("\(c.protocol.label) · \(user)\(c.address)")
            if !c.credential.isEmpty { lines.append(L("Credenziale: ", "Credential: ") + c.credential) }
            if !c.group.isEmpty { lines.append(L("Cartella: ", "Folder: ") + c.group.replacingOccurrences(of: "/", with: " › ")) }
            if c.vm != nil {
                for r in vmRows(c.id) where !r.value.isEmpty { lines.append("\(r.label): \(r.value)") }
            }
        }
        if let v = t.via { lines.append(L("Gateway SSH: ", "SSH gateway: ") + v) }
        if let tt = t as? TermTab, let p = tt.persistStatus { lines.append(p) }
        if t.detachedWindow != nil { lines.append(L("In una finestra separata", "In a separate window")) }
        return lines.joined(separator: "\n")
    }
}

// MARK: - attributi della VM (riquadro VCENTER)

struct VmRow: Hashable {
    var key: String
    var label: String
    var value: String
}

extension AppModel {
    /// Righe del riquadro «VCENTER» (come su Windows): VM, stato, sistema, rete, datacenter e
    /// attributi personalizzati del vCenter.
    func vmRows(_ id: UInt64) -> [VmRow] {
        if let r = vmRowsCache[id] { return r }
        var rows: [VmRow] = []
        if case .success(let v) = Core.action("conn.get", ["id": id]), let list = v["vm_rows"] as? [[String: Any]] {
            rows = list.map { VmRow(key: $0["key"] as? String ?? "", label: $0["label"] as? String ?? "", value: $0["value"] as? String ?? "") }
        }
        vmRowsCache[id] = rows
        return rows
    }
}

/// Riquadro «VCENTER» della pagina della connessione.
struct VmCard: View {
    @EnvironmentObject var model: AppModel
    let conn: Conn

    var body: some View {
        let rows = model.vmRows(conn.id).filter { !$0.value.isEmpty }
        if !rows.isEmpty {
            GroupBox {
                Grid(alignment: .leading, horizontalSpacing: 18, verticalSpacing: 9) {
                    ForEach(rows, id: \.key) { r in
                        GridRow {
                            Text(r.label).foregroundStyle(.secondary)
                            Text(r.value).textSelection(.enabled)
                                .foregroundStyle(r.key == "state" && conn.isOff ? AnyShapeStyle(.orange) : AnyShapeStyle(.primary))
                        }
                    }
                }
                .padding(6)
                .frame(maxWidth: .infinity, alignment: .leading)
            } label: { Label("vCenter", systemImage: "server.rack") }
        }
    }
}

// MARK: - scheda informativa (passando sulla scheda)

/// Dati della sessione passando sulla scheda: intestazione con icona e stato, miniatura,
/// dettagli della connessione e attributi della VM del vCenter.
struct TabInfoCard: View {
    @EnvironmentObject var model: AppModel
    @ObservedObject var tab: SessionTab
    @State private var shot: NSImage?

    var body: some View {
        let c = model.conn(tab.connID)
        VStack(alignment: .leading, spacing: 12) {
            // Intestazione
            HStack(alignment: .center, spacing: 10) {
                if let c {
                    GlyphView(glyph: c.glyph, color: c.glyphColor, size: 22)
                        .frame(width: 36, height: 36)
                        .background(c.glyphColor.opacity(0.14), in: RoundedRectangle(cornerRadius: 8))
                }
                VStack(alignment: .leading, spacing: 2) {
                    Text(tab.title).font(.headline).lineLimit(1)
                    if let c { Text("\(c.protocol.label)  ·  \(c.address)").font(.subheadline).foregroundStyle(.secondary).lineLimit(1) }
                }
                Spacer(minLength: 12)
                stateBadge
            }
            if let c, !c.description.trimmingCharacters(in: .whitespaces).isEmpty {
                Text(c.description).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            if let shot {
                Image(nsImage: shot).resizable().aspectRatio(contentMode: .fit)
                    .frame(maxHeight: 150)
                    .clipShape(RoundedRectangle(cornerRadius: 6))
                    .overlay(RoundedRectangle(cornerRadius: 6).stroke(.separator))
            }
            section(L("CONNESSIONE", "CONNECTION"), rows(c))
            if let c, c.vm != nil {
                section("VCENTER", model.vmRows(c.id).filter { !$0.value.isEmpty && $0.key != "state" }.map { ($0.label, $0.value) })
            }
        }
        .padding(16)
        .frame(width: 400, alignment: .leading)
        .onAppear { shot = tab.snapshot() }
    }

    private var stateBadge: some View {
        let (text, color): (String, SwiftUI.Color) = {
            if let r = tab as? RemoteTab, case .connecting = r.phase { return (L("In connessione", "Connecting"), .orange) }
            if let t = tab as? TermTab, t.retryUntil != nil, !t.running { return (L("Riconnessione", "Reconnecting"), .orange) }
            return tab.running ? (L("Connessa", "Connected"), .green) : (L("Disconnessa", "Disconnected"), .secondary)
        }()
        return HStack(spacing: 5) {
            Circle().fill(color).frame(width: 7, height: 7)
            Text(text).font(.caption.weight(.medium))
        }
        .padding(.horizontal, 8).padding(.vertical, 4)
        .background(color.opacity(0.13), in: Capsule())
    }

    private func rows(_ c: Conn?) -> [(String, String)] {
        var r: [(String, String)] = []
        let f = DateComponentsFormatter()
        f.allowedUnits = [.hour, .minute]
        f.unitsStyle = .abbreviated
        if tab.running, let d = f.string(from: max(60, Date().timeIntervalSince(tab.openedAt))) { r.append((L("Aperta da", "Open for"), d)) }
        if let c {
            if !c.username.isEmpty { r.append((L("Utente", "User"), c.domain.isEmpty ? c.username : "\(c.domain)\\\(c.username)")) }
            if !c.credential.isEmpty { r.append((L("Credenziale", "Credential"), c.credential)) }
            if !c.group.isEmpty { r.append((L("Cartella", "Folder"), c.group.replacingOccurrences(of: "/", with: " › "))) }
        }
        if let v = tab.via { r.append((L("Gateway SSH", "SSH gateway"), v)) }
        if let t = tab as? TermTab, let p = t.spec.persist {
            let st: String = switch t.phase {
            case .new: L("nuova", "new")
            case .resumed: L("ripresa", "resumed")
            case .missing: L("\(p.tool) assente sul server", "\(p.tool) not on the server")
            case .waiting: "…"
            }
            r.append((L("Persistenza", "Persistence"), "\(p.tool) «\(p.name)» · \(st)"))
        }
        if tab.detachedWindow != nil { r.append((L("Finestra", "Window"), L("separata", "separate"))) }
        return r
    }

    @ViewBuilder private func section(_ title: String, _ rows: [(String, String)]) -> some View {
        if !rows.isEmpty {
            VStack(alignment: .leading, spacing: 6) {
                Text(title).font(.caption2.weight(.semibold)).foregroundStyle(.tertiary)
                Grid(alignment: .leadingFirstTextBaseline, horizontalSpacing: 12, verticalSpacing: 5) {
                    ForEach(Array(rows.enumerated()), id: \.offset) { _, r in
                        GridRow {
                            Text(r.0).foregroundStyle(.secondary).gridColumnAlignment(.trailing)
                            Text(r.1).lineLimit(2).fixedSize(horizontal: false, vertical: true)
                        }
                        .font(.callout)
                    }
                }
            }
            .padding(10)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(.quaternary.opacity(0.5), in: RoundedRectangle(cornerRadius: 8))
        }
    }
}
