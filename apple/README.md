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
| Pannello di navigazione a sezioni (Preferiti, Connessioni, Spazi di lavoro, Gateway SSH, Credenziali), icone colorate per tipo, contatori, pallino delle sessioni aperte | ✅ |
| Albero delle connessioni, ricerca, ordine manuale e cartelle/sezioni aperte o chiuse come su Windows | ✅ |
| Dashboard: pagina iniziale (connessione rapida, recenti, spazi di lavoro), connessione, cartella e spazio di lavoro (tabella filtrabile) | ✅ |
| Cartelle: nuova, sottocartella, rinomina, sposta, elimina (contenuto su di un livello o tutto), colore, icona | ✅ |
| Connessioni: nuova, modifica (tutti i campi per protocollo), duplica, sposta (menu o trascinamento), colore, icona, elimina anche in blocco | ✅ |
| Profili di credenziali (Portachiavi o 1Password), credenziale automatica / propria / profilo | ✅ (sezione Credenziali) |
| Impostazioni: lingua, riapertura delle sessioni, cartella dei dati (sincronizzata), backup, comandi | ✅ (⌘,) |
| Connessione rapida (`utente@host`, `host`, `vnc://host`, protocollo a scelta) e ricerca rapida ⌘K | ✅ |
| Gateway SSH (jump host, anche a catena): SSH con ProxyJump, RDP e VNC con tunnel locale | ✅ |
| Comandi personalizzati (sul server o sul Mac, in finestra o in scheda) e Wake-on-LAN | ✅ |
| Spazi di lavoro (apri, aggiorna con le schede aperte, Preferiti) e riapertura delle sessioni all'avvio | ✅ |
| SSH in schede (ssh di sistema, `~/.ssh/config`, agent) | ✅ |
| Password salvate e 1Password via SSH_ASKPASS, conferma chiave host | ✅ |
| Sessioni persistenti tmux / screen / herdr, launcher herdr e personalizzato | ✅ |
| Terminale locale (shell dell'utente, cartella di partenza) | ✅ |
| Regole: editor con condizioni, valori presenti, anteprima delle connessioni interessate, ordine | ✅ (Impostazioni › Regole) |
| RDP integrato (IronRDP): TLS/NLA, RD Gateway, desktop che segue la finestra, Retina, Ctrl+Alt+Canc, appunti condivisi (testo, immagini, file), conferma del certificato del server con impronta ricordata | ✅ |
| VNC integrato (`omnix_core::rfb`, lo stesso di Windows): password VNC, Apple ARD, appunti | ✅ |
| RDP/VNC con app esterne (Windows App, Condivisione schermo) | ✅ menu contestuale |
| `Omnix --connect "Nome"` | ✅ |
| vCenter: sorgenti, raggruppamento, sincronizzazione (anche all'avvio), VM spente nascoste | ✅ (Impostazioni › vCenter, File › Sincronizza vCenter) |
| Importazione da CSV e da Remote Desktop Manager (password dal CSV, che poi si può cestinare) | ✅ (File › Importa) |
| Aspetto del terminale: schema di colori, font, dimensione, cursore, cronologia; anche per singola connessione | ✅ (Impostazioni › Terminale) |
| Firma stabile con un certificato autofirmato "Omnix Dev" (se c'è nel portachiavi), altrimenti ad-hoc; `OMNIX_SIGN` per un'altra identità | ✅ (build-app.sh) |
| Firma Developer ID e notarizzazione, aggiornamenti (Sparkle) | ❌ servono un account Apple Developer e un certificato Developer ID |

### Prova dei gateway

`tests/remote_gateway.rs` prova SSH (ProxyJump) e VNC (tunnel) attraverso un gateway vero, con
una chiave: per esempio un container OpenSSH e, nella stessa rete Docker, il server VNC.

    OMNIX_GW_TEST=127.0.0.1:2222:jump:/percorso/chiave:omnix-desk:5900 \
      cargo test -p omnix-ffi --test remote_gateway -- --nocapture

Su macOS il file di configurazione dei gateway va in una cartella senza spazi (la cartella
temporanea): ssh ripete il percorso di `-F` senza virgolette nel ProxyCommand dei salti.

## iPad

`apple/ipad/` contiene l'app per iPad (SwiftUI e UIKit), che usa la stessa libreria Rust
compilata per iOS e condivide `Core.swift` con l'app Mac.

```sh
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
brew install xcodegen
./apple/ipad/build-ipad.sh run      # simulatore (usa -skipPackagePluginValidation per il plugin di SwiftTerm)
./apple/ipad/build-ipad.sh device   # iPad vero (team di firma da scegliere in Xcode)
```

| Funzione | Stato |
|---|---|
| Connessioni (stesso file `connections.json`): cartelle, preferiti, ricerca, dettagli | ✅ |
| Modifica: nuova connessione, editor, duplica, preferiti, elimina; cartelle (nuova, rinomina, elimina) | ✅ |
| Cartella dei dati condivisa con Mac e Windows (iCloud Drive o altro servizio in File) | ✅ (Impostazioni › Dati) |
| SSH integrato (russh in omnix-ffi, SwiftTerm): chiavi, password e keyboard-interactive, chiave dell'host da confermare, gateway SSH a catena, sessioni persistenti tmux/screen/herdr, comandi iniziali, aspetto del terminale, barra Esc/Ctrl/frecce | ✅ |
| Chiavi SSH dell'app: crea ed25519, importa da File, copia la pubblica | ✅ (Impostazioni › Chiavi SSH) |
| Gateway SSH e profili di credenziali | ✅ (Impostazioni) |
| RDP e VNC integrati: tocco (tocco = clic, pressione lunga = tasto destro, un dito = trascina, due dita = scorri), mouse e trackpad, tastiera fisica e a schermo, Ctrl+Alt+Canc, incolla | ✅ |
| Sessioni in schede, credenziali richieste e salvate nel Portachiavi, conferma del certificato RDP | ✅ |
| `--connect "Nome"` all'avvio | ✅ |
| Terminale locale, comandi personalizzati, vCenter, importazione | ❌ solo Mac e Windows |

Le password stanno nel Portachiavi di ogni dispositivo: sull'iPad si scrivono la prima volta.
Test del client SSH contro un server vero: `OMNIX_SSH_TEST=host:porta:utente:chiave cargo test -p omnix-ffi --test sshterm`
(basta un `sshd` avviato senza privilegi con una porta alta e `UsePAM no`).
