// Sessioni grafiche (VNC e RDP): il protocollo è in Rust (omnix-ffi, omnix_remote_*), qui la
// vista che disegna lo schermo remoto e gli manda mouse e tastiera.
import AppKit
import Carbon.HIToolbox
import COmnix
import SwiftUI

/// Scheda di una sessione (terminale o desktop remoto).
@MainActor
class SessionTab: NSObject, Identifiable, ObservableObject {
    let id = UUID()
    let connID: UInt64
    @Published var title: String
    @Published var running = true
    /// Gateway SSH da cui passa la sessione ("dmz › bastion"), se c'è.
    @Published var via: String?
    /// Notifica arrivata mentre non la guardavi: pallino sulla scheda.
    @Published var attention = false
    /// Apertura della scheda (per il tooltip).
    let openedAt = Date()
    /// Colore scelto per la scheda ("#RRGGBB"); nil = colore della connessione.
    @Published var color: String?
    /// Finestra in cui è stata staccata la scheda.
    @Published var detachedWindow: NSWindow?
    var detachedDelegate: NSObject?

    init(connID: UInt64, title: String) {
        self.connID = connID
        self.title = title
    }

    var hostView: NSView { NSView() }
    func close() {}
    func reconnect() {}
    func focus() { hostView.window?.makeFirstResponder(hostView) }
}

/// Riceve gli eventi dal thread di rete e li porta sul thread principale.
private final class Relay {
    weak var tab: RemoteTab?
    init(_ t: RemoteTab) { tab = t }
}

private let remoteCallback: omnix_remote_cb = { ctx, event, text in
    guard let ctx else { return }
    let relay = Unmanaged<Relay>.fromOpaque(ctx).takeUnretainedValue()
    let s = text.map { String(cString: $0) } ?? ""
    DispatchQueue.main.async { relay.tab?.on(event, s) }
}

@MainActor
final class RemoteTab: SessionTab {
    enum Phase: Equatable {
        case connecting(String)
        case connected
        case closed(String)
    }

    let proto: Proto
    let view = RemoteView()
    @Published var phase: Phase = .connecting("")
    private var handle: OpaquePointer?
    private var relay: Unmanaged<Relay>?
    private var started = false
    private var lastPasteboard = NSPasteboard.general.changeCount
    /// Appunti RDP: il modulo nativo va interrogato dal thread principale.
    private var pollTimer: Timer?
    /// Riconnessione automatica (RDP caduta, es. riavvio della VM), come su Windows: un tentativo
    /// ogni 15 secondi per al massimo 15 minuti. `retryIn` = secondi al prossimo tentativo.
    @Published var retryIn: Int?
    private var wasConnected = false
    private var retryUntil: Date?
    private var retryAt: Date?
    private var retryTimer: Timer?
    private static let retryEvery: TimeInterval = 15
    private static let retryFor: TimeInterval = 15 * 60

    static func setting(_ key: String) -> Bool {
        if case .success(let s) = Core.action("settings.get") { return s[key] as? Bool ?? false }
        return false
    }

    /// Ferma i tentativi automatici (connessione riuscita, scheda chiusa, «Interrompi»).
    func stopRetry() {
        retryTimer?.invalidate()
        retryTimer = nil
        retryUntil = nil
        retryAt = nil
        retryIn = nil
    }

