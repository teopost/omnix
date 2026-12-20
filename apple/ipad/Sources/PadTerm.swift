// Terminale SSH sull'iPad: client SSH della libreria Rust (omnix_term_*, russh) e SwiftTerm
// per lo schermo. Tastiera fisica o a schermo con la barra dei tasti (Esc, Ctrl, Tab, frecce).
import COmnix
import SwiftTerm
import SwiftUI
import UIKit

private final class TermRelay {
    weak var session: PadTermSession?
    init(_ s: PadTermSession) { session = s }
}

private let termCallback: omnix_term_cb = { ctx, event, data, len in
    guard let ctx else { return }
    let relay = Unmanaged<TermRelay>.fromOpaque(ctx).takeUnretainedValue()
    let bytes = data.map { Array(UnsafeBufferPointer(start: $0, count: len)) } ?? []
    DispatchQueue.main.async { relay.session?.on(event, bytes) }
}

@MainActor
final class PadTermSession: PadTab, TerminalViewDelegate {
    let view = TerminalView(frame: CGRect(x: 0, y: 0, width: 900, height: 600))
    let index: Int
    private var handle: OpaquePointer?
    private var relay: Unmanaged<TermRelay>?
    private var started = false
    /// Ultimi utente e password scritti (per riprovare dopo la password di un gateway).
    private var lastUser: String?
    private var lastPassword: String?
    private var lastSave = false
    private var hopPasswords: [String: String] = [:]

    init(conn: Conn, index: Int) {
        self.index = index
        super.init(conn: conn)
        view.terminalDelegate = self
        if let s = Core.session(conn.id, tab: index).style { view.applyLook(s) }
    }

    /// Prima connessione, quando la vista ha la sua dimensione (righe e colonne).
    func start() {
        guard !started else { return }
        started = true
        connect()
    }

    override func connect(user: String? = nil, password: String? = nil, save: Bool = false) {
        disconnect()
        if user != nil { lastUser = user }
        if password != nil { lastPassword = password; lastSave = save }
        phase = .connecting(L("Connessione…", "Connecting…"))
        let t = view.terminalDimensions
        var spec: [String: Any] = ["id": connID, "cols": t.cols, "rows": t.rows, "tab": index, "hop_passwords": hopPasswords]
        if let u = lastUser { spec["user"] = u }
        if let p = lastPassword { spec["password"] = p; spec["save"] = lastSave }
        let json = (try? JSONSerialization.data(withJSONObject: spec)).flatMap { String(data: $0, encoding: .utf8) } ?? "{}"
        let r = Unmanaged.passRetained(TermRelay(self))
        relay = r
        handle = omnix_term_open(json, termCallback, r.toOpaque())
    }

    override func disconnect() {
        if let h = handle { omnix_term_close(h) }
        handle = nil
        relay?.release()
        relay = nil
    }

    override func answerCert(accept: Bool, remember: Bool) {
        if let h = handle { omnix_term_hostkey(h, accept, remember) }
        ask = nil
    }

    override func answerLogin(_ a: Ask, user: String?, password: String, save: Bool) {
        ask = nil
        if let hop = a.hop {
            hopPasswords[hop] = password
            connect()
        } else {
            connect(user: user, password: password, save: save)
        }
    }

    func focus() { view.becomeFirstResponder() }

    func pasteClipboard() {
        guard let s = UIPasteboard.general.string else { return }
        write(Array(s.utf8)[...])
    }

    private func write(_ data: ArraySlice<UInt8>) {
        guard let h = handle else { return }
        data.withUnsafeBufferPointer { omnix_term_write(h, $0.baseAddress, $0.count) }
    }

    fileprivate func on(_ event: Int32, _ bytes: [UInt8]) {
        guard handle != nil else { return }
        let text = String(decoding: bytes, as: UTF8.self)
        switch Int(event) {
        case Int(OMNIX_EV_DATA):
            view.feed(byteArray: bytes[...])
        case OMNIX_EV_CONNECTED:
            phase = .connected
            view.becomeFirstResponder()
        case OMNIX_EV_STATUS:
            phase = .connecting(text)
        case OMNIX_EV_CERT:
            ask = Ask(kind: .cert, info: (try? JSONSerialization.jsonObject(with: Data(bytes))) as? [String: Any] ?? [:])
        case OMNIX_EV_NEED_PASSWORD, OMNIX_EV_WRONG_PASSWORD:
            let hop = (try? JSONSerialization.jsonObject(with: Data(bytes))) as? [String: Any]
            let wrong = event == Int32(OMNIX_EV_WRONG_PASSWORD)
            disconnect()
            if let id = hop?["hop"] as? String { hopPasswords[id] = nil }
            ask = Ask(kind: .password, wrong: wrong, hop: hop?["hop"] as? String, hopName: hop?["name"] as? String)
        case OMNIX_EV_NEED_LOGIN:
            disconnect()
            ask = Ask(kind: .login)
        default: // chiusa
            phase = .closed(text.isEmpty ? L("Connessione chiusa.", "Connection closed.") : text)
            disconnect()
        }
    }

