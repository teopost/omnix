// Icone di Omnix come su Windows: stessi glifi (Segoe Fluent Icons lì, il simbolo SF più vicino
// qui: il font Microsoft non si può distribuire), stessi colori (src/theme.rs), glifi semplici
// colorati senza riquadro. VMware e 1Password sono disegnati a mano come in src/gfx.rs.
// Condiviso tra l'app Mac e quella per iPad.
import SwiftUI

/// Glifi usati da Omnix per Windows (src/gfx.rs `glyph`, omnix_core::look::ICONS).
enum Glyph: Equatable {
    case monitor        // E7F4: RDP, icona "monitor"
    case vnc            // E8AF: VNC
    case terminal       // E756: SSH, icona "terminal"
    case localTerm      // E943: terminale locale (</>)
    case folder         // E8B7
    case folderOpen     // E838
    case grid           // F0E2: spazi di lavoro
    case history        // E81C: ultima sessione
    case star           // E734
    case starFill       // E735: sezione Preferiti
    case globe          // E774: sezione Connessioni, icona "globe"
    case network        // E839: gateway SSH, icona "network"
    case key            // E8D7: credenziali
    case person         // E77B
    case bolt           // E945: automatica, icona "lightning"
    case play           // E768
    case server         // E977
    case database       // EE94
    case cloud          // E753
    case home           // E80F
    case work           // E821
    case people         // E716
    case lab            // EC7A
    case shield         // EA18
    case warning        // E7BA
    case vmware         // disegnato
    case onePassword    // disegnato

    /// Simbolo SF corrispondente (nil per quelli disegnati).
    var sf: String? {
        switch self {
        case .monitor: "display"
        case .vnc: "display.2"
        case .terminal: "terminal"
        case .localTerm: "chevron.left.forwardslash.chevron.right"
        case .folder: "folder"
        case .folderOpen: "folder"
        case .grid: "square.grid.2x2"
        case .history: "clock.arrow.circlepath"
        case .star: "star"
        case .starFill: "star.fill"
        case .globe: "globe"
        case .network: "point.3.filled.connected.trianglepath.dotted"
        case .key: "key"
        case .person: "person"
        case .bolt: "bolt"
        case .play: "play"
        case .server: "server.rack"
        case .database: "cylinder.split.1x2"
        case .cloud: "cloud"
        case .home: "house"
        case .work: "briefcase"
        case .people: "person.2"
        case .lab: "wrench.and.screwdriver"
        case .shield: "shield"
        case .warning: "exclamationmark.triangle"
        case .vmware, .onePassword: nil
        }
    }

    /// Simbolo da usare nei menu (Label): i disegnati hanno un sostituto.
    var menuSymbol: String { sf ?? (self == .vmware ? "square.stack" : "lock.circle") }

    /// Icona scelta dall'utente (chiave di look::ICONS).
    static func icon(_ key: String?) -> Glyph? {
        switch key ?? "" {
        case "monitor": .monitor
        case "terminal": .terminal
        case "server": .server
        case "database": .database
        case "network": .network
        case "cloud": .cloud
        case "vmware": .vmware
        case "globe": .globe
        case "home": .home
        case "work": .work
        case "people": .people
        case "lightning": .bolt
        case "lab": .lab
        case "shield": .shield
        case "key": .key
        case "star": .star
        case "warning": .warning
        case "folder": .folder
        default: nil
        }
    }
}

extension Proto {
    /// Glifo del protocollo, come su Windows (proto_glyph).
    var glyph: Glyph {
        switch self {
        case .rdp: .monitor
        case .ssh: .terminal
        case .vnc: .vnc
        case .local: .localTerm
        }
    }

    /// Colore del protocollo (palette di Windows).
    var tint: Color { WinPalette.proto(self) }
}

/// Colori di Omnix per Windows (src/theme.rs), chiari e scuri.
enum WinPalette {
    static func dynamic(light: UInt32, dark: UInt32) -> Color {
        #if os(macOS)
        Color(nsColor: NSColor(name: nil) { a in
            let v = a.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua ? dark : light
            return NSColor(srgbRed: CGFloat((v >> 16) & 0xFF) / 255, green: CGFloat((v >> 8) & 0xFF) / 255, blue: CGFloat(v & 0xFF) / 255, alpha: 1)
        })
        #else
        Color(uiColor: UIColor { t in
            let v = t.userInterfaceStyle == .dark ? dark : light
            return UIColor(red: CGFloat((v >> 16) & 0xFF) / 255, green: CGFloat((v >> 8) & 0xFF) / 255, blue: CGFloat(v & 0xFF) / 255, alpha: 1)
        })
        #endif
    }

    static let accent = dynamic(light: 0x2463EB, dark: 0x4C8DFF)
    static let rdp = dynamic(light: 0x2463EB, dark: 0x4C8DFF)
    static let ssh = dynamic(light: 0x169C49, dark: 0x36C47C)
    static let vnc = dynamic(light: 0x8E4EC6, dark: 0xB07CF0)
    static let local = dynamic(light: 0xB86E00, dark: 0xF0A23C)
    static let folder = dynamic(light: 0xD6981C, dark: 0xE9B44C)
    static let textDim = dynamic(light: 0x5C5C68, dark: 0xA0A0AA)
    static let textFaint = dynamic(light: 0x9A9AA6, dark: 0x6C6C76)
    static let star = Color(red: 0xD6 / 255, green: 0x9E / 255, blue: 0)

    static func proto(_ p: Proto) -> Color {
        switch p {
        case .rdp: rdp
        case .ssh: ssh
        case .vnc: vnc
        case .local: local
        }
    }

