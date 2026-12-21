// Avvio: se ssh ci rilancia come SSH_ASKPASS si risponde e si esce, altrimenti parte l'app.
import AppKit
import Foundation

if ProcessInfo.processInfo.environment["OMNIX_ASKPASS_NONCE"] != nil {
    exit(Askpass.run(prompt: CommandLine.arguments.dropFirst().first ?? ""))
}
OmnixApp.main()
