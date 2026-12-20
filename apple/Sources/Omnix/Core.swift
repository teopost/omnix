// Ponte verso la libreria Rust (omnix-ffi): JSON in entrata e in uscita.
import Foundation
import COmnix

enum Proto: String, Codable, CaseIterable, Identifiable {
    case rdp, ssh, vnc, local
    var id: String { rawValue }
    var label: String {
        switch self {
        case .rdp: "RDP"
        case .ssh: "SSH"
        case .vnc: "VNC"
        case .local: L("Locale", "Local")
        }
    }
    var symbol: String {
        switch self {
        case .rdp: "display"
        case .ssh: "terminal"
        case .vnc: "rectangle.on.rectangle"
        case .local: "apple.terminal"
        }
    }
    var defaultPort: Int {
        switch self {
        case .rdp: 3389
        case .ssh: 22
        case .vnc: 5900
        case .local: 0
        }
    }
}

enum Persist: String, Codable, CaseIterable, Identifiable {
    case none, tmux, screen, herdr
    var id: String { rawValue }
    var label: String { self == .none ? L("No", "No") : rawValue }
}

struct Conn: Codable, Identifiable, Hashable {
    var id: UInt64
    var name: String
    var group: String
    var `protocol`: Proto
    var host: String
    var port: Int
    var address: String
    var username: String
    var description: String
    var notes: String
    var favorite: Bool
    var synced: Bool
    var color: String?
    var icon: String?
    var credential: String
    var has_password: Bool
    var last_used: UInt64
    var domain: String
    var identity_file: String
    var extra_args: String
    var persist: Persist
    var start_dir: String
}

struct Folder: Codable, Hashable {
    var path: String
    var color: String?
    var icon: String?
}

struct Library: Codable {
    var data_path: String
    var lang: String?
    var connections: [Conn]?
    var folders: [Folder]?
    /// Ordine scelto a mano per cartella ("" = radice): "f:<nome>" o "c:<id>".
    var order: [String: [String]]?
    /// Cartelle chiuse nell'albero (come su Windows; i Preferiti sono "\u{1}preferiti").
    var collapsed: [String]?
    var error: String?
}

struct SessionSpec: Codable {
    var kind: String?
    var title: String?
    var command: String?
    var cwd: String?
    var env: [String: String]?
    var post_commands: String?
    var rdp_file: String?
    var url: String?
    var error: String?
}

struct AskpassReply: Codable {
    var kind: String
    var answer: String?
}

/// Lingua dell'interfaccia (decisa da omnix-core: impostazione salvata o lingua del sistema).
nonisolated(unsafe) var uiEnglish = !(Locale.preferredLanguages.first ?? "en").hasPrefix("it")

/// Testo nella lingua corrente, come `t!` in Rust.
func L(_ it: String, _ en: String) -> String { uiEnglish ? en : it }

enum Core {
    fileprivate static func take(_ p: UnsafeMutablePointer<CChar>?) -> Data {
        guard let p else { return Data() }
        defer { omnix_free(p) }
        return Data(String(cString: p).utf8)
    }

    private static func decode<T: Decodable>(_ t: T.Type, _ p: UnsafeMutablePointer<CChar>?) -> T? {
        try? JSONDecoder().decode(t, from: take(p))
    }

    static func setLanguage() {
        let lang = (Locale.preferredLanguages.first ?? "en").hasPrefix("it") ? "it" : "en"
        omnix_set_language(lang)
    }

    static func load() -> Library {
        let lib = decode(Library.self, omnix_load()) ?? Library(data_path: "", error: "omnix_load")
        if let l = lib.lang { uiEnglish = l == "en" }
        return lib
    }

    static func session(_ id: UInt64, tab: Int) -> SessionSpec {
        decode(SessionSpec.self, omnix_session(id, UInt32(tab))) ?? SessionSpec(error: "omnix_session")
    }

