// Sessione RDP / VNC sull'iPad: il protocollo è in Rust (omnix_remote_*), qui lo schermo,
// il tocco (o mouse e trackpad) e la tastiera (fisica o a schermo).
import COmnix
import SwiftUI
import UIKit

private final class Relay {
    weak var session: PadSession?
    init(_ s: PadSession) { session = s }
}

private let callback: omnix_remote_cb = { ctx, event, text in
    guard let ctx else { return }
    let relay = Unmanaged<Relay>.fromOpaque(ctx).takeUnretainedValue()
    let s = text.map { String(cString: $0) } ?? ""
    DispatchQueue.main.async { relay.session?.on(event, s) }
}

@MainActor
final class PadSession: ObservableObject, Identifiable {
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
        var cert: [String: Any] = [:]
    }

    let id = UUID()
    let connID: UInt64
    let title: String
    let proto: Proto
    @Published var phase: Phase = .connecting("")
    @Published var image: CGImage?
    @Published var ask: Ask?
    var handle: OpaquePointer?
    private var relay: Unmanaged<Relay>?
    private var buffer: [UInt8] = []
    private(set) var fbSize = (w: 0, h: 0)
    private var started = false

    init(conn: Conn) {
        connID = conn.id
        title = conn.name
        proto = conn.protocol
    }

    /// Prima connessione, quando si conosce la dimensione dello schermo.
    func start(size: CGSize, scale: CGFloat) {
        guard !started else { return }
        started = true
        connect(size: size, scale: scale)
    }

    private var lastSize = CGSize(width: 1280, height: 800)
    private var lastScale: CGFloat = 2

    func connect(size: CGSize? = nil, scale: CGFloat? = nil, user: String? = nil, password: String? = nil, save: Bool = false) {
        disconnect()
        if let size { lastSize = size }
        if let scale { lastScale = scale }
        phase = .connecting(L("Connessione…", "Connecting…"))
        // RDP: desktop grande quanto lo schermo dell'iPad (in pixel), con la scala del display.
        var spec: [String: Any] = ["id": connID, "width": Int(lastSize.width * lastScale), "height": Int(lastSize.height * lastScale),
                                   "scale": Int(lastScale * 100), "keyboard_layout": PadSession.keyboardLayoutID()]
        if let user { spec["user"] = user }
        if let password { spec["password"] = password; spec["save"] = save }
        let json = (try? JSONSerialization.data(withJSONObject: spec)).flatMap { String(data: $0, encoding: .utf8) } ?? "{}"
        let r = Unmanaged.passRetained(Relay(self))
        relay = r
        handle = omnix_remote_open(json, callback, r.toOpaque())
    }

    func disconnect() {
        if let h = handle { omnix_remote_close(h) }
        handle = nil
        relay?.release()
        relay = nil
    }

    fileprivate func on(_ event: Int32, _ text: String) {
        guard handle != nil else { return }
        switch Int(event) {
        case OMNIX_EV_CONNECTED: phase = .connected
        case OMNIX_EV_FRAME: refresh()
        case OMNIX_EV_STATUS: if phase != .connected { phase = .connecting(text) }
        case OMNIX_EV_CLIPBOARD: UIPasteboard.general.string = text
        case OMNIX_EV_CERT:
            ask = Ask(kind: .cert, cert: (try? JSONSerialization.jsonObject(with: Data(text.utf8))) as? [String: Any] ?? [:])
        case OMNIX_EV_NEED_PASSWORD, OMNIX_EV_WRONG_PASSWORD, OMNIX_EV_NEED_LOGIN, OMNIX_EV_WRONG_LOGIN:
            let wrong = event == Int32(OMNIX_EV_WRONG_PASSWORD) || event == Int32(OMNIX_EV_WRONG_LOGIN)
            let login = event == Int32(OMNIX_EV_NEED_LOGIN) || event == Int32(OMNIX_EV_WRONG_LOGIN)
            disconnect()
            ask = Ask(kind: login ? .login : .password, wrong: wrong, detail: text)
        default:
            phase = .closed(text.isEmpty ? L("Connessione chiusa.", "Connection closed.") : text)
            disconnect()
        }
    }

    func answerCert(accept: Bool, remember: Bool) {
        if let h = handle { omnix_remote_cert(h, accept, remember) }
        ask = nil
    }

    private func refresh() {
        guard let h = handle else { return }
        var w: UInt32 = 0, hh: UInt32 = 0
        _ = omnix_remote_frame(h, nil, 0, &w, &hh)
        let n = Int(w) * Int(hh) * 4
        guard n > 0 else { return }
        if buffer.count != n { buffer = [UInt8](repeating: 0, count: n) }
        let ok = buffer.withUnsafeMutableBufferPointer { omnix_remote_frame(h, $0.baseAddress, n, &w, &hh) }
        guard ok else { return }
        fbSize = (Int(w), Int(hh))
        guard let provider = CGDataProvider(data: Data(buffer) as CFData) else { return }
        image = CGImage(width: Int(w), height: Int(hh), bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: Int(w) * 4,
                        space: CGColorSpace(name: CGColorSpace.sRGB)!,
                        bitmapInfo: CGBitmapInfo(rawValue: CGBitmapInfo.byteOrder32Little.rawValue | CGImageAlphaInfo.noneSkipFirst.rawValue),
                        provider: provider, decode: nil, shouldInterpolate: true, intent: .defaultIntent)
    }

    /// Lingua della tastiera dell'iPad come layout di Windows (RDP), 0 = decide il server.
    static func keyboardLayoutID() -> Int {
        let lang = (UITextInputMode.activeInputModes.first?.primaryLanguage ?? Locale.preferredLanguages.first ?? "").lowercased()
        let table: [(String, Int)] = [("it", 0x410), ("de-ch", 0x807), ("fr-ch", 0x100C), ("de", 0x407), ("fr-ca", 0x1009), ("fr", 0x40C),
                                      ("es", 0x40A), ("pt-br", 0x416), ("pt", 0x816), ("en-gb", 0x809), ("nl", 0x413), ("en", 0x409)]
        for (k, v) in table where lang.hasPrefix(k) { return v }
        return 0
    }
}

