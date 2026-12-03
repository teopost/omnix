# Omnix

<p align="center"><img src="docs/img/en/hero.png" alt="Omnix" width="860"></p>

**🇬🇧 English** - Omnix is a native, lightweight **RDP and SSH connection manager for Windows**
(Rust + Win32, Direct2D/DirectWrite, a single 2 MB executable). Remote desktops and SSH terminals
live in tabs; VMs sync from vCenter; rules assign the right credentials (Windows Credential Manager
or 1Password); Alt+Space quick search, detachable tabs, auto-hide panel, command-done
notifications. The UI is available in **English and Italian** (follows Windows, or Settings ›
Language). Website: **https://teopost.github.io/omnix/**

**🇮🇹 Italiano** - Gestore di connessioni remote **RDP** e **SSH** per Windows, nativo e leggero
(Rust + Win32, Direct2D/DirectWrite). Interfaccia in stile Royal TSX: navigatore a sinistra,
sessioni in schede. Interfaccia in **italiano e inglese** (segue Windows, oppure Impostazioni ›
Lingua). Sito: **https://teopost.github.io/omnix/** - il resto di questo documento è in italiano.

**Download / Installazione**: dalla pagina [Releases](https://github.com/teopost/omnix/releases)
scarica `Omnix-Setup-<versione>.exe` e avvialo. Non servono diritti di amministratore (si installa
per l'utente corrente; dal setup si può scegliere l'installazione per tutti gli utenti). Opzioni:
icona sul desktop e avvio con Windows. La disinstallazione lascia i dati in `%APPDATA%\Omnix`.

## Funzionalità

- **RDP integrato** nelle schede tramite il controllo ActiveX di Microsoft (`mstscax.dll`, lo
  stesso motore di `mstsc.exe`): NLA/CredSSP, RD Gateway, sessione admin, redirezione appunti e
  dischi, adattamento automatico della risoluzione al ridimensionamento, schermo intero.
- **SSH integrato**: `ssh.exe` di Windows (OpenSSH) in una ConPTY con emulatore VT
  (`alacritty_terminal`): 256 colori/truecolor, mouse (mc, htop, vim), bracketed paste,
  scrollback da 20.000 righe. Usa `~/.ssh/config`, chiavi, `ssh-agent` e `known_hosts`.
- **Password nel Windows Credential Manager** (DPAPI), mai su disco o su riga di comando.
  Per SSH la password salvata viene fornita a `ssh.exe` tramite `SSH_ASKPASS`.
- Cartelle annidate, ricerca istantanea, connessione rapida (`utente@host` → SSH, `host` → RDP).
- Dashboard con la scheda della connessione o della cartella selezionata.
- Tema scuro/chiaro (segue il sistema), importazione da Remote Desktop Manager (`.rdm`) e da CSV.

## Importazione da Remote Desktop Manager

Servono due export di RDM (File › Esporta), con **Credenziali** spuntato:

1. **`.rdm`** senza chiave di protezione (un file protetto non è leggibile): cartelle, host,
   utenti, voci credenziali e quali connessioni le usano. Le password qui sono cifrate da RDM.
2. **CSV**: RDM lo mette in uno zip protetto da una password scelta da te; estrai il `.csv`
   (es. con 7-Zip). Contiene le password **in chiaro**, ma non i collegamenti alle credenziali.

In Omnix: **«+» › Importa da Remote Desktop Manager…** (o Impostazioni › stessa voce): scegli il
`.rdm`, poi Omnix chiede il CSV. Le password del CSV vengono abbinate alle voci del `.rdm` per
cartella e nome (e host) e salvate nel **Gestione credenziali di Windows**; alla fine Omnix propone
di eliminare il CSV. Senza CSV si importano solo le connessioni.

- Voci **RDP** (host, porta, `DOMINIO\utente` diviso in utente e dominio, dischi redirezionati)
  e **SSH** (host, porta, utente, file della chiave privata); la descrizione diventa la nota.
- Le **voci credenziali** di RDM ("Nome utente e password") usate dalle connessioni diventano
  **profili credenziali** (riusati se ne esiste già uno con stesso nome, utente e dominio), e le
  connessioni che le usano in RDM usano il profilo.
- Le cartelle di RDM vengono ricreate sotto la cartella **RDM** (`Clienti\ACME` →
  `RDM/Clienti/ACME`).
- Gli altri tipi (Web, VNC, VPN, tunnel SSH…) vengono saltati e contati nel riepilogo.
- Reimportare non crea doppioni: le connessioni già presenti (stesso protocollo, nome, host e
  porta) ricevono solo password e profilo che mancano. Si può quindi importare prima il solo
  `.rdm` e in seguito di nuovo con il CSV.
- Dopo l'importazione elimina gli export di RDM (zip, CSV, `.rdm`, `.json`).

## Credenziali

Impostazioni (⚙) › **Credenziali…**: profili riutilizzabili (es. "CONTOSO admin") che le
connessioni possono usare al posto di utente/password propri.

- **Locale**: password nel Windows Credential Manager.
- **1Password**: si sceglie l'elemento dall'elenco; utente e password vengono letti al momento
  con la CLI `op`. Serve l'app 1Password con *Impostazioni › Sviluppatore › Integrazione con la
  CLI* attiva: alla connessione l'app chiede conferma (Windows Hello). Per SSH la password non
  passa mai da Omnix: è `ssh.exe` a chiederla, tramite askpass, direttamente a `op`.

I profili compaiono anche nella sezione **Credenziali** in fondo al pannello, ognuno con il
numero di connessioni che lo usano (in arancio se non lo usa nessuno, nemmeno una sorgente
vCenter o un gateway SSH: candidato da eliminare). La pagina del profilo mostra anche questi
altri usi, e la conferma di eliminazione avvisa se è l'accesso API di un vCenter: clic per vedere in
quali connessioni sono usati (scelta a mano o regola), doppio clic o F2 per modificarli, Canc per
eliminarli. **Trascina una credenziale** su una connessione, sulla selezione multipla o su una
cartella (tutte le connessioni dentro, sottocartelle comprese) per assegnarla; con più
connessioni Omnix chiede conferma. La scelta a mano vale sulle regole e resta anche dopo le
sincronizzazioni vCenter. Dal tasto destro su una o più connessioni, **Credenziale** permette di
sceglierla o di tornare ad «Automatica».

## 1Password per le singole VM

Impostazioni › **1Password…**:

- **Accesso**: app 1Password (Windows Hello), **Service Account** (token `ops_…` in sola lettura)
  oppure **1Password Connect** (indirizzo del server + token JWT, tramite la sua API REST; opzione
  per i certificati self-signed). I token restano nel Windows Credential Manager, mai nel file
  delle connessioni.
- **Vault** da usare (es. «CORP ITC | Virtual Machines»): Omnix ne indicizza solo titoli, URL e
  utente - mai le password - in `op-index.json`, aggiornato all'avvio e con «Aggiorna indice».
  Con **Tutti i vault accessibili** non serve sceglierli: a ogni aggiornamento dell'indice Omnix
  legge l'elenco dei vault che l'account (o il token) può vedere.
- **Abbina connessioni…**: per ogni connessione propone l'elemento il cui titolo o URL
  corrisponde a nome VM, host, nome DNS o IP. ★ esatto (titolo o URL uguale), ☆ probabile (il
  titolo inizia con il nome o lo contiene, es. «APP-SRV01 administrator»), ⚠ più elementi (es.
  utenze diverse della stessa VM): scegli tu. «Collega gli esatti» li conferma in blocco.
- Nella connessione, Modifica › **Credenziali** › Profilo «**Elemento 1Password**» e pulsante «…» per
  sceglierlo (candidati in cima, ricerca); oppure tasto destro › **Elemento 1Password…**.
- Opzione «Usa da solo l'elemento quando la corrispondenza è esatta e unica»: le VM nuove del
  vCenter usano subito il loro elemento.

Ordine con cui si sceglie la credenziale: scelta a mano sulla connessione › elemento 1Password
collegato › elemento abbinato automaticamente › regole › utente e password della connessione.
Utente e password si leggono al momento della connessione dai campi dell'elemento («Nome
utente»/«username» e «password»). Nelle regole c'è la condizione «Elemento 1Password» (es. «è
vuoto» per trovare le VM ancora senza credenziali).