    private func scheduleRetry() {
        let now = Date()
        if retryUntil == nil { retryUntil = now.addingTimeInterval(Self.retryFor) }
        guard let until = retryUntil, now < until else {
            stopRetry()
            if case .closed(let why) = phase {
                phase = .closed(why + L("\n\nRiconnessione automatica interrotta dopo 15 minuti.", "\n\nAutomatic reconnection stopped after 15 minutes."))
            }
            return
        }
        retryAt = now.addingTimeInterval(Self.retryEvery)
        retryIn = Int(Self.retryEvery)
        retryTimer?.invalidate()
        retryTimer = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self, let at = self.retryAt else { return }
                let left = Int(at.timeIntervalSinceNow.rounded(.up))
                if left <= 0 {
                    self.retryTimer?.invalidate()
                    self.retryTimer = nil
                    self.retryIn = nil
                    self.connect()
                } else {
                    self.retryIn = left
                }
            }
        }
    }

    /// «Riconnetti ora» durante i tentativi automatici.
    func retryNow() {
        retryTimer?.invalidate()
        retryTimer = nil
        retryIn = nil
        connect()
    }

    init(connID: UInt64, proto: Proto, title: String) {
        self.proto = proto
        super.init(connID: connID, title: title)
        view.tab = self
    }

    override var hostView: NSView { view }

    /// Prima connessione: quando la vista ha una dimensione (RDP chiede quella del desktop).
    func startIfNeeded() {
        guard !started, view.bounds.width > 10 else { return }
        started = true
        connect()
    }

    func connect(user: String? = nil, password: String? = nil, save: Bool = false) {
        disconnect()
        phase = .connecting(L("Connessione…", "Connecting…"))
        running = true
        let px = view.pixelSize
        var spec: [String: Any] = ["id": connID, "width": px.w, "height": px.h, "scale": px.scale,
                                   "keyboard_layout": RemoteTab.keyboardLayoutID()]
        if let user { spec["user"] = user }
        if let password { spec["password"] = password; spec["save"] = save }
        let json = (try? JSONSerialization.data(withJSONObject: spec)).flatMap { String(data: $0, encoding: .utf8) } ?? "{}"
        let r = Unmanaged.passRetained(Relay(self))
        relay = r
        handle = omnix_remote_open(json, remoteCallback, r.toOpaque())
        view.handle = handle
        if proto == .rdp {
            pollTimer = Timer.scheduledTimer(withTimeInterval: 0.15, repeats: true) { [weak self] _ in
                MainActor.assumeIsolated {
                    if let h = self?.handle { omnix_remote_poll(h) }
                }
            }
        }
    }

    private func disconnect() {
        pollTimer?.invalidate()
        pollTimer = nil
        if let h = handle {
            omnix_remote_close(h)
        }
        handle = nil
        view.handle = nil
        relay?.release()
        relay = nil
    }

    override func close() {
        stopRetry()
        disconnect()
    }

    override func reconnect() {
        if case .connected = phase { return }
        connect()
    }

    /// Layout di tastiera del Mac come identificativo Windows (KLID), così il server RDP
    /// interpreta gli scancode come il Mac. 0 = lascia decidere al server.
    static func keyboardLayoutID() -> Int {
        guard let src = TISCopyCurrentKeyboardLayoutInputSource()?.takeRetainedValue(),
              let p = TISGetInputSourceProperty(src, kTISPropertyInputSourceID) else { return 0 }
        let id = (Unmanaged<CFString>.fromOpaque(p).takeUnretainedValue() as String).lowercased()
        let name = id.replacingOccurrences(of: "com.apple.keylayout.", with: "")
        let table: [(String, Int)] = [
            ("italian", 0x410), ("swissgerman", 0x807), ("swissfrench", 0x100C), ("german", 0x407), ("austrian", 0x407),
            ("french", 0x40C), ("belgian", 0x80C), ("spanish", 0x40A), ("portuguese", 0x816), ("brazilian", 0x416),
            ("british", 0x809), ("irish", 0x1809), ("dutch", 0x413), ("danish", 0x406), ("norwegian", 0x414),
            ("swedish", 0x41D), ("finnish", 0x40B), ("polish", 0x415), ("czech", 0x405), ("hungarian", 0x40E),
            ("russian", 0x419), ("greek", 0x408), ("turkish", 0x41F), ("canadian", 0x1009), ("usinternational", 0x20409),
            ("us", 0x409), ("abc", 0x409),
        ]
        for (k, v) in table where name.hasPrefix(k) { return v }
        return 0
    }

    func ctrlAltDel() { if let h = handle { omnix_remote_ctrl_alt_del(h) } }

    /// File trascinati sulla sessione RDP (come su Windows): vanno negli appunti come "copia file"
    /// (il canale appunti di RDP trasferisce anche i file) e si incollano dove sono stati
    /// rilasciati, con un clic e Ctrl+V nella sessione remota.
    func dropFiles(_ urls: [URL], at point: (UInt32, UInt32)) {
        guard let h = handle, proto == .rdp, !urls.isEmpty else { return }
        let model = AppModel.shared
        guard case .connected = phase else {
            model?.errorText = L("Sessione RDP non connessa: impossibile copiare i file.", "The RDP session is not connected: cannot copy files.")
            return
        }
        if case .success(let v) = Core.action("conn.get", ["id": connID]), ((v["connection"] as? [String: Any])?["redirect_clipboard"] as? Bool) == false {
            model?.errorText = L("Per copiare file serve la redirezione degli appunti: attivala nelle proprietà della connessione (Risorse locali) e riconnettiti.",
                                 "Copying files requires clipboard redirection: turn it on in the connection properties (Local resources) and reconnect.")
            return
        }
        let pb = NSPasteboard.general
        pb.clearContents()
        guard pb.writeObjects(urls as [NSURL]) else {
            model?.errorText = L("Impossibile mettere i file negli appunti.", "Could not put the files on the clipboard.")
            return
        }
        lastPasteboard = pb.changeCount
        // Il modulo appunti si accorge del cambio e annuncia i file al desktop remoto.
        omnix_remote_poll(h)
        let what = urls.count == 1 ? L("1 file", "1 file") : L("\(urls.count) file", "\(urls.count) files")
        // Impostazioni › «Incolla subito i file trascinati» spenta: solo negli appunti.
        if Self.setting("rdp_drop_manual") {
            model?.notify(L("\(what) pronti: premi Ctrl+V nella sessione remota (Esplora file o desktop) per incollarli.",
                            "\(what) ready: press Ctrl+V in the remote session (File Explorer or desktop) to paste."))
            return
        }
        NSApp.activate(ignoringOtherApps: true)
        view.window?.makeKeyAndOrderFront(nil)
        view.window?.makeFirstResponder(view)
        model?.notify(L("\(what): copia nella sessione remota (incollati dove li hai rilasciati). Se non parte, premi Ctrl+V nella cartella remota.",
                        "\(what): copying to the remote session (pasted where you dropped them). If it does not start, press Ctrl+V in the remote folder."))
        // Si lascia il tempo al desktop remoto di ricevere l'elenco dei formati, poi clic e Ctrl+V.
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.5) { [weak self] in
            guard let self, let h = self.handle else { return }
            let (x, y) = point
            omnix_remote_pointer(h, x, y, 0)
            omnix_remote_pointer(h, x, y, 1)
            omnix_remote_pointer(h, x, y, 0)
            let ctrl = UInt16(kVK_Control), v = UInt16(kVK_ANSI_V)
            omnix_remote_key(h, ctrl, true, "", "")
            omnix_remote_key(h, v, true, "", "v")
            omnix_remote_key(h, v, false, "", "")
            omnix_remote_key(h, ctrl, false, "", "")
        }
    }

    /// Appunti del Mac verso il desktop remoto, se sono cambiati.
    func syncPasteboard() {
        let pb = NSPasteboard.general
        guard let h = handle, pb.changeCount != lastPasteboard else { return }
        lastPasteboard = pb.changeCount
        if let s = pb.string(forType: .string) { omnix_remote_paste(h, s) }
    }

    fileprivate func on(_ event: Int32, _ text: String) {
        guard handle != nil else { return }
        switch Int(event) {
        case OMNIX_EV_CONNECTED:
            phase = .connected
            running = true
            wasConnected = true
            stopRetry()
            syncPasteboard()
            view.window?.makeFirstResponder(view)
        case OMNIX_EV_FRAME:
            view.refresh()
        case OMNIX_EV_STATUS:
            if case .connected = phase {} else { phase = .connecting(text) }
        case OMNIX_EV_CERT:
            askCertificate(text)
        case OMNIX_EV_CLIPBOARD:
            let pb = NSPasteboard.general
            pb.clearContents()
            pb.setString(text, forType: .string)
            lastPasteboard = pb.changeCount
        case OMNIX_EV_NEED_PASSWORD, OMNIX_EV_WRONG_PASSWORD,
             OMNIX_EV_NEED_LOGIN, OMNIX_EV_WRONG_LOGIN:
            let wrong = event == Int32(OMNIX_EV_WRONG_PASSWORD) || event == Int32(OMNIX_EV_WRONG_LOGIN)
            let login = event == Int32(OMNIX_EV_NEED_LOGIN) || event == Int32(OMNIX_EV_WRONG_LOGIN)
            disconnect()
            askCredentials(wrong: wrong, login: login, detail: text)
        default: // chiusa (OMNIX_EV_ENDED: terminata dal desktop remoto, niente nuovi tentativi)
            running = false
            phase = .closed(text.isEmpty ? L("Connessione chiusa.", "Connection closed.") : text)
            disconnect()
            let userEnded = event == Int32(OMNIX_EV_ENDED) && retryUntil == nil
            if proto == .rdp, !userEnded, wasConnected || retryUntil != nil, !Self.setting("rdp_no_retry") {
                scheduleRetry()
            } else {
                stopRetry()
            }
        }
    }

    /// Certificato del server non valido per il sistema (autofirmato, nome diverso) o cambiato:
    /// si mostra l'impronta e si chiede se proseguire, come il Desktop remoto di Windows.
    private func askCertificate(_ json: String) {
        let info = (try? JSONSerialization.jsonObject(with: Data(json.utf8))) as? [String: Any] ?? [:]
        let host = info["host"] as? String ?? title
        let changed = info["changed"] as? Bool ?? false
        let alert = NSAlert()
        alert.alertStyle = changed ? .critical : .warning
        alert.messageText = changed
            ? L("Il certificato di «\(host)» è CAMBIATO", "The certificate of \"\(host)\" has CHANGED")
            : L("Il certificato di «\(host)» non è verificabile", "The certificate of \"\(host)\" cannot be verified")
        var text = changed
            ? L("È diverso da quello accettato in precedenza: può essere stato rinnovato, oppure qualcuno si sta mettendo in mezzo.",
                "It differs from the one accepted before: it may have been renewed, or someone may be intercepting the connection.")
            : L("È normale per i server con un certificato autofirmato. Prosegui solo se ti aspetti questo server.",
                "This is normal for servers with a self-signed certificate. Continue only if you expect this server.")
        text += "\n\n" + L("Impronta SHA-256:", "SHA-256 fingerprint:") + "\n" + (info["fingerprint"] as? String ?? "")
        if let r = info["reason"] as? String, !r.isEmpty { text += "\n\n" + r }
        alert.informativeText = text
        alert.addButton(withTitle: L("Connetti e ricorda", "Connect and remember"))
        alert.addButton(withTitle: L("Connetti solo questa volta", "Connect this time only"))
        alert.addButton(withTitle: L("Annulla", "Cancel"))
        let done: (NSApplication.ModalResponse) -> Void = { [weak self] r in
            guard let self, let h = self.handle else { return }
            omnix_remote_cert(h, r != .alertThirdButtonReturn, r == .alertFirstButtonReturn)
        }
        if let w = view.window { alert.beginSheetModal(for: w, completionHandler: done) } else { done(alert.runModal()) }
    }

    /// Chiede utente (se serve) e password, poi riprova.
    private func askCredentials(wrong: Bool, login: Bool, detail: String) {
        let conn = Core.load().connections?.first { $0.id == connID }
        let alert = NSAlert()
        alert.messageText = wrong ? L("Credenziali rifiutate", "Credentials rejected") : L("Accesso a \(title)", "Sign in to \(title)")
        var info = login
            ? (proto == .rdp ? L("Utente e password per il desktop remoto.", "Username and password for the remote desktop.")
                             : L("Il server (Condivisione schermo di macOS) chiede utente e password dell'account.",
                                 "The server (macOS Screen Sharing) asks for the account username and password."))
            : L("Il server chiede la password VNC.", "The server asks for the VNC password.")
        if wrong, !detail.isEmpty { info += "\n\n" + detail }
        alert.informativeText = info
        alert.addButton(withTitle: L("Connetti", "Connect"))
        alert.addButton(withTitle: L("Annulla", "Cancel"))

        let stack = NSStackView()
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 8
        let user = NSTextField(string: conn.map { $0.domain.isEmpty ? $0.username : "\($0.domain)\\\($0.username)" } ?? "")
        user.placeholderString = proto == .rdp ? L("utente o DOMINIO\\utente", "user or DOMAIN\\user") : L("utente", "user")
        let pw = NSSecureTextField(string: "")
        pw.placeholderString = L("password", "password")
        let save = NSButton(checkboxWithTitle: L("Salva nel Portachiavi", "Save in Keychain"), target: nil, action: nil)
        // La password propria si salva solo se la connessione non usa una credenziale condivisa.
        save.isEnabled = (conn?.credential ?? "").isEmpty
        for f in [user, pw] { f.frame.size.width = 280; f.widthAnchor.constraint(equalToConstant: 280).isActive = true }
        if login { stack.addArrangedSubview(user) }
        stack.addArrangedSubview(pw)
        stack.addArrangedSubview(save)
        stack.frame = NSRect(x: 0, y: 0, width: 280, height: login ? 86 : 56)
        alert.accessoryView = stack
        alert.window.initialFirstResponder = login && user.stringValue.isEmpty ? user : pw

        let done: (NSApplication.ModalResponse) -> Void = { [weak self] r in
            guard let self else { return }
            guard r == .alertFirstButtonReturn else {
                self.running = false
                self.phase = .closed(L("Accesso annullato.", "Sign-in cancelled."))
                return
            }
            let u = login ? user.stringValue.trimmingCharacters(in: .whitespaces) : nil
            let doSave = save.state == .on && save.isEnabled
            if doSave, let u, !u.isEmpty {
                var fields: [String: Any] = ["id": self.connID]
                if let (d, n) = u.splitDomain { fields["domain"] = d; fields["username"] = n } else { fields["username"] = u }
                _ = Core.save(fields)
            }
            self.connect(user: u, password: pw.stringValue, save: doSave)
        }
        if let w = view.window { alert.beginSheetModal(for: w, completionHandler: done) } else { done(alert.runModal()) }
    }
}