// MARK: - vista

struct PadSessionView: View {
    @EnvironmentObject var model: PadModel
    @ObservedObject var session: PadSession
    @State private var user = ""
    @State private var password = ""
    @State private var save = false
    @State private var keyboard = false

    var body: some View {
        ZStack {
            Color.black.ignoresSafeArea()
            GeometryReader { geo in
                RemoteCanvas(session: session, keyboard: $keyboard)
                    .onAppear { session.start(size: geo.size, scale: UIScreen.main.scale) }
            }
            .ignoresSafeArea(.container, edges: .bottom)
            switch session.phase {
            case .connecting(let s):
                ProgressView(s).tint(.white).foregroundStyle(.white).padding().background(.ultraThinMaterial, in: RoundedRectangle(cornerRadius: 12))
            case .closed(let s):
                VStack(spacing: 12) {
                    Text(s).multilineTextAlignment(.center)
                    Button(L("Riconnetti", "Reconnect")) { session.connect() }.buttonStyle(.borderedProminent)
                }
                .padding().background(.regularMaterial, in: RoundedRectangle(cornerRadius: 12)).padding(40)
            case .connected:
                EmptyView()
            }
        }
        .safeAreaInset(edge: .top) {
            HStack {
                Button { model.active = nil } label: { Image(systemName: "sidebar.left") }
                    .help(L("Connessioni", "Connections"))
                Text(session.title).font(.headline).foregroundStyle(.white)
                Spacer()
                Button { keyboard.toggle() } label: { Image(systemName: "keyboard") }
                if session.proto == .rdp {
                    Button { if let h = session.handle { omnix_remote_ctrl_alt_del(h) } } label: { Text("Ctrl+Alt+Canc").font(.caption) }
                }
                Button {
                    if let h = session.handle, let s = UIPasteboard.general.string { omnix_remote_paste(h, s) }
                } label: { Image(systemName: "doc.on.clipboard") }
                .help(L("Incolla gli appunti dell'iPad", "Paste the iPad clipboard"))
                Button(role: .destructive) { model.close(session) } label: { Image(systemName: "xmark.circle.fill") }
            }
            .padding(.horizontal).padding(.vertical, 6)
            .background(.black.opacity(0.7))
        }
        .sheet(item: $session.ask) { a in askSheet(a) }
    }

