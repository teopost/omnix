# Omnix per macOS (in sviluppo)

App SwiftUI nativa che usa la stessa logica dell'app Windows: il crate Rust
[`omnix-core`](../crates/omnix-core) (connessioni, regole, credenziali, vCenter, 1Password),
esposto a Swift da [`omnix-ffi`](../crates/omnix-ffi) come libreria statica con
un'interfaccia C che scambia JSON ([`omnix.h`](../crates/omnix-ffi/include/omnix.h)).

```
crates/omnix-core   logica condivisa (Windows, macOS, in futuro iPadOS)
crates/omnix-ffi    interfaccia C → libomnix_ffi.a
apple/              app SwiftUI (Swift Package) + build-app.sh
src/                app Windows (Win32), invariata
```

## Compilare

Servono Xcode (o i Command Line Tools) e Rust (`brew install rustup && rustup default stable`).

```sh
./apple/build-app.sh          # crea apple/dist/Omnix.app
open apple/dist/Omnix.app
```

Per lo sviluppo: `cargo build --release -p omnix-ffi`, poi `swift run --package-path apple`
(oppure `open apple/Package.swift` in Xcode). Test: `cargo test -p omnix-core -p omnix-ffi`.

Sul Mac `cargo build` senza `-p` prova a compilare anche l'eseguibile Windows: indicare sempre
il crate. Per verificare che l'app Windows compili ancora:
`rustup target add x86_64-pc-windows-msvc && cargo check --target x86_64-pc-windows-msvc`.

## Dati

- Connessioni: `~/Library/Application Support/Omnix/connections.json`, stesso formato di
  Windows. Si può usare la stessa cartella sincronizzata (Dropbox, Drive…) indicandola in
  `location.json` (`{"data_dir": "/percorso"}`): l'app la rilegge quando torna in primo piano.
  I campi che l'app Mac non gestisce restano com'erano.
- Password: nel **Portachiavi** (servizio `Omnix`), mai nel file. Il Credential Manager di
  Windows non si sincronizza: le password vanno inserite di nuovo sul Mac, oppure usate
  1Password (CLI `op` con Touch ID).

## Stato

| Funzione | Stato |
|---|---|
| Albero delle connessioni, cartelle, Preferiti, colori, ricerca | ✅ |
| Nuova / modifica / elimina connessione, password nel Portachiavi | ✅ (campi principali) |
| SSH in schede (ssh di sistema, `~/.ssh/config`, agent) | ✅ |
| Password salvate e 1Password via SSH_ASKPASS, conferma chiave host | ✅ |
| Sessioni persistenti tmux / screen / herdr, launcher herdr e personalizzato | ✅ |
| Terminale locale (shell dell'utente, cartella di partenza) | ✅ |
| Regole e credenziali (risoluzione come su Windows) | ✅ lettura, ❌ editor |
| RDP | ⏳ per ora file `.rdp` aperto con «Windows App» di Microsoft; client integrato (IronRDP) da fare |
| VNC | ⏳ per ora `vnc://` con Condivisione schermo di macOS; client integrato (`rfb`) da portare |
| Gateway SSH (jump host) | ❌ |
| vCenter, importazione RDM, comandi, Wake-on-LAN, spazi di lavoro | ❌ interfaccia da fare (logica già in omnix-core) |
| Impostazioni, aspetto del terminale, aggiornamenti (Sparkle), firma e notarizzazione | ❌ |
