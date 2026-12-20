# Omnix per Mac — funzioni ancora da portare da Windows

Confronto con l'app Windows (`src/`). Ogni voce ha un identificativo (S = sessioni e schede, P = pannello connessioni, A = accesso, G = app) da usare per chiederla. Spuntate quelle fatte.

## Sessioni e schede
- [x] **S1** Notifiche: fine dei comandi lunghi (≥ 10 s) e campanello del terminale, pallino sulla scheda, opzione per disattivarle
- [x] **S2** Schede riordinabili trascinandole
- [x] **S3** Colore della scheda (menu della scheda)
- [x] **S4** Staccare una scheda in una finestra propria e riattaccarla
- [x] **S5** Panoramica: miniature delle sessioni aperte (⌘⇧O)
- [x] **S6** Schermo intero della sola sessione (Ctrl+Shift+Invio su Windows)
- [x] **S7** «Copia negli appunti» dal menu della scheda
- [x] **S8** «Termina la sessione tmux e chiudi»
- [x] **S9** Ctrl+Alt+Canc nel menu della scheda RDP
- [x] **S10** Riconnessione automatica delle sessioni SSH persistenti (tmux)
- [x] **S11** Stato della persistenza tmux nella barra di stato
- [x] **S12** Comandi dopo la connessione (mancavano sul Mac) e Invio per riconnettere una sessione finita

## Pannello connessioni
- [x] **P1** Cartelle per i profili di credenziali (nuova, rinomina, elimina, albero)
- [x] **P2** Cartelle per gli spazi di lavoro
- [x] **P3** «Ordina alfabeticamente» (cartelle, preferiti, credenziali, spazi di lavoro)
- [ ] **P4** «Descrizione…» modificabile dal menu contestuale
- [ ] **P5** «Connetti con client esterno» per SSH (Terminale / iTerm)
- [ ] **P6** Tabella della cartella: «Seleziona tutte», colonne Stato / Credenziale / Ultimo uso, filtro sui campi vCenter e VM accese/spente
- [ ] **P7** Editor: scelta di uno degli indirizzi IP della VM vCenter

## Accesso
- [ ] **A1** Richiesta di accesso alla connessione: scelta di un profilo o di un elemento 1Password, «usa come predefinita», «usa sempre utente e password propri»
- [ ] **A2** 1Password: accesso con Service Account (token) o server 1Password Connect

## App
- [ ] **G1** Icona nella barra dei menu (apri, ricerca rapida, esci) con miniature delle sessioni
- [ ] **G2** Scorciatoia globale per la ricerca rapida (Alt+Spazio su Windows); nella ricerca: Ctrl+Invio = nuova sessione, selezione multipla
- [ ] **G3** Controllo degli aggiornamenti (GitHub release; Sparkle o download del DMG)
- [ ] **G4** Finestra «Informazioni» (versione, autori, componenti, cartella dati)
- [ ] **G5** Tema chiaro/scuro/sistema indipendente dal sistema
- [ ] **G6** Pannello connessioni a scomparsa automatica
- [ ] **G7** Scorciatoie esplicite: F2 / Invio (rinomina, modifica), Canc (elimina) — ⌘⇧O per la panoramica è già fatta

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