private extension String {
    /// "DOMINIO\utente" → (dominio, utente).
    var splitDomain: (String, String)? {
        guard let i = firstIndex(of: "\\") else { return nil }
        return (String(self[..<i]), String(self[index(after: i)...]))
    }
}

// MARK: - vista dello schermo remoto

@MainActor
final class RemoteView: NSView {
    weak var tab: RemoteTab?
    var handle: OpaquePointer?
    private var buffer = [UInt8]()
    private var fbSize = (w: 0, h: 0)
    private var buttons: UInt8 = 0
    private var scrollAcc = (x: CGFloat(0), y: CGFloat(0))
    private var resizeWork: DispatchWorkItem?
    private var lastRequested = (w: 0, h: 0)

    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
        layer?.backgroundColor = NSColor.black.cgColor
        layer?.contentsGravity = .resizeAspect
        layer?.magnificationFilter = .linear
        layer?.minificationFilter = .trilinear
        registerForDraggedTypes([.fileURL])
    }

    // MARK: trascinamento di file (RDP)

    private func droppedURLs(_ info: NSDraggingInfo) -> [URL] {
        info.draggingPasteboard.readObjects(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL] ?? []
    }

    override func draggingEntered(_ sender: NSDraggingInfo) -> NSDragOperation {
        guard let t = tab, t.proto == .rdp, case .connected = t.phase, !droppedURLs(sender).isEmpty else { return [] }
        return .copy
    }

    override func draggingUpdated(_ sender: NSDraggingInfo) -> NSDragOperation { draggingEntered(sender) }

    override func performDragOperation(_ sender: NSDraggingInfo) -> Bool {
        let urls = droppedURLs(sender)
        guard let t = tab, !urls.isEmpty else { return false }
        t.dropFiles(urls, at: remotePoint(convert(sender.draggingLocation, from: nil)))
        return true
    }

    required init?(coder: NSCoder) { fatalError() }

    override var isFlipped: Bool { true }
    override var acceptsFirstResponder: Bool { true }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

    /// Dimensione in pixel del display (Retina: il desktop remoto usa la scala 200%).
    var pixelSize: (w: Int, h: Int, scale: Int) {
        let s = window?.backingScaleFactor ?? NSScreen.main?.backingScaleFactor ?? 2
        return (Int(bounds.width * s), Int(bounds.height * s), Int(s * 100))
    }

    override func layout() {
        super.layout()
        tab?.startIfNeeded()
        scheduleResize()
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        tab?.startIfNeeded()
    }

    private func scheduleResize() {
        guard tab?.proto == .rdp, handle != nil else { return }
        resizeWork?.cancel()
        let work = DispatchWorkItem { [weak self] in
            guard let self, let h = self.handle else { return }
            let px = self.pixelSize
            guard px.w != self.lastRequested.w || px.h != self.lastRequested.h else { return }
            self.lastRequested = (px.w, px.h)
            omnix_remote_resize(h, UInt32(px.w), UInt32(px.h), UInt32(px.scale))
        }
        resizeWork = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.4, execute: work)
    }

    /// Nuovo fotogramma: copia l'immagine da Rust e la mostra.
    func refresh() {
        guard let h = handle else { return }
        var w: UInt32 = 0, hh: UInt32 = 0
        _ = omnix_remote_frame(h, nil, 0, &w, &hh)
        let n = Int(w) * Int(hh) * 4
        guard n > 0 else { return }
        if buffer.count != n { buffer = [UInt8](repeating: 0, count: n) }
        let ok = buffer.withUnsafeMutableBufferPointer { omnix_remote_frame(h, $0.baseAddress, n, &w, &hh) }
        guard ok, Int(w) * Int(hh) * 4 == n else { return }
        fbSize = (Int(w), Int(hh))
        let data = Data(buffer) as CFData
        guard let provider = CGDataProvider(data: data),
              let img = CGImage(width: Int(w), height: Int(hh), bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: Int(w) * 4,
                                space: CGColorSpace(name: CGColorSpace.sRGB)!,
                                bitmapInfo: CGBitmapInfo(rawValue: CGBitmapInfo.byteOrder32Little.rawValue | CGImageAlphaInfo.noneSkipFirst.rawValue),
                                provider: provider, decode: nil, shouldInterpolate: true, intent: .defaultIntent)
        else { return }
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        layer?.contents = img
        CATransaction.commit()
    }

    // MARK: mouse

    /// Rettangolo occupato dall'immagine (proporzioni mantenute).
    private var imageRect: NSRect {
        guard fbSize.w > 0, fbSize.h > 0 else { return bounds }
        let s = min(bounds.width / CGFloat(fbSize.w), bounds.height / CGFloat(fbSize.h))
        let w = CGFloat(fbSize.w) * s, h = CGFloat(fbSize.h) * s
        return NSRect(x: (bounds.width - w) / 2, y: (bounds.height - h) / 2, width: w, height: h)
    }

    private func remotePoint(_ e: NSEvent) -> (UInt32, UInt32) {
        remotePoint(convert(e.locationInWindow, from: nil))
    }

    /// Punto della vista → pixel del desktop remoto.
    private func remotePoint(_ p: NSPoint) -> (UInt32, UInt32) {
        let r = imageRect
        guard r.width > 0, fbSize.w > 0 else { return (0, 0) }
        let x = ((p.x - r.minX) / r.width * CGFloat(fbSize.w)).clamped(0, CGFloat(fbSize.w - 1))
        let y = ((p.y - r.minY) / r.height * CGFloat(fbSize.h)).clamped(0, CGFloat(fbSize.h - 1))
        return (UInt32(x), UInt32(y))
    }

    private func sendPointer(_ e: NSEvent) {
        guard let h = handle else { return }
        let (x, y) = remotePoint(e)
        omnix_remote_pointer(h, x, y, buttons)
    }

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        trackingAreas.forEach(removeTrackingArea)
        addTrackingArea(NSTrackingArea(rect: bounds, options: [.mouseMoved, .activeInKeyWindow, .inVisibleRect], owner: self))
    }

    override func mouseDown(with e: NSEvent) {
        window?.makeFirstResponder(self)
        // Ctrl+clic = clic destro, come sul Mac.
        buttons |= e.modifierFlags.contains(.control) ? 4 : 1
        sendPointer(e)
    }
    override func mouseUp(with e: NSEvent) { buttons &= ~5; sendPointer(e) }
    override func rightMouseDown(with e: NSEvent) { window?.makeFirstResponder(self); buttons |= 4; sendPointer(e) }
    override func rightMouseUp(with e: NSEvent) { buttons &= ~4; sendPointer(e) }
    override func otherMouseDown(with e: NSEvent) { buttons |= 2; sendPointer(e) }
    override func otherMouseUp(with e: NSEvent) { buttons &= ~2; sendPointer(e) }
    override func mouseMoved(with e: NSEvent) { sendPointer(e) }
    override func mouseDragged(with e: NSEvent) { sendPointer(e) }
    override func rightMouseDragged(with e: NSEvent) { sendPointer(e) }
    override func otherMouseDragged(with e: NSEvent) { sendPointer(e) }

    override func scrollWheel(with e: NSEvent) {
        guard let h = handle else { return }
        // Trackpad: delta continui, sommati fino a uno scatto (circa 10 punti).
        let step: CGFloat = e.hasPreciseScrollingDeltas ? 10 : 1
        scrollAcc.y += e.scrollingDeltaY
        scrollAcc.x += e.scrollingDeltaX
        let dy = Int32((scrollAcc.y / step).rounded(.towardZero))
        let dx = Int32((scrollAcc.x / step).rounded(.towardZero))
        scrollAcc.y -= CGFloat(dy) * step
        scrollAcc.x -= CGFloat(dx) * step
        guard dy != 0 || dx != 0 else { return }
        let (x, y) = remotePoint(e)
        omnix_remote_scroll(h, x, y, buttons, dy, -dx)
    }

    // MARK: tastiera

    /// Codice del tasto; sulle tastiere ISO (italiana) § e < sono scambiati rispetto ad ANSI.
    private func macKey(_ e: NSEvent) -> UInt16 {
        let iso = KBGetLayoutType(Int16(LMGetKbdType())) == kKeyboardISO
        guard iso else { return e.keyCode }
        switch Int(e.keyCode) {
        case kVK_ISO_Section: return UInt16(kVK_ANSI_Grave)
        case kVK_ANSI_Grave: return UInt16(kVK_ISO_Section)
        default: return e.keyCode
        }
    }

    override func keyDown(with e: NSEvent) {
        guard let h = handle else { return }
        omnix_remote_key(h, macKey(e), true, e.characters ?? "", e.charactersIgnoringModifiers ?? "")
    }

    override func keyUp(with e: NSEvent) {
        guard let h = handle else { return }
        omnix_remote_key(h, macKey(e), false, "", "")
    }

    override func flagsChanged(with e: NSEvent) {
        guard let h = handle else { return }
        let raw = e.modifierFlags.rawValue
        // Bit dei singoli tasti (sinistro/destro), da IOKit (NX_DEVICE*KEYMASK).
        let masks: [Int: UInt] = [kVK_Shift: 0x02, kVK_RightShift: 0x04, kVK_Control: 0x01, kVK_RightControl: 0x2000,
                                  kVK_Option: 0x20, kVK_RightOption: 0x40, kVK_Command: 0x08, kVK_RightCommand: 0x10]
        if Int(e.keyCode) == kVK_CapsLock {
            // Bloc Maiusc: un cambio = pressione e rilascio.
            omnix_remote_key(h, e.keyCode, true, "", "")
            omnix_remote_key(h, e.keyCode, false, "", "")
            return
        }
        guard let m = masks[Int(e.keyCode)] else { return }
        omnix_remote_key(h, e.keyCode, raw & m != 0, "", "")
    }

    override func becomeFirstResponder() -> Bool {
        tab?.syncPasteboard()
        return true
    }

    override func resignFirstResponder() -> Bool {
        if let h = handle { omnix_remote_release_all(h) }
        buttons = 0
        return true
    }
}