## VNC

Le connessioni **VNC** si aprono in una scheda, come RDP e SSH (client integrato, nessun
programma da installare): «+» › **Nuova connessione VNC…**, oppure nella ricerca
`vnc host[:porta]` (porta predefinita 5900).

- Funziona con TightVNC, UltraVNC, TigerVNC, RealVNC (con l'autenticazione VNC), x11vnc, la
  Condivisione schermo di macOS e la console VNC di QEMU/KVM: autenticazione "nessuna",
  **password VNC** (massimo 8 caratteri) o **utente e password del Mac** (Apple ARD: la
  Condivisione schermo di macOS funziona anche senza password VNC); codifiche ZRLE, Hextile, CopyRect e Raw; cambio di
  risoluzione del server.
- Se il server chiede la password (o, per il Mac, utente e password) e non ce n'è una
  (propria, profilo, regola o 1Password) Omnix la chiede, con l'opzione di salvarla nel
  Gestione credenziali.
- Disegno con la scheda grafica (Direct2D): lo schermo remoto resta in memoria video, si carica
  solo la parte cambiata e si ridimensiona con un filtro di qualità, senza sfarfallio. Opzione
  della connessione **Colori ridotti (più veloce)**: 16 bit invece di 32, circa metà dei dati.
  Il registro `%APPDATA%\Omnix\vnc.log` riporta metodi di accesso, errori e ogni 10 secondi
  aggiornamenti al secondo, dati ricevuti e tempi (mai password).
- Schermo adattato alla finestra (ridotto se più grande, altrimenti 1:1 al centro); mouse con
  rotella, tastiera (anche AltGr, Ctrl+lettera, tasti funzione) e **appunti** nei due sensi
  (opzione "Condividi gli appunti" della connessione). Ctrl+Alt+Canc: tasto destro sulla
  scheda › **Invia Ctrl+Alt+Canc**.
- Non supportati: autenticazioni RealVNC "RA2", VeNCrypt/TLS e MS-Logon di
  UltraVNC (Omnix indica quali tipi offre il server); per queste resta **Client esterno**, che
  apre `vnc://host:porta` con il visualizzatore installato.
- Importazione da Remote Desktop Manager: anche le voci VNC (con la password dal CSV).

## Gateway SSH (jump host)

Per raggiungere server su reti non dirette passando da un server SSH (bastion), come i "Secure
Gateway" di Royal TS. Si creano dal pulsante + › Nuovo gateway SSH (o tasto destro sulla sezione
Gateway SSH) e compaiono in fondo al pannello.