    @ViewBuilder private func askSheet(_ a: PadSession.Ask) -> some View {
        NavigationStack {
            Form {
                switch a.kind {
                case .cert:
                    let host = a.cert["host"] as? String ?? session.title
                    let changed = a.cert["changed"] as? Bool ?? false
                    Section {
                        Text(changed ? L("Il certificato di «\(host)» è CAMBIATO rispetto a quello accettato in precedenza.", "The certificate of \"\(host)\" has CHANGED since it was accepted.")
                             : L("Il certificato di «\(host)» non è verificabile (normale se è autofirmato).", "The certificate of \"\(host)\" cannot be verified (normal if self-signed)."))
                        Text(a.cert["fingerprint"] as? String ?? "").font(.caption.monospaced())
                    }
                    Section {
                        Button(L("Connetti e ricorda", "Connect and remember")) { session.answerCert(accept: true, remember: true) }
                        Button(L("Connetti solo questa volta", "Connect this time only")) { session.answerCert(accept: true, remember: false) }
                        Button(L("Annulla", "Cancel"), role: .cancel) { session.answerCert(accept: false, remember: false) }
                    }
                case .login, .password:
                    if a.wrong, !a.detail.isEmpty { Section { Text(a.detail).foregroundStyle(.red) } }
                    Section {
                        if a.kind == .login {
                            TextField(session.proto == .rdp ? L("utente o DOMINIO\\utente", "user or DOMAIN\\user") : L("utente", "user"), text: $user)
                                .textInputAutocapitalization(.never).autocorrectionDisabled()
                        }
                        SecureField(L("password", "password"), text: $password)
                        Toggle(L("Salva nel Portachiavi", "Save in Keychain"), isOn: $save)
                    }
                    Section {
                        Button(L("Connetti", "Connect")) {
                            let u = a.kind == .login ? user : nil
                            session.ask = nil
                            session.connect(user: u, password: password, save: save)
                            password = ""
                        }
                    }
                }
            }
            .navigationTitle(a.kind == .cert ? L("Certificato del server", "Server certificate")
                             : (a.wrong ? L("Credenziali rifiutate", "Credentials rejected") : L("Accesso a \(session.title)", "Sign in to \(session.title)")))
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(L("Annulla", "Cancel")) {
                        if a.kind == .cert { session.answerCert(accept: false, remember: false) } else {
                            session.ask = nil
                            session.phase = .closed(L("Accesso annullato.", "Sign-in cancelled."))
                        }
                    }
                }
            }
        }
        .interactiveDismissDisabled()
    }
}

/// Schermo remoto: immagine adattata alla vista, tocchi e puntatore → mouse, tasti → tastiera.
struct RemoteCanvas: UIViewRepresentable {
    @ObservedObject var session: PadSession
    @Binding var keyboard: Bool

    func makeUIView(context: Context) -> CanvasView {
        let v = CanvasView()
        v.session = session
        return v
    }

    func updateUIView(_ v: CanvasView, context: Context) {
        v.session = session
        v.layer.contents = session.image
        v.fb = session.fbSize
        if keyboard, !v.isFirstResponder { v.becomeFirstResponder() } else if !keyboard, v.isFirstResponder { v.resignFirstResponder() }
    }
}

final class CanvasView: UIView, UIKeyInput {
    weak var session: PadSession?
    var fb = (w: 0, h: 0)
    private var buttons: UInt8 = 0
    private var last = CGPoint.zero