    static func askpass(_ prompt: String) -> AskpassReply {
        decode(AskpassReply.self, omnix_askpass(prompt)) ?? AskpassReply(kind: "password")
    }

    /// Salva i campi indicati (id 0 = nuova connessione). Restituisce l'id o un errore.
    static func save(_ fields: [String: Any]) -> Result<UInt64, Error> {
        struct Reply: Codable { var id: UInt64?; var error: String? }
        guard let data = try? JSONSerialization.data(withJSONObject: fields), let json = String(data: data, encoding: .utf8) else {
            return .failure(CoreError("JSON"))
        }
        let r = decode(Reply.self, omnix_save_connection(json))
        if let id = r?.id { return .success(id) }
        return .failure(CoreError(r?.error ?? "omnix_save_connection"))
    }

    static func delete(_ id: UInt64) -> String? {
        struct Reply: Codable { var ok: Bool?; var error: String? }
        return decode(Reply.self, omnix_delete_connection(id))?.error
    }

    static func setPassword(_ id: UInt64, _ pw: String?) {
        omnix_set_password(id, pw ?? "")
    }

    /// Operazione sui dati (omnix_action): {"op": ..., ...} → dizionario, o errore.
    @discardableResult
    static func action(_ op: String, _ args: [String: Any] = [:]) -> Result<[String: Any], Error> {
        var a = args
        a["op"] = op
        guard let data = try? JSONSerialization.data(withJSONObject: a), let json = String(data: data, encoding: .utf8) else {
            return .failure(CoreError("JSON"))
        }
        let reply = take(omnix_action(json))
        guard let obj = (try? JSONSerialization.jsonObject(with: reply)) as? [String: Any] else { return .failure(CoreError("omnix_action")) }
        if let e = obj["error"] as? String { return .failure(CoreError(e)) }
        return .success(obj)
    }

    /// Come action, ma decodifica il campo `key` del risultato.
    static func action<T: Decodable>(_ op: String, _ args: [String: Any] = [:], key: String, as t: T.Type) -> Result<T, Error> {
        action(op, args).flatMap { obj in
            guard let v = obj[key], let d = try? JSONSerialization.data(withJSONObject: v, options: .fragmentsAllowed) else {
                return .failure(CoreError(key))
            }
            do { return .success(try JSONDecoder().decode(t, from: d)) } catch { return .failure(error) }
        }
    }
}

/// Colori, icone, profili e gateway per i menu e l'editor.
struct Meta: Codable {
    struct ColorDef: Codable, Hashable { var key: String; var name: String; var hex: String }
    struct IconDef: Codable, Hashable { var key: String; var name: String }
    struct Item: Codable, Hashable { var id: UInt64; var name: String; var folder: String?; var summary: String? }
    var colors: [ColorDef] = []
    var icons: [IconDef] = []
    var credentials: [Item] = []
    var gateways: [Item] = []

    static func load() -> Meta {
        guard case .success(let obj) = Core.action("meta"), let d = try? JSONSerialization.data(withJSONObject: obj) else { return Meta() }
        return (try? JSONDecoder().decode(Meta.self, from: d)) ?? Meta()
    }
}

/// Icone di Omnix (chiavi di omnix_core::look::ICONS) → simboli SF.
func sfSymbol(forIcon key: String?) -> String? {
    switch key ?? "" {
    case "monitor": "display"
    case "terminal": "terminal"
    case "server": "server.rack"
    case "database": "cylinder.split.1x2"
    case "network": "network"
    case "cloud": "cloud"
    case "vmware": "cube"
    case "globe": "globe"
    case "home": "house"
    case "work": "briefcase"
    case "people": "person.2"
    case "lightning": "bolt"
    case "lab": "flask"
    case "shield": "shield"
    case "key": "key"
    case "star": "star"
    case "warning": "exclamationmark.triangle"
    case "folder": "folder"
    default: nil
    }
}

struct CoreError: LocalizedError {
    let message: String
    init(_ m: String) { message = m }
    var errorDescription: String? { message }
}
