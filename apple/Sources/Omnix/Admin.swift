// Regole automatiche, sorgenti vCenter, importazione (CSV, Remote Desktop Manager) e aspetto
// del terminale. La logica è in omnix-core, la stessa dell'app Windows.
import AppKit
import SwiftTerm
import SwiftUI

// MARK: - aspetto del terminale

extension NSColor {
    convenience init(rgb: UInt32) {
        self.init(srgbRed: CGFloat((rgb >> 16) & 0xFF) / 255, green: CGFloat((rgb >> 8) & 0xFF) / 255, blue: CGFloat(rgb & 0xFF) / 255, alpha: 1)
    }
}

extension SwiftUI.Color {
    init(rgb: UInt32) { self.init(nsColor: NSColor(rgb: rgb)) }
}

extension LocalProcessTerminalView {
    /// Applica schema di colori, font, cursore e cronologia.
    func apply(_ s: TermLook) {
        let size = CGFloat(s.size > 0 ? s.size : 13)
        font = NSFont(name: s.font, size: size) ?? NSFont.monospacedSystemFont(ofSize: size, weight: .regular)
        nativeForegroundColor = NSColor(rgb: s.fg)
        nativeBackgroundColor = NSColor(rgb: s.bg)
        caretColor = NSColor(rgb: s.cursor_color)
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

struct SchemeDef: Codable, Hashable, Identifiable {
    var name: String
    var label: String
    var fg: UInt32
    var bg: UInt32
    var cursor: UInt32
    var ansi: [UInt32]
    var id: String { name }
}

/// Font a larghezza fissa installati.
func monospaceFonts() -> [String] {
    let fm = NSFontManager.shared
    return fm.availableFontFamilies.filter { fam in
        guard let f = NSFont(name: fam, size: 12) else { return false }
        return f.isFixedPitch || fm.traits(of: f).contains(.fixedPitchFontMask)
    }.sorted()
}

/// Anteprima di uno schema: testo e i 16 colori.
struct SchemePreview: View {
    let scheme: SchemeDef?
    let font: String
    let size: Double

    var body: some View {
        if let s = scheme {
            VStack(alignment: .leading, spacing: 6) {
                Text("utente@server:~$ ls -la").foregroundStyle(Color(rgb: s.fg))
                HStack(spacing: 0) {
                    Text("drwxr-xr-x ").foregroundStyle(Color(rgb: s.ansi[4]))
                    Text("config ").foregroundStyle(Color(rgb: s.ansi[2]))
                    Text("errore").foregroundStyle(Color(rgb: s.ansi[1]))
                    Rectangle().fill(Color(rgb: s.cursor)).frame(width: 8, height: CGFloat(size) + 2).padding(.leading, 4)
                }
                HStack(spacing: 3) {
                    ForEach(0..<16, id: \.self) { i in
                        RoundedRectangle(cornerRadius: 2).fill(Color(rgb: s.ansi[i])).frame(width: 16, height: 12)
                    }
                }
            }
            .font(.custom(font.isEmpty ? "Menlo" : font, size: CGFloat(max(size, 9))))
            .padding(12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Color(rgb: s.bg), in: RoundedRectangle(cornerRadius: 8))
        }
    }
}

struct TerminalSettings: View {
    @EnvironmentObject var model: AppModel
    @State private var schemes: [SchemeDef] = []
    @State private var scheme = ""
    @State private var font = ""
    @State private var size = 13.0
    @State private var cursor = "block"
    @State private var bold = true
    @State private var scrollback = 20000
    @State private var loaded = false
    private let fonts = monospaceFonts()

    var body: some View {
        Form {
            Section {
                Picker(L("Schema di colori", "Color scheme"), selection: $scheme) {
                    ForEach(schemes) { Text($0.label).tag($0.name) }
                }
                SchemePreview(scheme: schemes.first { $0.name == scheme }, font: font, size: size)
            }
            Section {
                Picker(L("Font", "Font"), selection: $font) {
                    Text(L("Predefinito (Menlo)", "Default (Menlo)")).tag("")
                    ForEach(fonts, id: \.self) { Text($0).tag($0) }
                }
                Stepper(L("Dimensione: \(Int(size)) pt", "Size: \(Int(size)) pt"), value: $size, in: 7...36)
                Picker(L("Cursore", "Cursor"), selection: $cursor) {
                    Text(L("Blocco", "Block")).tag("block")
                    Text(L("Barra verticale", "Vertical bar")).tag("bar")
                    Text(L("Sottolineato", "Underline")).tag("underline")
                }
                Toggle(L("Grassetto con i colori brillanti", "Bold text in bright colors"), isOn: $bold)
                Stepper(L("Cronologia: \(scrollback) righe", "Scrollback: \(scrollback) lines"), value: $scrollback, in: 1000...200000, step: 5000)
            } footer: {
                Text(L("Vale per le nuove schede SSH e locali. Ogni connessione può avere schema, font e dimensione suoi (Proprietà › Aspetto). Le impostazioni sono condivise con Omnix per Windows.",
                       "Applies to new SSH and local tabs. Each connection can have its own scheme, font and size (Properties › Appearance). Settings are shared with Omnix for Windows."))
                    .font(.caption).foregroundStyle(.secondary)
            }
        }
        .formStyle(.grouped)
        .onAppear(perform: load)
        .onChange(of: [scheme, font, cursor]) { save() }
        .onChange(of: size) { save() }
        .onChange(of: bold) { save() }
        .onChange(of: scrollback) { save() }
    }

    private func load() {
        guard let r = model.report(Core.action("term.get")) else { return }
        schemes = (try? JSONDecoder().decode([SchemeDef].self, from: JSONSerialization.data(withJSONObject: r["schemes"] ?? []))) ?? []
        let st = r["style"] as? [String: Any] ?? [:]
        scheme = st["scheme"] as? String ?? schemes.first?.name ?? ""
        font = st["font"] as? String ?? ""
        size = st["size"] as? Double ?? 13
        cursor = st["cursor"] as? String ?? "block"
        bold = st["bold_bright"] as? Bool ?? true
        scrollback = st["scrollback"] as? Int ?? 20000
        DispatchQueue.main.async { loaded = true }
    }

    private func save() {
        guard loaded else { return }
        model.report(Core.action("term.set", ["style": ["scheme": scheme, "font": font, "size": size, "cursor": cursor,
                                                         "bold_bright": bold, "scrollback": scrollback]]))
    }
}

// MARK: - regole automatiche

struct RuleCond: Codable, Hashable, Identifiable {
    var field: String
    var op: String
    var value: String
    var id = UUID()
    enum CodingKeys: String, CodingKey { case field, op, value }
}

struct RuleDef: Codable, Hashable, Identifiable {
    var id: UInt64
    var name: String
    var enabled: Bool
    var any: Bool
    var conds: [RuleCond]
    var credential: UInt64
    var color: String
    var icon: String
    var title: String?
    var matches: Int?
    var uid = UUID()
    enum CodingKeys: String, CodingKey { case id, name, enabled, any, conds, credential, color, icon, title, matches }

    func encoded() -> [String: Any] {
        ["id": id, "name": name, "enabled": enabled, "any": any, "credential": credential, "color": color, "icon": icon,
         "conds": conds.map { ["field": $0.field, "op": $0.op, "value": $0.value] }]
    }
}

struct FieldDef: Codable, Hashable { var key: String; var label: String }
struct OpDef: Codable, Hashable { var key: String; var label: String; var needs_value: Bool }

/// Regole: "se la connessione soddisfa queste condizioni, usa questa credenziale, questo colore,
/// questa icona". Valutate ogni volta (anche sulle VM di vCenter), in ordine: vince la prima.
struct RulesSettings: View {
    @EnvironmentObject var model: AppModel
    @State private var rules: [RuleDef] = []
    @State private var fields: [FieldDef] = []
    @State private var ops: [OpDef] = []
    @State private var selected: UUID?
    @State private var meta = Meta()
    @State private var dirty = false
    @State private var preview = ""

    var body: some View {
        HSplitView {
            VStack(spacing: 0) {
                List(selection: $selected) {
                    ForEach($rules, id: \.uid) { $r in
                        HStack {
                            Toggle("", isOn: $r.enabled).labelsHidden().toggleStyle(.checkbox)
                                .onChange(of: r.enabled) { dirty = true }
                            VStack(alignment: .leading, spacing: 1) {
                                Text(r.name.isEmpty ? (r.title ?? L("Nuova regola", "New rule")) : r.name).lineLimit(1)
                                Text(actions(r)).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                            }
                        }
                        .tag(r.uid)
                    }
                    .onMove { rules.move(fromOffsets: $0, toOffset: $1); dirty = true }
                }
                Divider()
                HStack(spacing: 2) {
                    Button { add() } label: { Image(systemName: "plus") }
                    Button { rules.removeAll { $0.uid == selected }; selected = nil; dirty = true } label: { Image(systemName: "minus") }
                        .disabled(selected == nil)
                    Spacer()
                    Text(L("Vince la prima", "First match wins")).font(.caption).foregroundStyle(.secondary)
                }
                .buttonStyle(.borderless).padding(6)
            }
            .frame(minWidth: 210, idealWidth: 230, maxWidth: 280)
            Group {
                if let i = rules.firstIndex(where: { $0.uid == selected }) {
                    editor(i)
                } else {
                    ContentUnavailableView(L("Nessuna regola selezionata", "No rule selected"), systemImage: "wand.and.stars",
                                           description: Text(L("Le regole danno credenziale, colore e icona alle connessioni che soddisfano le condizioni (per esempio tutte quelle del dominio acme.local). Una scelta fatta sulla connessione vince sempre.",
                                                               "Rules give a credential, color and icon to the connections matching the conditions (for example all those in the acme.local domain). A choice made on the connection always wins.")))
                }
            }
            .frame(minWidth: 380, maxWidth: .infinity, maxHeight: .infinity)
        }
        .safeAreaInset(edge: .bottom) {
            HStack {
                Spacer()
                Button(L("Annulla modifiche", "Discard changes")) { load() }.disabled(!dirty)
                Button(L("Salva", "Save")) { save() }.keyboardShortcut("s").disabled(!dirty)
            }
            .padding(10)
        }
        .onAppear { meta = Meta.load(); load() }
        .onChange(of: selected) { updatePreview() }
    }

    private func actions(_ r: RuleDef) -> String {
        var a: [String] = []
        if r.credential != 0 { a.append(meta.credentials.first { $0.id == r.credential }?.name ?? "?") }
        if !r.color.isEmpty { a.append(meta.colors.first { $0.key == r.color }?.name ?? r.color) }
        if !r.icon.isEmpty { a.append(meta.icons.first { $0.key == r.icon }?.name ?? r.icon) }
        var s = a.isEmpty ? L("nessuna azione", "no action") : a.joined(separator: " · ")
        if let m = r.matches { s += "  ·  " + L("\(m) conn.", "\(m) conn.") }
        return s
    }

    @ViewBuilder private func editor(_ i: Int) -> some View {
        Form {
            Section {
                TextField(L("Nome", "Name"), text: bind(i, \.name), prompt: Text(L("facoltativo", "optional")))
                Picker(L("Si applica se", "Applies when"), selection: bind(i, \.any)) {
                    Text(L("tutte le condizioni sono vere", "all conditions are true")).tag(false)
                    Text(L("almeno una condizione è vera", "at least one condition is true")).tag(true)
                }
            }
            Section(L("Condizioni", "Conditions")) {
                ForEach(rules[i].conds.indices, id: \.self) { k in
                    condRow(i, k)
                }
                Button { rules[i].conds.append(RuleCond(field: "domain", op: "is", value: "")); dirty = true } label: {
                    Label(L("Aggiungi condizione", "Add condition"), systemImage: "plus.circle")
                }
                .buttonStyle(.borderless)
                if rules[i].conds.isEmpty {
                    Text(L("Senza condizioni la regola vale per tutte le connessioni.", "Without conditions the rule applies to every connection."))
                        .font(.caption).foregroundStyle(.secondary)
                }
            }
            Section(L("Allora usa", "Then use")) {
                Picker(L("Credenziale", "Credential"), selection: bind(i, \.credential)) {
                    Text(L("(invariata)", "(unchanged)")).tag(UInt64(0))
                    ForEach(meta.credentials, id: \.id) { c in Text(c.folder.map { $0.isEmpty ? c.name : "\($0) › \(c.name)" } ?? c.name).tag(c.id) }
                }
                Picker(L("Colore", "Color"), selection: bind(i, \.color)) {
                    Text(L("(invariato)", "(unchanged)")).tag("")
                    ForEach(meta.colors, id: \.key) { c in
                        Label { Text(c.name) } icon: { Image(systemName: "circle.fill").foregroundStyle(SwiftUI.Color(hex: c.hex) ?? .gray) }.tag(c.key)
                    }
                }
                Picker(L("Icona", "Icon"), selection: bind(i, \.icon)) {
                    Text(L("(invariata)", "(unchanged)")).tag("")
                    ForEach(meta.icons, id: \.key) { c in Label(c.name, systemImage: sfSymbol(forIcon: c.key) ?? "questionmark").tag(c.key) }
                }
            }
            Section {
                Text(preview).font(.callout).foregroundStyle(.secondary)
            }
        }
        .formStyle(.grouped)
    }

    @ViewBuilder private func condRow(_ i: Int, _ k: Int) -> some View {
        let needs = ops.first { $0.key == rules[i].conds[k].op }?.needs_value ?? true
        HStack {
            Picker("", selection: cbind(i, k, \.field)) {
                ForEach(fields, id: \.key) { Text($0.label).tag($0.key) }
            }
            .labelsHidden().frame(width: 150)
            Picker("", selection: cbind(i, k, \.op)) {
                ForEach(ops, id: \.key) { Text($0.label).tag($0.key) }
            }
            .labelsHidden().frame(width: 120)
            if needs {
                TextField("", text: cbind(i, k, \.value), prompt: Text(L("valore", "value")))
                ValuesMenu(field: rules[i].conds[k].field) { cbind(i, k, \.value).wrappedValue = $0 }
            } else {
                Spacer()
            }
            Button { rules[i].conds.remove(at: k); dirty = true; updatePreview() } label: { Image(systemName: "minus.circle") }
                .buttonStyle(.borderless)
        }
    }

    private func bind<T>(_ i: Int, _ kp: WritableKeyPath<RuleDef, T>) -> Binding<T> {
        Binding { rules[i][keyPath: kp] } set: { rules[i][keyPath: kp] = $0; dirty = true; updatePreview() }
    }

    private func cbind<T>(_ i: Int, _ k: Int, _ kp: WritableKeyPath<RuleCond, T>) -> Binding<T> {
        Binding { rules.indices.contains(i) && rules[i].conds.indices.contains(k) ? rules[i].conds[k][keyPath: kp] : RuleCond(field: "", op: "", value: "")[keyPath: kp] }
            set: { if rules.indices.contains(i) && rules[i].conds.indices.contains(k) { rules[i].conds[k][keyPath: kp] = $0; dirty = true; updatePreview() } }
    }

    private func updatePreview() {
        guard let r = rules.first(where: { $0.uid == selected }),
              let p = model.report(Core.action("rules.preview", ["rule": r.encoded()])) else { preview = ""; return }
        let n = p["count"] as? Int ?? 0
        let names = (p["names"] as? [String] ?? []).joined(separator: ", ")
        preview = n == 0 ? L("Nessuna connessione corrisponde.", "No connection matches.")
            : L("Si applica a \(n) connessioni: \(names)\(n > 12 ? "…" : "")", "Applies to \(n) connections: \(names)\(n > 12 ? "…" : "")")
    }

    private func load() {
        guard let r = model.report(Core.action("rules.list")) else { return }
        let dec = JSONDecoder()
        rules = (try? dec.decode([RuleDef].self, from: JSONSerialization.data(withJSONObject: r["rules"] ?? []))) ?? []
        fields = (try? dec.decode([FieldDef].self, from: JSONSerialization.data(withJSONObject: r["fields"] ?? []))) ?? []
        ops = (try? dec.decode([OpDef].self, from: JSONSerialization.data(withJSONObject: r["ops"] ?? []))) ?? []
        dirty = false
        updatePreview()
    }

    private func add() {
        let r = RuleDef(id: 0, name: "", enabled: true, any: false, conds: [RuleCond(field: "domain", op: "is", value: "")],
                        credential: 0, color: "", icon: "")
        rules.append(r)
        selected = r.uid
        dirty = true
    }

    private func save() {
        guard model.report(Core.action("rules.save", ["rules": rules.map { $0.encoded() }])) != nil else { return }
        let sel = rules.firstIndex { $0.uid == selected }
        load()
        if let sel, rules.indices.contains(sel) { selected = rules[sel].uid }
        model.reload()
    }
}

/// Valori già presenti nelle connessioni per un campo (dal più frequente).
struct ValuesMenu: View {
    let field: String
    let pick: (String) -> Void

    var body: some View {
        Menu {
            let vals = (try? Core.action("rules.values", ["field": field]).get()["values"] as? [[String: Any]]) ?? []
            if vals.isEmpty { Text(L("Nessun valore", "No values")) }
            ForEach(Array(vals.enumerated()), id: \.offset) { _, v in
                let s = v["value"] as? String ?? ""
                Button("\(s)  (\(v["count"] as? Int ?? 0))") { pick(s) }
            }
        } label: { Image(systemName: "list.bullet") }
            .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
            .help(L("Valori presenti", "Existing values"))
    }
}

// MARK: - vCenter

struct VcSource: Codable, Hashable, Identifiable {
    var id: UInt64
    var name: String
    var url: String
    var credential: UInt64
    var ignore_cert: Bool
    var group_by: String
    var group_attrs: [String]
    var missing_attr: String
    var root: String
    var include_powered_off: Bool
    var hide_powered_off: Bool
    var hide_powered_off_search: Bool
    var import_notes: Bool
    var use_ip: Bool
    var sync_on_start: Bool
    var last_sync: String
    var last_result: String
    var count: Int?

    static func new() -> VcSource {
        VcSource(id: 0, name: "vCenter", url: "", credential: 0, ignore_cert: false, group_by: "folder", group_attrs: [], missing_attr: "bucket",
                 root: "vCenter", include_powered_off: true, hide_powered_off: false, hide_powered_off_search: false, import_notes: false,
                 use_ip: true, sync_on_start: false, last_sync: "", last_result: "")
    }

    func encoded() -> [String: Any] {
        ["id": id, "name": name, "url": url, "credential": credential, "ignore_cert": ignore_cert, "group_by": group_by, "group_attrs": group_attrs,
         "missing_attr": missing_attr, "root": root, "include_powered_off": include_powered_off, "hide_powered_off": hide_powered_off,
         "hide_powered_off_search": hide_powered_off_search, "import_notes": import_notes, "use_ip": use_ip, "sync_on_start": sync_on_start]
    }
}

struct KeyLabel: Codable, Hashable { var key: String; var label: String }

extension AppModel {
    /// Sincronizza le VM di una sorgente vCenter (in background).
    func syncVcenter(_ id: UInt64, quiet: Bool = false) {
        notify(L("Sincronizzazione vCenter in corso…", "vCenter sync in progress…"))
        Task.detached {
            let r = Core.action("vc.sync", ["id": id])
            await MainActor.run {
                switch r {
                case .success(let v): self.notify(v["summary"] as? String ?? "")
                case .failure(let e): if quiet { self.notify(e.localizedDescription) } else { self.errorText = e.localizedDescription }
                }
                self.reload()
            }
        }
    }

    /// All'avvio: le sorgenti con "sincronizza all'avvio".
    func autoSyncVcenter() {
        guard case .success(let r) = Core.action("vc.auto") else { return }
        for id in (r["ids"] as? [NSNumber] ?? []).map(\.uint64Value) { syncVcenter(id, quiet: true) }
    }

    // MARK: importazione

    func importCSV() {
        let p = NSOpenPanel()
        p.allowedContentTypes = [.commaSeparatedText, .plainText]
        p.message = L("CSV con le colonne Name, Host, Protocol, User, Domain, Folder (riconosciute anche in italiano)",
                      "CSV with Name, Host, Protocol, User, Domain, Folder columns")
        guard p.runModal() == .OK, let u = p.url else { return }
        if let r = report(Core.action("import.csv", ["path": u.path])) {
            reload()
            notify(r["message"] as? String ?? "")
        }
    }

    /// Export di Remote Desktop Manager: il .rdm per la struttura, il CSV (facoltativo) per le
    /// password, come su Windows.
    func importRDM() {
        let p = NSOpenPanel()
        p.message = L("Export di Remote Desktop Manager (.rdm)", "Remote Desktop Manager export (.rdm)")
        guard p.runModal() == .OK, let u = p.url, let check = report(Core.action("import.rdm.check", ["path": u.path])) else { return }
        var csv = ""
        let n = check["with_password"] as? Int ?? 0
        if n > 0 {
            let a = NSAlert()
            a.messageText = L("Nell'export ci sono \(n) password", "The export contains \(n) passwords")
            a.informativeText = L("Nel file .rdm sono cifrate da Remote Desktop Manager. Per importarle serve anche l'export CSV di RDM (File › Esporta, formato CSV, con «Credenziali» spuntato): RDM lo mette in uno zip protetto, da cui va estratto il file .csv.\n\nHai il file CSV?",
                                  "In the .rdm file they are encrypted by Remote Desktop Manager. To import them you also need the RDM CSV export (File › Export, CSV format, with \"Credentials\" ticked): RDM puts it in a protected zip, from which the .csv file must be extracted.\n\nDo you have the CSV file?")
            a.addButton(withTitle: L("Scegli il CSV…", "Choose the CSV…"))
            a.addButton(withTitle: L("Importa senza password", "Import without passwords"))
            a.addButton(withTitle: L("Annulla", "Cancel"))
            switch a.runModal() {
            case .alertFirstButtonReturn:
                let c = NSOpenPanel()
                c.allowedContentTypes = [.commaSeparatedText, .plainText]
                if c.runModal() == .OK, let cu = c.url { csv = cu.path }
            case .alertSecondButtonReturn: break
            default: return
            }
        }
        guard let r = report(Core.action("import.rdm", ["path": u.path, "csv": csv])) else { return }
        reload()
        let a = NSAlert()
        a.messageText = L("Importazione da Remote Desktop Manager", "Import from Remote Desktop Manager")
        a.informativeText = r["message"] as? String ?? ""
        a.runModal()
        // Il CSV ha le password in chiaro: meglio non lasciarlo in giro.
        if !csv.isEmpty {
            let q = NSAlert()
            q.alertStyle = .warning
            q.messageText = L("Il file CSV contiene le password in chiaro", "The CSV file contains the passwords in clear text")
            q.informativeText = csv + L("\n\nSpostarlo nel Cestino adesso? Ricordati anche dello zip e degli altri export di RDM.",
                                        "\n\nMove it to the Trash now? Remember the zip and the other RDM exports too.")
            q.addButton(withTitle: L("Sposta nel Cestino", "Move to Trash"))
            q.addButton(withTitle: L("Lascia", "Keep"))
            if q.runModal() == .alertFirstButtonReturn {
                do { try FileManager.default.trashItem(at: URL(fileURLWithPath: csv), resultingItemURL: nil) } catch { errorText = error.localizedDescription }
            }
        }
    }
}

struct VcenterSettings: View {
    @EnvironmentObject var model: AppModel
    @State private var list: [VcSource] = []
    @State private var groupBy: [KeyLabel] = []
    @State private var missing: [KeyLabel] = []
    @State private var selected: UInt64?
    @State private var draft = VcSource.new()
    @State private var attrs = ""
    @State private var busy = false
    @State private var available: [String] = []
    @State private var pickingAttrs = false

    var body: some View {
        HSplitView {
            VStack(spacing: 0) {
                List(selection: $selected) {
                    ForEach(list) { v in
                        VStack(alignment: .leading, spacing: 2) {
                            Text(v.name)
                            Text(v.last_sync.isEmpty ? v.url : "\(v.last_sync) · \(v.last_result)").font(.caption).foregroundStyle(.secondary).lineLimit(1)
                        }
                        .tag(v.id)
                    }
                }
                Divider()
                HStack(spacing: 2) {
                    Button { selected = nil; draft = VcSource.new(); attrs = "" } label: { Image(systemName: "plus") }
                    Button { delete() } label: { Image(systemName: "minus") }.disabled(selected == nil)
                    Spacer()
                }
                .buttonStyle(.borderless).padding(6)
            }
            .frame(minWidth: 190, idealWidth: 210, maxWidth: 260)
            Form {
                Section {
                    TextField(L("Nome", "Name"), text: $draft.name)
                    TextField(L("Indirizzo", "Address"), text: $draft.url, prompt: Text("vcenter.contoso.local"))
                    Picker(L("Credenziale", "Credential"), selection: $draft.credential) {
                        Text(L("(scegli un profilo)", "(choose a profile)")).tag(UInt64(0))
                        ForEach(model.credentials) { c in Text(c.folder.isEmpty ? c.name : "\(c.folder) › \(c.name)").tag(c.id) }
                    }
                    Toggle(L("Accetta certificati non validi (autofirmati)", "Accept invalid (self-signed) certificates"), isOn: $draft.ignore_cert)
                }
                Section(L("Cartelle", "Folders")) {
                    TextField(L("Cartella radice", "Root folder"), text: $draft.root)
                    Picker(L("Raggruppa per", "Group by"), selection: $draft.group_by) {
                        ForEach(groupBy, id: \.key) { Text($0.label).tag($0.key) }
                    }
                    if draft.group_by == "company" {
                        HStack {
                            TextField(L("Attributi (uno per livello, separati da virgola)", "Attributes (one per level, comma separated)"), text: $attrs)
                            Button(L("Scegli dal vCenter…", "Choose from vCenter…")) { readAttributes() }
                                .disabled(busy || draft.url.trimmingCharacters(in: .whitespaces).isEmpty || draft.credential == 0)
                            if busy { ProgressView().controlSize(.small) }
                        }
                        Picker(L("VM senza il primo attributo", "VMs without the first attribute"), selection: $draft.missing_attr) {
                            ForEach(missing, id: \.key) { Text($0.label).tag($0.key) }
                        }
                    }
                }
                Section(L("VM", "VMs")) {
                    Toggle(L("Usa l'indirizzo IP invece del nome DNS", "Use the IP address instead of the DNS name"), isOn: $draft.use_ip)
                    Toggle(L("Importa anche le VM spente", "Also import powered-off VMs"), isOn: $draft.include_powered_off)
                    Toggle(L("Nascondi le VM spente nel pannello", "Hide powered-off VMs in the panel"), isOn: $draft.hide_powered_off)
                    if draft.hide_powered_off {
                        Toggle(L("…anche nella ricerca", "…in search too"), isOn: $draft.hide_powered_off_search)
                    }
                    Toggle(L("Importa le annotazioni come note (possono contenere password)", "Import annotations as notes (may contain passwords)"), isOn: $draft.import_notes)
                    Toggle(L("Sincronizza all'avvio", "Sync on launch"), isOn: $draft.sync_on_start)
                }
                if draft.id != 0 {
                    Section {
                        LabeledContent(L("Connessioni importate", "Imported connections"), value: "\(draft.count ?? 0)")
                        if !draft.last_sync.isEmpty {
                            LabeledContent(L("Ultima sincronizzazione", "Last sync"), value: "\(draft.last_sync) · \(draft.last_result)")
                        }
                    }
                }
                HStack {
                    Spacer()
                    if draft.id != 0 {
                        Button(L("Sincronizza ora", "Sync now")) { save(); model.syncVcenter(draft.id) }
                    }
                    Button(L("Salva", "Save")) { save() }.keyboardShortcut("s")
                        .disabled(draft.url.trimmingCharacters(in: .whitespaces).isEmpty)
                }
            }
            .formStyle(.grouped)
            .frame(minWidth: 400, maxWidth: .infinity)
        }
        .sheet(isPresented: $pickingAttrs) { attrSheet }
        .onAppear(perform: load)
        .onChange(of: selected) {
            if let v = list.first(where: { $0.id == selected }) { draft = v; attrs = v.group_attrs.joined(separator: ", ") }
        }
    }

    private func load() {
        guard let r = model.report(Core.action("vc.list")) else { return }
        let dec = JSONDecoder()
        list = (try? dec.decode([VcSource].self, from: JSONSerialization.data(withJSONObject: r["sources"] ?? []))) ?? []
        groupBy = (try? dec.decode([KeyLabel].self, from: JSONSerialization.data(withJSONObject: r["group_by"] ?? []))) ?? []
        missing = (try? dec.decode([KeyLabel].self, from: JSONSerialization.data(withJSONObject: r["missing"] ?? []))) ?? []
        // All'apertura si mostra la prima sorgente (una maschera vuota sembrerebbe quella esistente).
        if selected == nil, draft.id == 0, let first = list.first { selected = first.id }
        if let v = list.first(where: { $0.id == selected }) { draft = v; attrs = v.group_attrs.joined(separator: ", ") }
    }

    private func save() {
        draft.group_attrs = attrs.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
        guard let r = model.report(Core.action("vc.save", draft.encoded())), let id = (r["id"] as? NSNumber)?.uint64Value else { return }
        draft.id = id
        load()
        selected = id
    }

    private func readAttributes() {
        busy = true
        var d = draft
        d.group_attrs = currentAttrs
        let f = d.encoded()
        Task.detached {
            let r = Core.action("vc.attributes", f)
            await MainActor.run {
                busy = false
                if let v = model.report(r), let a = v["attributes"] as? [String] {
                    if a.isEmpty {
                        model.errorText = L("Il vCenter non ha custom attribute.", "The vCenter has no custom attributes.")
                    } else {
                        available = a
                        pickingAttrs = true
                    }
                }
            }
        }
    }

    /// Scelta degli attributi: ognuno è un livello di cartelle, nell'ordine in cui li scegli.
    private var attrSheet: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(L("Custom attribute del vCenter", "vCenter custom attributes")).font(.headline)
            Text(L("Clicca gli attributi nell'ordine dei livelli di cartelle (il primo è la cartella principale, il secondo la sottocartella…). Clic di nuovo per toglierlo.",
                   "Click the attributes in folder-level order (the first is the top folder, the second the subfolder…). Click again to remove it."))
                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            List(available, id: \.self) { name in
                let level = currentAttrs.firstIndex { $0.caseInsensitiveCompare(name) == .orderedSame }
                Button { toggleAttr(name) } label: {
                    HStack {
                        Image(systemName: level == nil ? "circle" : "checkmark.circle.fill")
                            .foregroundStyle(level == nil ? AnyShapeStyle(.secondary) : AnyShapeStyle(.tint))
                        Text(name)
                        Spacer()
                        if let l = level { Text(L("livello \(l + 1)", "level \(l + 1)")).font(.caption).foregroundStyle(.secondary) }
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            }
            LabeledContent(L("Livelli", "Levels")) {
                Text(currentAttrs.isEmpty ? L("nessuno", "none") : currentAttrs.joined(separator: " › ")).lineLimit(2)
            }
            HStack {
                Button(L("Azzera", "Clear")) { attrs = "" }.disabled(currentAttrs.isEmpty)
                Spacer()
                Button(L("Fine", "Done")) { pickingAttrs = false }.keyboardShortcut(.defaultAction)
            }
        }
        .padding()
        .frame(width: 460, height: 480)
    }

    private var currentAttrs: [String] {
        attrs.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
    }

    /// Come su Windows: clic su un attributo = lo aggiunge come livello successivo, o lo toglie.
    private func toggleAttr(_ name: String) {
        var cur = currentAttrs
        if let i = cur.firstIndex(where: { $0.caseInsensitiveCompare(name) == .orderedSame }) { cur.remove(at: i) } else { cur.append(name) }
        attrs = cur.joined(separator: ", ")
    }

    private func delete() {
        guard let v = list.first(where: { $0.id == selected }) else { return }
        let a = NSAlert()
        a.messageText = L("Eliminare la sorgente «\(v.name)»?", "Delete the source \"\(v.name)\"?")
        a.informativeText = L("Ha importato \(v.count ?? 0) connessioni.", "It imported \(v.count ?? 0) connections.")
        a.addButton(withTitle: L("Elimina e tieni le connessioni", "Delete and keep the connections"))
        a.addButton(withTitle: L("Elimina anche le connessioni", "Delete the connections too"))
        a.addButton(withTitle: L("Annulla", "Cancel"))
        let r = a.runModal()
        guard r != .alertThirdButtonReturn else { return }
        model.report(Core.action("vc.delete", ["id": v.id, "keep": r == .alertFirstButtonReturn]))
        selected = nil
        draft = VcSource.new()
        load()
        model.reload()
    }
}

extension AppModel {
    func syncAllVcenter() {
        guard let r = report(Core.action("vc.list")) else { return }
        let ids = (r["sources"] as? [[String: Any]] ?? []).compactMap { ($0["id"] as? NSNumber)?.uint64Value }
        if ids.isEmpty {
            errorText = L("Nessuna sorgente vCenter: aggiungine una in Impostazioni › vCenter.", "No vCenter source: add one in Settings › vCenter.")
        }
        for id in ids { syncVcenter(id) }
    }
}
