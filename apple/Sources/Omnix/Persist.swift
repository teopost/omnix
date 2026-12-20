// Sessioni SSH come su Windows: sessione persistente sul server (tmux, screen, herdr) con
// stato visibile e riconnessione automatica se la rete cade, «Termina la sessione e chiudi»,
// comandi dopo la connessione, Invio per riconnettere una sessione finita.
import AppKit
import SwiftTerm

enum PersistPhase: Equatable {
    case waiting, new, resumed, missing
}

extension TermTab {
    /// Testo per la barra di stato: "Persistenza: tmux «omnix-7-1» (ripresa)".
    var persistStatus: String? {
        guard let p = spec.persist else { return nil }
        switch phase {
        case .missing: return L("Persistenza: \(p.tool) non presente sul server", "Persistence: \(p.tool) not found on the server")
        case .new: return L("Persistenza: \(p.tool) «\(p.name)» (nuova)", "Persistence: \(p.tool) \"\(p.name)\" (new)")
        case .resumed: return L("Persistenza: \(p.tool) «\(p.name)» (ripresa)", "Persistence: \(p.tool) \"\(p.name)\" (resumed)")
        case .waiting: return L("Persistenza: \(p.tool) «\(p.name)»", "Persistence: \(p.tool) \"\(p.name)\"")
        }
    }

    func sessionStarted() {
        startedAt = Date()
        phase = .waiting
        postQueue = (spec.post_commands ?? "").split(whereSeparator: \.isNewline).map { String($0).trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty && !$0.hasPrefix("#") }
        phaseTimer?.invalidate()
        if spec.persist != nil {
            phaseTimer = Timer.scheduledTimer(withTimeInterval: 0.5, repeats: true) { [weak self] _ in
                MainActor.assumeIsolated { self?.checkPhase() }
            }
        } else {
            startPostCommands()
        }
    }

    /// Cerca nell'output le righe stampate prima di agganciarsi alla sessione persistente.
    private func checkPhase() {
        guard let p = spec.persist, phase == .waiting, running, p.markers.count == 3, let t = view.swiftTerm else {
            phaseTimer?.invalidate(); phaseTimer = nil; return
        }
        let (text, alt) = t.terminalLock.withLock {
            (String(data: t.getBufferAsData(kind: .normal, encoding: .utf8), encoding: .utf8) ?? "", t.isCurrentBufferAlternate)
        }
        let next: PersistPhase
        if text.contains(p.markers[1]) { next = .resumed }
        else if text.contains(p.markers[0]) { next = .new }
        else if text.contains(p.markers[2]) { next = .missing }
        else if alt { next = .resumed } // riga persa ma il programma è partito
        else if Date().timeIntervalSince(startedAt) > 120 { phaseTimer?.invalidate(); phaseTimer = nil; return }
        else { return }
        phaseTimer?.invalidate()
        phaseTimer = nil
        phase = next
        retryUntil = nil
        // La sessione ripresa ha già eseguito i comandi dopo la connessione.
        if next == .resumed { postQueue.removeAll() } else { startPostCommands() }
    }

    // MARK: comandi dopo la connessione