private extension CGFloat {
    func clamped(_ lo: CGFloat, _ hi: CGFloat) -> CGFloat { Swift.min(Swift.max(self, lo), hi) }
}

// MARK: - SwiftUI

struct RemoteTabView: View {
    @ObservedObject var tab: RemoteTab

    var body: some View {
        ZStack {
            SessionHost(view: tab.view)
            switch tab.phase {
            case .connected:
                EmptyView()
            case .connecting(let s):
                VStack(spacing: 12) {
                    ProgressView()
                    Text(s.isEmpty ? L("Connessione…", "Connecting…") : s).foregroundStyle(.secondary)
                }
                .padding(24)
                .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 12))
            case .closed(let why):
                VStack(spacing: 12) {
                    Image(systemName: "bolt.horizontal.circle").font(.system(size: 30)).foregroundStyle(.secondary)
                    Text(why).multilineTextAlignment(.center).textSelection(.enabled).frame(maxWidth: 420)
                    if let n = tab.retryIn {
                        Text(L("Riconnessione automatica tra \(n) s…", "Reconnecting automatically in \(n) s…")).foregroundStyle(.secondary)
                        HStack {
                            Button(L("Interrompi", "Stop")) { tab.stopRetry() }
                            Button(L("Riconnetti ora", "Reconnect now")) { tab.retryNow() }.keyboardShortcut(.defaultAction)
                        }
                    } else {
                        Button(L("Riconnetti", "Reconnect")) { tab.connect() }.keyboardShortcut(.defaultAction)
                    }
                }
                .padding(24)
                .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 12))
            }
        }
    }
}

/// Ospita la vista di una sessione. La vista sta in un contenitore: così può passare da una
/// finestra all'altra (scheda staccata e riattaccata) senza che SwiftUI la tolga dalla nuova.
struct SessionHost: NSViewRepresentable {
    let view: NSView
    func makeNSView(context: Context) -> NSView {
        let box = NSView()
        adopt(box)
        DispatchQueue.main.async { view.window?.makeFirstResponder(view) }
        return box
    }
    func updateNSView(_ box: NSView, context: Context) {
        if view.superview == nil { adopt(box) }
    }
    private func adopt(_ box: NSView) {
        view.removeFromSuperview()
        view.frame = box.bounds
        view.autoresizingMask = [.width, .height]
        box.addSubview(view)
    }
}
