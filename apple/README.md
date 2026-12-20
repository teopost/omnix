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

## Sessioni grafiche (RDP, VNC)

Il protocollo è in Rust (`crates/omnix-ffi/src/{rdp,vnc,remote,keys}.rs`), dietro un'unica
interfaccia C (`omnix_remote_*`); Swift (`Remote.swift`) disegna l'immagine e manda mouse e
tastiera. Tastiera: in RDP i tasti partono come scancode con il layout del Mac comunicato al
server; i caratteri composti (Opzione, accenti) come Unicode. Cmd = tasto Windows; le
scorciatoie dei menu di Omnix (⌘W, ⌘R…) restano al Mac. Ctrl+clic = clic destro.

Prove automatiche: `cargo test -p omnix-ffi` (VNC con un finto server). RDP contro un server
vero, per esempio FreeRDP in Docker:

```sh
OMNIX_RDP_TEST=127.0.0.1:3389:utente:password cargo test -p omnix-ffi --test remote_rdp -- --nocapture
```

Limite noto: xrdp (Linux) non funziona ancora: IronRDP rifiuta il certificato di licenza
con chiave corta che xrdp invia. Con Windows e con il server FreeRDP funziona.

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
| Albero delle connessioni, Preferiti, ricerca, ordine manuale e cartelle aperte/chiuse come su Windows | ✅ |
| Cartelle: nuova, sottocartella, rinomina, sposta, elimina (contenuto su di un livello o tutto), colore, icona | ✅ |
| Connessioni: nuova, modifica (tutti i campi per protocollo), duplica, sposta (menu o trascinamento), colore, icona, elimina anche in blocco | ✅ |
| Profili di credenziali (Portachiavi o 1Password), credenziale automatica / propria / profilo | ✅ (⇧⌘K) |
| Impostazioni: lingua, cartella dei dati (sincronizzata), backup | ✅ (⌘,) |
| SSH in schede (ssh di sistema, `~/.ssh/config`, agent) | ✅ |
| Password salvate e 1Password via SSH_ASKPASS, conferma chiave host | ✅ |
| Sessioni persistenti tmux / screen / herdr, launcher herdr e personalizzato | ✅ |
| Terminale locale (shell dell'utente, cartella di partenza) | ✅ |
| Regole (risoluzione come su Windows) | ✅ lettura, ❌ editor |
| RDP integrato (IronRDP): TLS/NLA, RD Gateway, desktop che segue la finestra, Retina, Ctrl+Alt+Canc | ✅ (appunti ❌, certificato del server accettato senza conferma) |
| VNC integrato (`omnix_core::rfb`, lo stesso di Windows): password VNC, Apple ARD, appunti | ✅ |
| RDP/VNC con app esterne (Windows App, Condivisione schermo) | ✅ menu contestuale |
| `Omnix --connect "Nome"` | ✅ |
| Gateway SSH (jump host) | ❌ |
| vCenter, importazione RDM, comandi, Wake-on-LAN, spazi di lavoro | ❌ interfaccia da fare (logica già in omnix-core) |
| Impostazioni, aspetto del terminale, aggiornamenti (Sparkle), firma e notarizzazione | ❌ |