- **Gateway**: host, porta, utente e accesso con password salvata nel Credential Manager, un
  profilo di credenziali (anche 1Password) o una chiave privata / ssh-agent. «Passa da» permette
  catene di più gateway (es. dmz › bastion).
- **Assegnarlo**: trascina il gateway su una connessione, sulla selezione o su una cartella,
  oppure tasto destro sulle connessioni › Gateway SSH, oppure nell'editor della connessione.
- **SSH**: `ssh.exe` con ProxyJump. **RDP e VNC**: Omnix apre in background un tunnel
  `ssh -L` verso una porta locale e collega la sessione lì; il tunnel si chiude con la sessione
  (e comunque all'uscita di Omnix). Anche l'upload scp passa dal gateway.
- Le password dei gateway le fornisce l'askpass di Omnix, una per salto, senza passare dalla riga
  di comando; se mancano o vengono rifiutate, compare una finestra che le chiede. Il file di
  configurazione OpenSSH generato (`%APPDATA%\Omnix\ssh`) contiene solo host, porta, utente e
  chiave, e include il tuo `~/.ssh/config`.
- Il client esterno (mstsc, ecc.) si collega direttamente, senza gateway.

## Spazi di lavoro

Uno spazio di lavoro è un gruppo di connessioni da aprire tutte insieme (es. «Cliente X -
migrazione»). Compaiono nella sezione «Spazi di lavoro» in cima al pannello.

- **Crearne uno**: Impostazioni (o tasto destro su una scheda) › «Salva le sessioni aperte come
  spazio di lavoro…»; oppure tasto destro su una connessione › Aggiungi a spazio di lavoro.
  Vengono ricordati l'ordine delle schede, la scheda attiva e le sessioni in finestra separata
  (con la loro posizione). Le connessioni rapide non salvate non vengono incluse.
- **Aprirlo**: doppio clic, Invio, il pulsante ▶ che compare passando con il mouse, oppure dalla
  ricerca rapida (Alt+Spazio). Le connessioni si aprono una alla volta (le richieste di password,
  Windows Hello o 1Password arrivano in ordine); quelle già aperte non vengono duplicate.
  «Chiudi le altre e apri» chiude prima le sessioni che non ne fanno parte.
- **Nei Preferiti**: tasto destro su uno spazio di lavoro › Aggiungi ai preferiti.
- **Gestirlo**: selezionandolo, la Dashboard mostra le connessioni (con la ✕ per toglierle) e i
  pulsanti Aggiorna con le sessioni aperte, Rinomina, Elimina.
- **Ultima sessione**: alla chiusura Omnix ricorda le sessioni aperte. Si riaprono con un clic,
  oppure da sole all'avvio con Impostazioni › «Riapri le sessioni all'avvio» (non quando Omnix
  parte nascosto nell'area di notifica con Windows).

Gli spazi di lavoro sono nel file dati, quindi seguono la cartella dati (es. Dropbox).

## File su RDP

Trascina file o cartelle sulla sessione RDP: Omnix li passa alla sessione tramite gli appunti
(serve «Redireziona gli appunti», attiva di default) e li incolla dove li hai rilasciati, con un
clic e Ctrl+V nella sessione. Rilasciali su una cartella aperta o sul desktop remoto, non sopra un
pulsante. Con Impostazioni › «RDP: incolla subito i file trascinati» disattivato restano solo
negli appunti: li incolli tu con Ctrl+V nella cartella remota.

## Riconnessione automatica

Se una sessione RDP cade senza che tu l'abbia chiusa (es. riavvio della VM), Omnix riprova da
solo ogni 15 secondi per 15 minuti, con il conto alla rovescia e il pulsante «Annulla tentativi».
Lo stesso vale per le sessioni SSH persistenti con tmux, screen o herdr (vedi [Sessioni SSH persistenti](#sessioni-ssh-persistenti-tmux-screen-o-herdr)).
Si disattiva da Impostazioni › Riconnetti da solo le sessioni cadute. «Riconnetti» resta anche
nel tasto destro sulla scheda.

## vCenter

Impostazioni › **Sorgenti vCenter…** (o "Aggiungi vCenter" nella Dashboard):

- indirizzo del vCenter e profilo di credenziali per accedervi (API SOAP `/sdk`, una sola
  chiamata per tutte le VM, inclusi i custom attribute);
- raggruppamento: **Datacenter › cartelle vCenter** (predefinito), **Datacenter**, oppure
  **Custom attribute**: uno o più attributi in ordine, un livello di cartelle ciascuno
  (es. `Company, Business Unit`), scelti dall'elenco letto dal vCenter con il pulsante «…».
  Le VM senza il primo attributo vanno in «Senza <attributo>» o nelle cartelle vCenter;
  se manca un livello successivo ci si ferma al precedente;
- Windows → RDP, Linux/altro → SSH; host = nome DNS del guest (o IP, a scelta).

La sincronizzazione aggiunge le VM nuove, aggiorna nome/host/cartella/dati di quelle esistenti e
rimuove quelle cancellate da vCenter. Non tocca le connessioni create a mano. Le credenziali delle
VM si assegnano con le **Regole** (sotto). Le annotazioni delle VM **non** vengono importate come note
salvo opzione esplicita (spesso contengono password in chiaro). Può partire all'avvio.

## Regole

Impostazioni › **Regole…**: assegnano credenziale, colore o icona alle connessioni che
soddisfano delle condizioni, per esempio *Dominio è `contoso.local`* → "CONTOSO admin", oppure
*Attributo «company» inizia con `Fabrikam`* e *Protocollo è RDP* → "Fabrikam admin".

- Condizioni su nome, host, dominio, cartella, protocollo, sistema operativo, origine (vCenter o
  manuale), stato della VM e qualunque **custom attribute del vCenter**; operatori è / non è /
  contiene / inizia con / finisce con / è vuoto. Il pulsante «…» propone i valori esistenti.
- L'**anteprima** mostra subito quali connessioni prende la regola e cosa cambia.
- Le regole si **valutano**, non si copiano nelle connessioni: le VM nuove del vCenter sono subito a
  posto e modificare o eliminare una regola ha effetto immediato. Per ogni impostazione vale la
  prima regola dell'elenco che corrisponde (Su/Giù per l'ordine).
- Nella connessione, Credenziali › Profilo: **Automatica (regole)** usa la regola (e, se nessuna
  corrisponde, utente e password della connessione); scegliendo un profilo o «Utente e password
  propri» la connessione ignora le regole.

Le vecchie "credenziali automatiche per dominio" delle sorgenti vCenter vengono convertite in
regole equivalenti al primo avvio.

## Interfaccia

- **Pannello a sezioni**: Preferiti, Spazi di lavoro, Connessioni (cartelle e connessioni),
  Credenziali e Gateway SSH, ognuna apribile e chiudibile; le sezioni vuote non compaiono e la
  ricerca filtra anche credenziali e gateway.
- **Cartelle**: tasto destro › «Nuova cartella…» (dentro la cartella selezionata, o nella radice
  dall'intestazione Connessioni; anche dal pulsante +). Le cartelle create così restano anche
  vuote; poi ci trascini dentro le connessioni. Sulla cartella: «Rinomina cartella…» (o F2) ed
  «Elimina cartella»: se contiene connessioni chiede se spostarle nella cartella superiore
  (predefinito) o eliminare tutto, con una seconda conferma che riporta il numero esatto. Le cartelle delle VM di vCenter le decide la sincronizzazione.
- **Descrizione**: tasto destro su una o più connessioni › «Descrizione…» (o il campo
  Descrizione nell'editor) per un testo più parlante mostrato accanto al nome, es.
  «HO-DC11 - Datacenter Milano». Vale anche per le VM di vCenter: la sincronizzazione aggiorna
  il nome ma non tocca la descrizione. Compare nella tabella della cartella, nella scheda della
  connessione e nella barra di stato della sessione, ed è cercata dalla ricerca del pannello,
  da Alt+Spazio e dal filtro della cartella.
- **Ordine a piacere**: trascina una voce fra due righe (compare una linea) per metterla lì;
  sopra il centro di una cartella ci entra dentro. Ogni cartella ricorda il suo ordine, le voci
  mai spostate seguono in ordine alfabetico. Si riordinano anche Preferiti, Spazi di lavoro,
  Credenziali e Gateway, ognuno dentro la propria sezione (le sezioni restano fisse). Le VM di
  vCenter si riordinano dentro la loro cartella. Tasto destro su una cartella o su
  un'intestazione › «Ordina alfabeticamente» per tornare all'ordine automatico.
- **Selezione multipla**: Ctrl+clic aggiunge o toglie una connessione, Maiusc+clic (o
  Maiusc+frecce) seleziona un intervallo, Ctrl+A tutte quelle visibili, Esc annulla. Sulla
  selezione: Connetti tutte (si aprono una alla volta), Elimina, trascinamento in una cartella,
  e dal tasto destro credenziale, preferiti, spazio di lavoro, colore e icona.
- **Pannello connessioni nascondibile**: pulsante in alto a sinistra della barra delle schede o
  **Ctrl+Maiusc+B**; sotto gli 820 px di larghezza si nasconde da solo.
- **Nascondi automaticamente** (puntina in cima al pannello, o Impostazioni › Nascondi
  automaticamente il pannello): con sessioni aperte il pannello sparisce e ricompare portando il
  mouse sul bordo sinistro (o con Ctrl+Maiusc+B / Ctrl+Maiusc+F), *sopra* la sessione, che non
  viene ridimensionata (nessun cambio di risoluzione RDP). Si richiude uscendo col mouse,
  aprendo una connessione o con Esc. Senza sessioni aperte il pannello resta fisso.
- **Colori e icone**: tasto destro su una cartella o connessione › Colore… / Icona…. Le
  connessioni ereditano il colore della cartella; il colore tinge anche la scheda aperta.
  Tasto destro su una scheda › **Colore scheda** per dare a quella scheda un colore suo
  (es. due sessioni della stessa connessione), finché resta aperta.
- **Ricerca rapida (Alt+Spazio)**: le connessioni già aperte hanno l'etichetta «aperta» (verde se
  connessa). Invio porta alla sessione già aperta (scheda o finestra separata); **Ctrl+Invio**
  (o Ctrl+clic) ne apre comunque un'altra.
- **Preferiti**: tasto destro su una connessione › Aggiungi ai preferiti. Le connessioni
  (manuali o VM del vCenter) compaiono anche nella sezione ★ Preferiti in cima al pannello,
  restando nella loro cartella; il segno sopravvive alle sincronizzazioni.
- **Copia negli appunti** (tasto destro su una connessione): nome utente, password, indirizzo IP
  e host, con la credenziale effettiva (regola o profilo, anche 1Password). La password è esclusa
  dalla cronologia degli appunti (Win+V) e viene cancellata dopo 30 secondi o all'uscita.
- **Trascinamento** di connessioni e cartelle per spostarle (non le VM di vCenter).
- **Schede**: trascinale per riordinarle; trascinandone una fuori dalla barra (o tasto destro ›
  Apri in una finestra separata) la sessione si apre in una finestra a sé. Dal menu della
  finestra (clic sull'icona o Alt+Spazio) › «Riporta nelle schede» torna nella finestra
  principale; chiudere la finestra chiude la sessione.
- **Dashboard cartella**: tabella ordinabile (nome, host, stato, utente, credenziale, ultimo
  uso); doppio clic per connettere. Cliccando l'intestazione «Connessioni» la tabella mostra
  tutte le connessioni. Il campo **Filtra** cerca solo dentro il nodo selezionato, su nome, host,
  IP, sistema operativo, stato della VM (accesa/spenta), campi vCenter, utente, credenziale e
  sottocartella (più parole = tutte devono comparire); cambiando nodo si svuota.
  Ctrl+clic e Maiusc+clic selezionano più righe, «Seleziona tutte» prende tutte quelle filtrate;
  il tasto destro sulla selezione apre il menu delle connessioni (connetti, spazio di lavoro,
  credenziale, gateway, preferiti, colore…) per tutte.
- **Overview**: con sessioni aperte, il selettore Dettagli/Overview della Dashboard mostra le
  miniature di tutte le sessioni (zoom con il cursore o Ctrl+rotellina); clic per passarci.
  Le miniature dei terminali sono dal vivo, quelle RDP sono l'ultima immagine visibile.

## Avvio delle connessioni SSH

Modifica › Opzioni › **Avvia con** sceglie il programma che apre la sessione nel terminale integrato:

- **OpenSSH (ssh.exe)**: predefinito.
- **herdr remoto**: `herdr --remote ssh://utente@host[:porta] [--session nome]`. L'interfaccia di
  herdr gira su questo PC, le sessioni sul server (herdr installato su entrambi). L'accesso usa
  OpenSSH: chiavi, `ssh-agent`, `~/.ssh/config`.
- **Comando personalizzato**, con segnaposto `{target}` (utente@host), `{user}`, `{host}`, `{port}`,
  `{name}`, `{ssh}` (percorso di ssh.exe) e `{sshargs}` (porta, chiave e argomenti ssh della
  connessione). Esempio: `{ssh} {sshargs} -t {target} tmux new -A -s main`.

La password salvata o il profilo di credenziali arrivano anche ai programmi avviati in questo
modo, se usano OpenSSH (tramite `SSH_ASKPASS`).

**Comandi dopo la connessione** (Opzioni, uno per riga, `#` per i commenti), ad esempio:

```
sudo su - root
cd /opt/apps
```

Omnix li digita nel terminale uno alla volta, quando l'output si ferma (shell pronta). Se sullo
schermo c'è una richiesta all'utente (password di `sudo`, passphrase, domande sì/no) aspetta che
tu risponda prima di inviare il comando successivo; le password non vengono mai inserite in
automatico. I comandi ripartono anche con «Riconnetti».

### Sessioni SSH persistenti (tmux, screen o herdr)

Con RDP, se la connessione cade, rientrando ritrovi le finestre aperte; con SSH di solito la shell
muore insieme alla connessione. Modifica › Opzioni › **Sessione persistente** (**tmux**,
**screen** o **herdr**) fa lo stesso per SSH: Omnix apre (o riaggancia) sul server la sessione `omnix-<id>`
della connessione, quindi comandi lunghi, editor e cronologia sopravvivono alle disconnessioni.
Con herdr Omnix esegue sul server `herdr --session omnix-<id>` (herdr va installato sul server,
di solito in `~/.local/bin`); è diverso da «Avvia con: herdr remoto», dove l'interfaccia di herdr
gira su questo PC.

- **Caduta della connessione** (rete, sospensione del PC, VPN): Omnix si riconnette da solo dopo 3
  secondi e poi ogni 15 secondi per 15 minuti (Invio = riprova subito), e ritrovi la sessione
  com'era. Se esci dalla shell (`exit`) o ti stacchi (tmux: Ctrl+B D, screen: Ctrl+A D, herdr: Ctrl+B Q) non riprova.
- **Chiudere la scheda** stacca soltanto: la sessione resta attiva sul server e la ritrovi alla
  prossima apertura (anche con gli spazi di lavoro e «Ultima sessione»). Per chiuderla davvero:
  tasto destro sulla scheda › **Termina la sessione tmux (o screen, herdr) e chiudi**
  (`tmux kill-session`, `screen -X quit`, `herdr session stop`).
- **Seconda scheda** sulla stessa connessione: usa una sessione sua (`omnix-<id>-2`), non una copia
  della prima.
- **Comandi dopo la connessione**: partono solo quando la sessione viene creata, non quando viene
  ripresa.
- **Senza il programma scelto sul server** si apre la shell normale, con un avviso nel terminale. Su Debian e
  Ubuntu si installa con `sudo apt install tmux`, su RHEL e derivate con `sudo dnf install tmux`.
- Vale solo con «Avvia con: OpenSSH» (herdr e i comandi personalizzati gestiscono le sessioni da
  sé). Funziona anche attraverso i gateway SSH. Non attivarla per apparati di rete o server
  Windows, che non hanno una shell POSIX.
- **Caratteri strani come `1;0c` all'avvio di tmux**: è un difetto di `ssh.exe` 9.5 incluso in
  Windows (Win32-OpenSSH #2275). Omnix lo rende raro, ma la correzione vera è installare
  Win32-OpenSSH 10.4 o successivo (MSI da github.com/PowerShell/Win32-OpenSSH/releases):
  Omnix usa da solo `C:\Program Files\OpenSSH\ssh.exe` se c'è, al posto di quello di sistema.
- Lo storico dello schermo lo tiene tmux: per scorrerlo con la rotellina attiva il mouse di tmux
  (`set -g mouse on` in `~/.tmux.conf`). Con il mouse di tmux attivo, Maiusc+trascina seleziona
  il testo come al solito.

**Notifica della fine dei comandi**: se un comando SSH dura almeno 10 secondi e intanto non stai
guardando quella sessione (finestra ridotta, altra scheda o altra applicazione), alla sua fine -
quando ricompare il prompt - Omnix mostra una notifica di Windows («Server: «apt upgrade»
terminato dopo 3 min 12 s»), fa lampeggiare il pulsante sulla barra delle applicazioni e mette
un pallino sulla scheda. Clic sulla notifica = si torna a quella sessione. Notifica anche la
campanella del terminale (es. `comando_lungo; tput bel`). Si disattiva da Impostazioni › Notifica
la fine dei comandi lunghi. Non vale dentro i programmi a schermo intero (vim, htop, less).

**Anteprima dall'area di notifica**: con Omnix ridotta, passando il mouse sulla sua icona accanto
all'orologio compaiono le miniature delle sessioni aperte (fino a 6), aggiornate ogni secondo: i
terminali SSH dal vivo, le sessioni RDP con l'ultima immagine vista. Il pallino colorato indica lo
stato della connessione, quello blu in alto a destra un comando terminato. Clic su una miniatura =
Omnix si riapre su quella sessione.

## Aspetto del terminale

Impostazioni (ingranaggio) › **Aspetto terminale…**: schema colori (Omnix, Campbell, One Half
Dark/Light, Solarized Dark/Light, Dracula, Nord, Gruvbox, Monokai, Tokyo Night, Catppuccin,
Verde fosforo), font a larghezza fissa installato, dimensione, forma del cursore, cronologia e
grassetto brillante, con anteprima. Le modifiche si applicano subito alle sessioni aperte.
Ogni connessione SSH può avere colori, font e dimensione propri (Modifica › Opzioni ›
Aspetto del terminale). **Ctrl+rotellina** nel terminale ingrandisce/riduce il testo della
sola sessione corrente.

## Uso

```
omnix.exe                         avvia l'applicazione
omnix.exe --connect "Nome"        apre una connessione salvata (per nome o host)
omnix.exe utente@host             connessione rapida SSH
omnix.exe host                    connessione rapida RDP
```

| Scorciatoia | Azione |
|---|---|
| Doppio clic / Invio | connetti |
| F2 / Canc | modifica / elimina |
| Ctrl+Tab, Ctrl+Shift+Tab | scheda successiva / precedente |
| Ctrl+F4 | chiudi scheda |
| Ctrl+Shift+F | cerca / connessione rapida |
| Ctrl+Shift+D | Dashboard |
| Ctrl+Shift+Invio | schermo intero (RDP) |

Nel terminale: selezione = copia, clic destro = incolla, Ctrl+Shift+C/V, Shift+PgSu/PgGiù per lo
scrollback.

## Aggiornamenti

All'avvio e poi ogni 12 ore Omnix controlla su GitHub l'ultima release pubblicata (tag `vX.Y.Z`).
Se è più recente della versione in uso lo segnala in una piccola finestra: **Novità** apre le
note di rilascio su GitHub, **Aggiorna**:

1. scarica `Omnix-Setup-X.Y.Z.exe` e ne verifica lo SHA-256 pubblicato da GitHub (se non
   corrisponde l'aggiornamento viene annullato);
2. avvia il setup in modalità silenziosa, per l'utente corrente o per tutti gli utenti come
   l'installazione in uso. Solo nel secondo caso (Omnix in Programmi) Windows chiede la conferma
   di un amministratore, mentre Omnix è ancora aperto; se viene annullata Omnix resta aperto;
3. si chiude (con le sessioni aperte, già indicate nella domanda); il setup aspetta che Omnix
   liberi l'eseguibile, lo aggiorna e lo riapre. Connessioni e impostazioni restano. Il registro
   del setup è in `%TEMP%\Omnix-update.log`.

Con **Più tardi** quella versione non viene più proposta in automatico. Da Impostazioni:
**Controlla aggiornamenti…** (subito, mostra sempre l'esito) e **Controlla gli aggiornamenti da
solo** (attiva/disattiva il controllo automatico). Il controllo legge solo l'API pubblica delle
release di GitHub: non invia dati su di te o sulle tue connessioni.

Per pubblicare una nuova versione: alzare `version` in `Cargo.toml`, creare il setup
(`installer\build.ps1`) e una release GitHub con tag `vX.Y.Z` e il setup allegato. Nelle note,
ogni voce `- testo italiano` seguita dalla riga rientrata con l'inglese: Omnix mostra la lingua
dell'interfaccia.

## Avvio con Windows

Impostazioni › **Avvia con Windows**: Omnix parte all'accesso, solo nell'area di notifica
(`omnix.exe --tray`), pronto per Alt+Spazio. È una voce nel registro dell'utente
(`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`), senza diritti di amministratore; se
l'eseguibile viene spostato, al primo avvio il percorso si aggiorna da solo.

## Dati

Le connessioni sono in `%APPDATA%\Omnix\connections.json` (senza password). Ogni giorno, al primo
salvataggio, Omnix ne copia la versione precedente in `backup\connections-AAAA-MM-GG.json`
(ultimi 10 giorni): per ripristinarne una, chiudi Omnix e copiala al posto di `connections.json`.
Può essere aperta una sola copia di Omnix per cartella dati. Se accanto
all'eseguibile esiste un `connections.json`, viene usato quello (modalità portable).

**Cartella dati nel cloud** (backup su Dropbox, Google Drive, OneDrive…): Impostazioni ›
**Cartella dati…** sposta `connections.json` e i backup nella cartella scelta e riavvia Omnix; se
lì c'è già un file (es. da un altro PC) chiede se usarlo o sostituirlo (quello sostituito finisce
in `backup`). **Riporta i dati nella cartella predefinita** torna a `%APPDATA%\Omnix`.

- Le **password non vanno nel cloud**: restano nel Gestione credenziali di Windows di ogni PC.
- Se il file viene aggiornato da fuori (sincronizzazione da un altro PC) Omnix lo ricarica da solo.
- Se all'avvio la cartella non è raggiungibile (es. Drive non ancora avviato) Omnix chiede se
  riprovare, usare per quella volta i dati locali o uscire; un file illeggibile (sincronizzazione
  in corso) non viene mai sovrascritto con un elenco vuoto.
- Restano sempre sul PC, in `%APPDATA%\Omnix`: la scelta della cartella (`location.json`),
  l'indice 1Password e il registro VNC.

## Build

Serve Rust (toolchain MSVC) e il Windows SDK:

```
cargo build --release
```

L'eseguibile risultante (`target\release\omnix.exe`) non ha dipendenze esterne.

Setup (serve [Inno Setup 6](https://jrsoftware.org/isinfo.php), es. `winget install
JRSoftware.InnoSetup`): `powershell -File installer\build.ps1` compila in release e crea
`dist\Omnix-Setup-<versione>.exe`, con la versione presa da `Cargo.toml`.

Il logo è generato da `assets/make_logo.py` (Python + Pillow): `omnix.ico` diventa l'icona
dell'eseguibile (compilata con `rc.exe` del Windows SDK, insieme alle informazioni di versione) e
i file `logo*.bgra` sono le immagini usate nell'interfaccia. Dopo una modifica al disegno:

```
python assets/make_logo.py
cargo build --release
```
