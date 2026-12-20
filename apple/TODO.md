# Omnix per Mac — funzioni ancora da portare da Windows

Confronto con l'app Windows (`src/`). Spuntate quelle fatte; in corso quelle con *(in corso)*.

## Sessioni e schede
- [ ] Notifiche: fine dei comandi lunghi (≥ 10 s) e campanello del terminale, pallino sulla scheda, opzione per disattivarle *(in corso)*
- [ ] Schede riordinabili trascinandole *(in corso)*
- [ ] Colore della scheda (menu della scheda) *(in corso)*
- [ ] Staccare una scheda in una finestra propria e riattaccarla *(in corso)*
- [ ] Panoramica: miniature delle sessioni aperte (⌘⇧O) *(in corso)*
- [ ] Schermo intero della sola sessione (Ctrl+Shift+Invio su Windows)
- [ ] «Copia negli appunti» dal menu della scheda
- [ ] «Termina la sessione tmux e chiudi»
- [ ] Ctrl+Alt+Canc nel menu della scheda RDP
- [ ] Riconnessione automatica delle sessioni SSH persistenti (tmux)
- [ ] Stato della persistenza tmux nella barra di stato

## Pannello connessioni
- [ ] Cartelle per i profili di credenziali (nuova, rinomina, elimina, albero) *(in corso)*
- [ ] Cartelle per gli spazi di lavoro *(in corso)*
- [ ] «Ordina alfabeticamente» (cartelle, preferiti, credenziali, spazi di lavoro) *(in corso)*
- [ ] «Descrizione…» modificabile dal menu contestuale
- [ ] «Connetti con client esterno» per SSH (Terminale / iTerm)
- [ ] Tabella della cartella: «Seleziona tutte», colonne Stato / Credenziale / Ultimo uso, filtro sui campi vCenter e VM accese/spente
- [ ] Editor: scelta di uno degli indirizzi IP della VM vCenter

## Accesso
- [ ] Richiesta di accesso alla connessione: scelta di un profilo o di un elemento 1Password, «usa come predefinita», «usa sempre utente e password propri»
- [ ] 1Password: accesso con Service Account (token) o server 1Password Connect

## App
- [ ] Icona nella barra dei menu (apri, ricerca rapida, esci) con miniature delle sessioni
- [ ] Scorciatoia globale per la ricerca rapida (Alt+Spazio su Windows); nella ricerca: Ctrl+Invio = nuova sessione, selezione multipla
- [ ] Controllo degli aggiornamenti (GitHub release; Sparkle o download del DMG)
- [ ] Finestra «Informazioni» (versione, autori, componenti, cartella dati)
- [ ] Tema chiaro/scuro/sistema indipendente dal sistema
- [ ] Pannello connessioni a scomparsa automatica
- [ ] Scorciatoie: ⌘⇧O (panoramica), F2 / Invio (rinomina, modifica), Canc (elimina) esplicite

## Fatte
- [x] Icone come su Windows, anche nei menu contestuali
- [x] Copia utente/password (svuotata dopo 30 s), credenziale, gateway ed elemento 1Password dal menu contestuale anche su più connessioni
- [x] Elemento 1Password nell'editor e nei profili (vault ed elemento), «Verifica»
- [x] Duplica / copia dei profili di credenziali
- [x] Riconnessione automatica RDP, opzioni RDP (incolla file trascinati, avviso certificato)
- [x] Avvio all'accesso
- [x] Domanda all'avvio per riaprire le sessioni, «Ultima sessione»
- [x] File trascinati su una sessione RDP
- [x] Trasferimento file SSH (upload trascinando, download dal menu del tasto destro)
- [x] vCenter: scelta dei custom attribute dall'elenco