    // MARK: TerminalViewDelegate

    nonisolated func send(source: TerminalView, data: ArraySlice<UInt8>) {
        MainActor.assumeIsolated { write(data) }
    }

    nonisolated func sizeChanged(source: TerminalView, newCols: Int, newRows: Int) {
        MainActor.assumeIsolated {
            if let h = handle { omnix_term_resize(h, UInt32(newCols), UInt32(newRows)) }
        }
    }

    nonisolated func setTerminalTitle(source: TerminalView, title: String) {}
    nonisolated func hostCurrentDirectoryUpdate(source: TerminalView, directory: String?) {}
    nonisolated func scrolled(source: TerminalView, position: Double) {}
    nonisolated func requestOpenLink(source: TerminalView, link: String, params: [String: String]) {
        if let u = URL(string: link) { DispatchQueue.main.async { UIApplication.shared.open(u) } }
    }
    nonisolated func bell(source: TerminalView) {}
    nonisolated func clipboardCopy(source: TerminalView, content: Data) {
        if let s = String(data: content, encoding: .utf8) { DispatchQueue.main.async { UIPasteboard.general.string = s } }
    }
    nonisolated func iTermContent(source: TerminalView, content: ArraySlice<UInt8>) {}
    nonisolated func rangeChanged(source: TerminalView, startY: Int, endY: Int) {}
}

struct TermContent: UIViewRepresentable {
    @ObservedObject var session: PadTermSession

    func makeUIView(context: Context) -> UIView {
        let box = UIView()
        box.backgroundColor = session.view.nativeBackgroundColor
        session.view.translatesAutoresizingMaskIntoConstraints = false
        box.addSubview(session.view)
        NSLayoutConstraint.activate([
            session.view.leadingAnchor.constraint(equalTo: box.safeAreaLayoutGuide.leadingAnchor, constant: 4),
            session.view.trailingAnchor.constraint(equalTo: box.safeAreaLayoutGuide.trailingAnchor, constant: -4),
            session.view.topAnchor.constraint(equalTo: box.topAnchor, constant: 2),
            session.view.bottomAnchor.constraint(equalTo: box.keyboardLayoutGuide.topAnchor),
        ])
        // Avvio dopo l'impaginazione: righe e colonne giuste fin dall'inizio.
        DispatchQueue.main.async { session.start() }
        return box
    }

    func updateUIView(_ v: UIView, context: Context) {}
}

extension UIColor {
    convenience init(rgb: UInt32) {
        self.init(red: CGFloat((rgb >> 16) & 0xFF) / 255, green: CGFloat((rgb >> 8) & 0xFF) / 255, blue: CGFloat(rgb & 0xFF) / 255, alpha: 1)
    }
}

extension TerminalView {
    /// Schema di colori, font, cursore e cronologia (impostazioni di Omnix).
    func applyLook(_ s: TermLook) {
        let size = CGFloat(s.size > 0 ? s.size : 13)
        font = UIFont(name: s.font, size: size) ?? UIFont.monospacedSystemFont(ofSize: size, weight: .regular)
        nativeForegroundColor = UIColor(rgb: s.fg)
        nativeBackgroundColor = UIColor(rgb: s.bg)
        caretColor = UIColor(rgb: s.cursor_color)
        if s.ansi.count == 16 {
            installColors(s.ansi.map { v in
                SwiftTerm.Color(red: UInt16((v >> 16) & 0xFF) * 257, green: UInt16((v >> 8) & 0xFF) * 257, blue: UInt16(v & 0xFF) * 257)
            })
        }
        useBrightColors = s.bold_bright
        switch s.cursor {
        case "bar": setCursorStyle(.steadyBar)
        case "underline": setCursorStyle(.steadyUnderline)
        default: setCursorStyle(.steadyBlock)
        }
        if s.scrollback > 0 { changeScrollback(s.scrollback) }
    }
}
