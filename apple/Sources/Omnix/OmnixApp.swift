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
                Button(L("Nuovo spazio di lavoro con le schede aperte…", "New workspace with the open tabs…")) { model.newWorkspace() }
                Button(L("Nuovo gateway SSH…", "New SSH gateway…")) { model.newGateway() }
                Button(L("Nuovo profilo di credenziali…", "New credential profile…")) { model.newCredential() }
                Divider()
                Button(L("Ricerca rapida…", "Quick search…")) { model.paletteOpen = true }.keyboardShortcut("k")
            }
            CommandGroup(after: .importExport) {
                Menu(L("Importa", "Import")) {
                    Button(L("Da file CSV…", "From CSV file…")) { model.importCSV() }
                    Button(L("Da Remote Desktop Manager…", "From Remote Desktop Manager…")) { model.importRDM() }
                }
                Button(L("Sincronizza vCenter", "Sync vCenter")) { model.syncAllVcenter() }
            }
            CommandMenu(L("Sessione", "Session")) {
                Button(L("Riconnetti", "Reconnect")) { model.reconnect() }.keyboardShortcut("r")
                Button(L("Chiudi scheda", "Close tab")) {
                    if let t = model.tabs.first(where: { $0.id == model.activeTab }) { model.close(t) }
                }
                .keyboardShortcut("w")
                Button(L("Invia Ctrl+Alt+Canc", "Send Ctrl+Alt+Del")) { (model.activeSession as? RemoteTab)?.ctrlAltDel() }
                    .disabled(!(model.activeSession is RemoteTab))
                Button(L("Dashboard", "Dashboard")) { model.activeTab = nil }.keyboardShortcut("0")
                Button(model.sessionOnly ? L("Esci da «Solo la sessione»", "Exit \"Session only\"") : L("Solo la sessione, a schermo intero", "Session only, full screen")) {
                    model.sessionOnly.toggle()
                }
                .keyboardShortcut(.return, modifiers: [.command, .shift])
                .disabled(model.activeSession == nil && !model.sessionOnly)
                Button(L("Panoramica delle sessioni", "Sessions overview")) { model.overviewOpen = true }
                    .keyboardShortcut("o", modifiers: [.command, .shift])
                    .disabled(model.tabs.isEmpty)
                Button(L("Sposta la scheda in una nuova finestra", "Move the tab to a new window")) {
                    if let t = model.activeSession { model.detach(t) }
                }
                .disabled(model.activeSession == nil)
                Button(L("Scheda successiva", "Next tab")) { model.cycleTab(1) }.keyboardShortcut("]", modifiers: [.command, .shift])
                Button(L("Scheda precedente", "Previous tab")) { model.cycleTab(-1) }.keyboardShortcut("[", modifiers: [.command, .shift])
                Divider()
                Button(L("Accendi le connessioni selezionate (Wake-on-LAN)", "Wake up the selected connections (Wake-on-LAN)")) { model.wake(model.selectedConns) }
                    .disabled(model.selectedConns.isEmpty)
                Button(L("Salva le schede come spazio di lavoro…", "Save the tabs as a workspace…")) { model.newWorkspace() }
                    .keyboardShortcut("s", modifiers: [.command, .shift])
                    .disabled(model.tabs.isEmpty)
                Divider()
                Button(L("Ricarica connessioni", "Reload connections")) { model.reload() }.keyboardShortcut("r", modifiers: [.command, .shift])
            }
        }
        Settings {
            SettingsView().environmentObject(model)
        }
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    func applicationDidFinishLaunching(_ notification: Notification) {
        // Avviata da `swift run` (senza bundle) non comparirebbe nel Dock.
        NSApp.setActivationPolicy(.regular)
        NSApp.activate(ignoringOtherApps: true)
    }
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }
    func applicationWillTerminate(_ notification: Notification) {
        // Per riaprirle al prossimo avvio (Impostazioni › Generale), come su Windows.
        MainActor.assumeIsolated { AppModel.shared?.rememberSession() }
    }
}