    override init(frame: CGRect) {
        super.init(frame: frame)
        backgroundColor = .black
        layer.contentsGravity = .resizeAspect
        isMultipleTouchEnabled = true
        let tap = UITapGestureRecognizer(target: self, action: #selector(tapped(_:)))
        // Con mouse o trackpad: il tasto destro arriva come tocco con buttonMask secondario.
        let right = UITapGestureRecognizer(target: self, action: #selector(rightTapped(_:)))
        right.buttonMaskRequired = .secondary
        let long = UILongPressGestureRecognizer(target: self, action: #selector(longPressed(_:)))
        let drag = UIPanGestureRecognizer(target: self, action: #selector(dragged(_:)))
        drag.maximumNumberOfTouches = 1
        let scroll = UIPanGestureRecognizer(target: self, action: #selector(scrolled(_:)))
        scroll.minimumNumberOfTouches = 2
        scroll.allowedScrollTypesMask = .all
        let hover = UIHoverGestureRecognizer(target: self, action: #selector(hovered(_:)))
        for g in [tap, right, long, drag, scroll, hover] as [UIGestureRecognizer] { addGestureRecognizer(g) }
    }

    required init?(coder: NSCoder) { fatalError() }

    override var canBecomeFirstResponder: Bool { true }

    private var handle: OpaquePointer? { session?.handle }

    /// Rettangolo dell'immagine (proporzioni mantenute) e punto corrispondente sul desktop remoto.
    private func remote(_ p: CGPoint) -> (UInt32, UInt32) {
        guard fb.w > 0, fb.h > 0 else { return (0, 0) }
        let s = min(bounds.width / CGFloat(fb.w), bounds.height / CGFloat(fb.h))
        let w = CGFloat(fb.w) * s, h = CGFloat(fb.h) * s
        let r = CGRect(x: (bounds.width - w) / 2, y: (bounds.height - h) / 2, width: w, height: h)
        let x = min(max((p.x - r.minX) / r.width * CGFloat(fb.w), 0), CGFloat(fb.w - 1))
        let y = min(max((p.y - r.minY) / r.height * CGFloat(fb.h), 0), CGFloat(fb.h - 1))
        return (UInt32(x), UInt32(y))
    }

    private func pointer(_ p: CGPoint, _ b: UInt8) {
        guard let h = handle else { return }
        let (x, y) = remote(p)
        omnix_remote_pointer(h, x, y, b)
    }

    private func click(_ p: CGPoint, _ b: UInt8) {
        pointer(p, 0)
        pointer(p, b)
        pointer(p, 0)
    }

    @objc private func tapped(_ g: UITapGestureRecognizer) { click(g.location(in: self), 1) }
    @objc private func rightTapped(_ g: UITapGestureRecognizer) { click(g.location(in: self), 4) }
    @objc private func longPressed(_ g: UILongPressGestureRecognizer) {
        if g.state == .began { click(g.location(in: self), 4) }
    }
    @objc private func hovered(_ g: UIHoverGestureRecognizer) { pointer(g.location(in: self), 0) }

    /// Un dito: trascina con il tasto sinistro premuto (selezione, finestre).
    @objc private func dragged(_ g: UIPanGestureRecognizer) {
        let p = g.location(in: self)
        switch g.state {
        case .began: pointer(p, 0); pointer(p, 1)
        case .changed: pointer(p, 1)
        default: pointer(p, 0)
        }
    }

    /// Due dita (o rotella / trackpad): scorrimento.
    @objc private func scrolled(_ g: UIPanGestureRecognizer) {
        guard let h = handle else { return }
        if g.state == .began { last = .zero }
        let t = g.translation(in: self)
        let step: CGFloat = 24
        let dy = Int32(((t.y - last.y) / step).rounded(.towardZero))
        let dx = Int32(((t.x - last.x) / step).rounded(.towardZero))
        guard dx != 0 || dy != 0 else { return }
        last.y += CGFloat(dy) * step
        last.x += CGFloat(dx) * step
        let (x, y) = remote(g.location(in: self))
        omnix_remote_scroll(h, x, y, 0, dy, -dx)
    }

    // MARK: tastiera fisica

    override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        var handled = false
        for p in presses {
            guard let k = p.key, let mac = macKeyCode(k.keyCode), let h = handle else { continue }
            omnix_remote_key(h, mac, true, k.characters, k.charactersIgnoringModifiers)
            handled = true
        }
        if !handled { super.pressesBegan(presses, with: event) }
    }

    override func pressesEnded(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        var handled = false
        for p in presses {
            guard let k = p.key, let mac = macKeyCode(k.keyCode), let h = handle else { continue }
            omnix_remote_key(h, mac, false, "", "")
            handled = true
        }
        if !handled { super.pressesEnded(presses, with: event) }
    }

    override func pressesCancelled(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        if let h = handle { omnix_remote_release_all(h) }
        super.pressesCancelled(presses, with: event)
    }

    // MARK: tastiera a schermo (UIKeyInput)

    var hasText: Bool { true }

    func insertText(_ text: String) {
        guard let h = handle else { return }
        if text == "\n" {
            omnix_remote_key(h, 0x24, true, "\r", "\r")
            omnix_remote_key(h, 0x24, false, "", "")
        } else {
            omnix_remote_text(h, text)
        }
    }

    func deleteBackward() {
        guard let h = handle else { return }
        omnix_remote_key(h, 0x33, true, "", "")
        omnix_remote_key(h, 0x33, false, "", "")
    }

    var autocorrectionType: UITextAutocorrectionType { get { .no } set {} }
    var autocapitalizationType: UITextAutocapitalizationType { get { .none } set {} }
    var smartQuotesType: UITextSmartQuotesType { get { .no } set {} }
    var smartDashesType: UITextSmartDashesType { get { .no } set {} }
    var spellCheckingType: UITextSpellCheckingType { get { .no } set {} }
}

/// Codice HID del tasto (iPad) → codice tasto del Mac, che omnix-ffi traduce per RDP e VNC.
func macKeyCode(_ k: UIKeyboardHIDUsage) -> UInt16? {
    let table: [Int: UInt16] = [
        0x04: 0x00, 0x05: 0x0B, 0x06: 0x08, 0x07: 0x02, 0x08: 0x0E, 0x09: 0x03, 0x0A: 0x05, 0x0B: 0x04, 0x0C: 0x22, 0x0D: 0x26,
        0x0E: 0x28, 0x0F: 0x25, 0x10: 0x2E, 0x11: 0x2D, 0x12: 0x1F, 0x13: 0x23, 0x14: 0x0C, 0x15: 0x0F, 0x16: 0x01, 0x17: 0x11,
        0x18: 0x20, 0x19: 0x09, 0x1A: 0x0D, 0x1B: 0x07, 0x1C: 0x10, 0x1D: 0x06,
        0x1E: 0x12, 0x1F: 0x13, 0x20: 0x14, 0x21: 0x15, 0x22: 0x17, 0x23: 0x16, 0x24: 0x1A, 0x25: 0x1C, 0x26: 0x19, 0x27: 0x1D,
        0x28: 0x24, 0x29: 0x35, 0x2A: 0x33, 0x2B: 0x30, 0x2C: 0x31, 0x2D: 0x1B, 0x2E: 0x18, 0x2F: 0x21, 0x30: 0x1E, 0x31: 0x2A,
        0x32: 0x2A, 0x33: 0x29, 0x34: 0x27, 0x35: 0x32, 0x36: 0x2B, 0x37: 0x2F, 0x38: 0x2C, 0x39: 0x39,
        0x3A: 0x7A, 0x3B: 0x78, 0x3C: 0x63, 0x3D: 0x76, 0x3E: 0x60, 0x3F: 0x61, 0x40: 0x62, 0x41: 0x64, 0x42: 0x65, 0x43: 0x6D,
        0x44: 0x67, 0x45: 0x6F, 0x49: 0x72, 0x4A: 0x73, 0x4B: 0x74, 0x4C: 0x75, 0x4D: 0x77, 0x4E: 0x79,
        0x4F: 0x7C, 0x50: 0x7B, 0x51: 0x7D, 0x52: 0x7E, 0x64: 0x0A,
        0xE0: 0x3B, 0xE1: 0x38, 0xE2: 0x3A, 0xE3: 0x37, 0xE4: 0x3E, 0xE5: 0x3C, 0xE6: 0x3D, 0xE7: 0x36,
    ]
    return table[k.rawValue]
}
