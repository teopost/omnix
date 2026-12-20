import SwiftUI

struct OmnixApp: App {
    @NSApplicationDelegateAdaptor private var delegate: AppDelegate
    @StateObject private var model = AppModel()

    var body: some Scene {
        WindowGroup("Omnix") {
            ContentView()
                .environmentObject(model)
                .frame(minWidth: 820, minHeight: 500)
                .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
                    // Il file dati può essere cambiato da un altro computer (cartella sincronizzata).
                    model.reload()
                }
        }
        .commands {
            CommandGroup(replacing: .newItem) {
                Menu(L("Nuova connessione", "New connection")) {
                    ForEach(Proto.allCases) { p in
                        Button(p.label) { model.newConnection(p) }
                    }
                }
                Button(L("Nuova cartella…", "New folder…")) { model.newFolder() }.keyboardShortcut("n", modifiers: [.command, .shift])
            }
            CommandMenu(L("Sessione", "Session")) {
                Button(L("Riconnetti", "Reconnect")) { model.reconnect() }.keyboardShortcut("r")
                Button(L("Chiudi scheda", "Close tab")) {
                    if let t = model.tabs.first(where: { $0.id == model.activeTab }) { model.close(t) }
                }
                .keyboardShortcut("w")
                Button(L("Invia Ctrl+Alt+Canc", "Send Ctrl+Alt+Del")) { (model.activeSession as? RemoteTab)?.ctrlAltDel() }
                    .disabled(!(model.activeSession is RemoteTab))
                Divider()
                Button(L("Ricarica connessioni", "Reload connections")) { model.reload() }.keyboardShortcut("r", modifiers: [.command, .shift])
            }
            CommandGroup(after: .appSettings) {
                OpenWindowButton(title: L("Credenziali…", "Credentials…"), id: "credentials")
            }
        }
        Window(L("Credenziali", "Credentials"), id: "credentials") {
            CredentialsView().environmentObject(model)
        }
        Settings {
            SettingsView().environmentObject(model)
        }
    }
}

struct OpenWindowButton: View {
    @Environment(\.openWindow) private var openWindow
    let title: String
    let id: String
    var body: some View {
        Button(title) { openWindow(id: id) }.keyboardShortcut("k", modifiers: [.command, .shift])
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    func applicationDidFinishLaunching(_ notification: Notification) {
        // Avviata da `swift run` (senza bundle) non comparirebbe nel Dock.
        NSApp.setActivationPolicy(.regular)
        NSApp.activate(ignoringOtherApps: true)
    }
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }
}
