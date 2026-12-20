// Modalità SSH_ASKPASS: ssh rilancia l'eseguibile di Omnix per avere la password (o la
// conferma della chiave dell'host). La password salvata la legge omnix-core (Portachiavi o
// 1Password); se manca o è stata rifiutata si chiede con una finestra.
import AppKit

enum Askpass {
    static func run(prompt: String) -> Int32 {
        Core.setLanguage()
        let reply = Core.askpass(prompt)
        if reply.kind == "password", let pw = reply.answer {
            print(pw)
            return 0
        }
        let app = NSApplication.shared
        app.setActivationPolicy(.accessory)
        app.activate(ignoringOtherApps: true)
        let alert = NSAlert()
        alert.messageText = "Omnix"
        alert.informativeText = prompt
        if reply.kind == "confirm" {
            alert.alertStyle = .warning
            alert.addButton(withTitle: L("Sì", "Yes"))
            alert.addButton(withTitle: L("No", "No"))
            print(alert.runModal() == .alertFirstButtonReturn ? "yes" : "no")
            return 0
        }
        let field = NSSecureTextField(frame: NSRect(x: 0, y: 0, width: 260, height: 24))
        alert.accessoryView = field
        alert.addButton(withTitle: "OK")
        alert.addButton(withTitle: L("Annulla", "Cancel"))
        alert.window.initialFirstResponder = field
        guard alert.runModal() == .alertFirstButtonReturn else { return 1 }
        print(field.stringValue)
        return 0
    }
}