    /// Colore da "#RRGGBB" (colori scelti dall'utente, look::COLORS).
    static func hex(_ s: String?) -> Color? {
        guard let h = s?.trimmingCharacters(in: CharacterSet(charactersIn: "#")), h.count == 6, let v = UInt32(h, radix: 16) else { return nil }
        return Color(red: Double((v >> 16) & 0xFF) / 255, green: Double((v >> 8) & 0xFF) / 255, blue: Double(v & 0xFF) / 255)
    }
}

/// Un glifo colorato, grande `size` punti (come `Painter::icon` su Windows).
struct GlyphView: View {
    let glyph: Glyph
    var color: SwiftUI.Color = WinPalette.textDim
    var size: CGFloat = 15

    var body: some View {
        Group {
            switch glyph {
            case .vmware:
                // Tre quadrati arrotondati sovrapposti in diagonale.
                Canvas { ctx, sz in
                    let s = min(sz.width, sz.height)
                    let side = s * 0.62, step = (s - side) / 2, w = max(s * 0.1, 1.2)
                    for i in 0..<3 {
                        let o = step * CGFloat(i)
                        ctx.stroke(Path(roundedRect: CGRect(x: o + w / 2, y: o + w / 2, width: side - w, height: side - w), cornerRadius: s * 0.08),
                                   with: .color(color), lineWidth: w)
                    }
                }
            case .onePassword:
                // Anello con la barra verticale al centro.
                Canvas { ctx, sz in
                    let s = min(sz.width, sz.height)
                    let w = max(s * 0.11, 1.2)
                    ctx.stroke(Path(ellipseIn: CGRect(x: w / 2, y: w / 2, width: s - w, height: s - w)), with: .color(color), lineWidth: w)
                    let bw = max(s * 0.17, 2)
                    ctx.fill(Path(roundedRect: CGRect(x: (s - bw) / 2, y: s * 0.25, width: bw, height: s * 0.5), cornerRadius: bw / 2), with: .color(color))
                }
            default:
                Image(systemName: glyph.sf ?? "questionmark")
                    .font(.system(size: size * 0.92, weight: .regular))
                    .foregroundStyle(color)
            }
        }
        .frame(width: size + 3, height: size + 3)
    }
}

extension Conn {
    /// Glifo della connessione: icona scelta (o dalle regole, già risolta nel campo) o del protocollo.
    var glyph: Glyph { Glyph.icon(icon) ?? self.protocol.glyph }
    /// Colore: quello della connessione (o delle regole), altrimenti del protocollo.
    /// VM di vCenter spenta o sospesa: icona grigia (come su Windows).
    var isOff: Bool { vm.map { !$0.on } ?? false }
    var glyphColor: Color { isOff ? WinPalette.textFaint : (WinPalette.hex(color) ?? self.protocol.tint) }
}

// MARK: - immagini per menu ed elenchi (anche i glifi disegnati a mano)

extension Glyph {
    /// Immagine del glifo per menu e Picker: simbolo SF, oppure VMware / 1Password disegnati
    /// come nell'albero (immagine "template": prende il colore del menu).
    var image: Image {
        if let sf { return Image(systemName: sf) }
        let side: CGFloat = 16
        #if os(macOS)
        let img = NSImage(size: NSSize(width: side, height: side), flipped: true) { _ in
            if let ctx = NSGraphicsContext.current?.cgContext { self.draw(in: ctx, side: side) }
            return true
        }
        img.isTemplate = true
        return Image(nsImage: img)
        #else
        let img = UIGraphicsImageRenderer(size: CGSize(width: side, height: side)).image { r in self.draw(in: r.cgContext, side: side) }
        return Image(uiImage: img.withRenderingMode(.alwaysTemplate))
        #endif
    }

    /// Stesso disegno di `GlyphView` (e di src/gfx.rs su Windows), in nero.
    fileprivate func draw(in ctx: CGContext, side s: CGFloat) {
        ctx.setStrokeColor(CGColor(gray: 0, alpha: 1))
        ctx.setFillColor(CGColor(gray: 0, alpha: 1))
        switch self {
        case .vmware:
            let inner = s * 0.86, pad = (s - inner) / 2
            let side = inner * 0.62, step = (inner - side) / 2, w = max(inner * 0.1, 1.2)
            ctx.setLineWidth(w)
            for i in 0..<3 {
                let o = pad + step * CGFloat(i)
                ctx.addPath(CGPath(roundedRect: CGRect(x: o + w / 2, y: o + w / 2, width: side - w, height: side - w),
                                   cornerWidth: inner * 0.08, cornerHeight: inner * 0.08, transform: nil))
                ctx.strokePath()
            }
        case .onePassword:
            let inner = s * 0.86, pad = (s - inner) / 2
            let w = max(inner * 0.11, 1.2)
            ctx.setLineWidth(w)
            ctx.strokeEllipse(in: CGRect(x: pad + w / 2, y: pad + w / 2, width: inner - w, height: inner - w))
            let bw = max(inner * 0.17, 2)
            ctx.addPath(CGPath(roundedRect: CGRect(x: pad + (inner - bw) / 2, y: pad + inner * 0.25, width: bw, height: inner * 0.5),
                               cornerWidth: bw / 2, cornerHeight: bw / 2, transform: nil))
            ctx.fillPath()
        default:
            break
        }
    }
}

/// Voce con l'icona di Omnix (chiave di look::ICONS) come nell'albero.
struct IconLabel: View {
    let name: String
    let key: String

    var body: some View {
        Label { Text(name) } icon: { Glyph.icon(key)?.image ?? Image(systemName: "questionmark") }
    }
}