    private func startPostCommands() {
        guard !postQueue.isEmpty else { return }
        postTimer?.invalidate()
        postTimer = Timer.scheduledTimer(withTimeInterval: 0.2, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.postTick() }
        }
    }

    /// Invia il comando successivo quando la shell ha finito di scrivere e non sta chiedendo
    /// qualcosa (password di sudo, conferme).
    private func postTick() {
        guard running, !postQueue.isEmpty else { postTimer?.invalidate(); postTimer = nil; postQueue.removeAll(); return }
        let last = lastOutput.value
        guard last > startedAt, Date().timeIntervalSince(last) >= 0.7, let (line, _) = view.cursorLine(),
              case .success(let v) = Core.action("term.line", ["line": line]), v["user_prompt"] as? Bool != true else { return }
        let cmd = postQueue.removeFirst()
        startedAt = Date()
        view.send(txt: cmd + "\r")
        commandStarted(typed: cmd)
    }

    // MARK: fine della sessione e riconnessione

    func sessionEnded(code: Int32) {
        phaseTimer?.invalidate(); phaseTimer = nil
        postTimer?.invalidate(); postTimer = nil
        let sshError = code == 255
        if killing {
            killing = false
            return
        }
        if let p = spec.persist, sshError, phase != .missing, !RemoteTab.setting("rdp_no_retry") {
            let attached = phase == .new || phase == .resumed
            if attached { retryUntil = Date().addingTimeInterval(15 * 60) }
            if let until = retryUntil, Date() < until {
                let secs = attached ? 3 : 15
                note(L("\r\n\u{1b}[0;33m[connessione persa: nuovo tentativo tra \(secs) s, la sessione \(p.tool) resta attiva sul server. Invio per riprovare subito]\u{1b}[0m\r\n",
                       "\r\n\u{1b}[0;33m[connection lost: retrying in \(secs) s, the \(p.tool) session stays alive on the server. Press Enter to retry now]\u{1b}[0m\r\n"))
                retryTimer?.invalidate()
                retryTimer = Timer.scheduledTimer(withTimeInterval: TimeInterval(secs), repeats: false) { [weak self] _ in
                    MainActor.assumeIsolated { self?.reconnect() }
                }
                phase = .waiting
                return
            } else if retryUntil != nil {
                retryUntil = nil
                note(L("\r\n\u{1b}[0;90m[riconnessione automatica interrotta dopo 15 minuti]\u{1b}[0m", "\r\n\u{1b}[0;90m[automatic reconnection stopped after 15 minutes]\u{1b}[0m"))
            }
        } else {
            retryUntil = nil
        }
        note(L("\r\n\u{1b}[0;90m[sessione terminata, codice \(code). Premi Invio o ⌘R per riconnetterti]\u{1b}[0m\r\n",
               "\r\n\u{1b}[0;90m[session ended, exit code \(code). Press Enter or ⌘R to reconnect]\u{1b}[0m\r\n"))
        if AppModel.shared?.tabs.contains(where: { $0 === self }) == true {
            AppModel.shared?.notice(from: self, L("Sessione terminata", "Session ended"))
        }
    }

    private func note(_ s: String) { view.feed(text: s) }

    /// «Termina la sessione tmux e chiudi»: chiude la sessione sul server, poi la scheda.
    func killPersistentAndClose() {
        guard let p = spec.persist, let model = AppModel.shared else { return }
        guard model.confirm(L("Terminare la sessione \(p.tool) «\(p.name)» sul server?\n\nI programmi in esecuzione al suo interno vengono chiusi.",
                              "End the \(p.tool) session \"\(p.name)\" on the server?\n\nThe programs running inside it are closed.")) else { return }
        guard case .success(let v) = Core.action("ssh.persist.kill", ["id": connID, "tab": index]) else {
            model.errorText = L("Impossibile preparare il comando.", "Could not prepare the command."); return
        }
        let proc = Process()
        proc.executableURL = URL(fileURLWithPath: v["program"] as? String ?? "/usr/bin/ssh")
        proc.arguments = v["args"] as? [String] ?? []
        var env = ProcessInfo.processInfo.environment
        let extra = v["env"] as? [String: String] ?? [:]
        for (k, val) in extra { env[k] = val }
        if extra["OMNIX_ASKPASS"] != nil || extra["OMNIX_ASKPASS_HOPS"] != nil, let exe = Bundle.main.executablePath { env["SSH_ASKPASS"] = exe }
        proc.environment = env
        proc.standardInput = FileHandle.nullDevice
        let err = Pipe()
        proc.standardError = err
        proc.standardOutput = FileHandle.nullDevice
        model.notify(L("Chiusura della sessione \(p.tool) «\(p.name)»…", "Ending the \(p.tool) session \"\(p.name)\"…"))
        proc.terminationHandler = { pr in
            let e = String(data: err.fileHandleForReading.readDataToEndOfFile(), encoding: .utf8) ?? ""
            DispatchQueue.main.async {
                if pr.terminationStatus == 255 {
                    model.errorText = L("Impossibile terminare la sessione \(p.tool): connessione non riuscita.\n\(e)", "Could not end the \(p.tool) session: connection failed.\n\(e)")
                    return
                }
                self.killing = true
                self.retryTimer?.invalidate()
                model.close(self)
                model.notify(L("Sessione \(p.tool) «\(p.name)» terminata.", "\(p.tool) session \"\(p.name)\" ended."))
            }
        }
        do { try proc.run() } catch { model.errorText = error.localizedDescription }
    }
}
