/* Omnix core: interfaccia C per l'app Swift (macOS / iPadOS).
 *
 * Tutte le funzioni che restituiscono `char *` danno una stringa UTF-8 (JSON) allocata da
 * Rust: va liberata con omnix_free. Gli argomenti `const char *` sono UTF-8 terminati da zero.
 */
#ifndef OMNIX_H
#define OMNIX_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

/* Lingua dell'interfaccia: "it", "en" oppure "" (quella delle impostazioni / del sistema). */
void omnix_set_language(const char *lang);

/* Connessioni e cartelle: {"data_path", "lang", "connections": [...], "folders": [...]} */
char *omnix_load(void);

/* Come aprire la connessione `id` (`tab` = numero della scheda sulla stessa connessione, da 1):
 * {"kind": "terminal"|"rdp"|"vnc", "title", "command", "cwd", "env": {...}, "rdp_file", "url"}
 * oppure {"error"}. Può leggere 1Password: chiamarla fuori dal thread principale. */
char *omnix_session(uint64_t id, uint32_t tab);

/* Modalità SSH_ASKPASS (variabili OMNIX_ASKPASS*): {"kind": "password"|"confirm", "answer"?} */
char *omnix_askpass(const char *prompt);

/* Crea o aggiorna una connessione (JSON con i campi da cambiare; id 0 = nuova).
 * {"id"} oppure {"error"}. */
char *omnix_save_connection(const char *json);

/* Elimina la connessione e la sua password. {"ok"} oppure {"error"} */
char *omnix_delete_connection(uint64_t id);

/* Password propria della connessione nel Portachiavi (NULL o "" = la toglie). */
void omnix_set_password(uint64_t id, const char *password);

void omnix_free(char *s);

/* Operazioni sui dati: JSON {"op": ..., ...} → JSON (con "error" se non riesce).
 * folder.create {parent, name} · folder.rename {path, name} · folder.move {path, target}
 * folder.info {path} · folder.delete {path, mode: "move_up"|"all"} · folder.style {path, color, icon}
 * conn.get {id} · conn.move {ids, target} · conn.duplicate {id} · conn.delete {ids}
 * cred.list · cred.save {id (0 = nuova), campi, password?} · cred.delete {id}
 * meta (colori, icone, profili, gateway) · settings.get · settings.set {lang?, backup_dir?, backup_keep?}
 * ui.collapse {key, collapsed} (cartella chiusa nell'albero, come su Windows)
 * data.check {dir} · data.move {dir ("" = locale), mode: "use"|"replace"} */
char *omnix_action(const char *json);

/* ---- Sessioni grafiche (VNC, RDP) ----
 *
 * Il protocollo gira in un thread di rete. Gli eventi arrivano con `cb` da quel thread
 * (`text` vale solo durante la chiamata: copiarlo). Lo schermo remoto è un'immagine BGRX a
 * 32 bit (little endian: B, G, R, X), da copiare con omnix_remote_frame dopo OMNIX_EV_FRAME. */
enum {
    OMNIX_EV_CONNECTED = 1,      /* text = nome del desktop (VNC) */
    OMNIX_EV_FRAME = 2,          /* immagine cambiata: chiamare omnix_remote_frame */
    OMNIX_EV_CLOSED = 3,         /* text = motivo */
    OMNIX_EV_NEED_PASSWORD = 4,  /* serve la password (VNC) */
    OMNIX_EV_WRONG_PASSWORD = 5,
    OMNIX_EV_CLIPBOARD = 6,      /* text = appunti del desktop remoto */
    OMNIX_EV_NEED_LOGIN = 7,     /* servono utente e password (RDP, Apple ARD) */
    OMNIX_EV_WRONG_LOGIN = 8,
    OMNIX_EV_STATUS = 9,         /* text = stato (connessione, riconnessione) */
    OMNIX_EV_CERT = 10,          /* text = JSON {host, fingerprint, reason, changed}: rispondere con omnix_remote_cert */
};

typedef struct OmnixRemote OmnixRemote;
typedef void (*omnix_remote_cb)(void *ctx, int32_t event, const char *text);

/* spec: {"id", "user"?, "password"?, "save"?, "width", "height", "scale"} (utente e password
 * scritti dall'utente dopo NEED_* / WRONG_*; senza, quelli salvati). Chiudere sempre con
 * omnix_remote_close: dopo, `cb` non viene più chiamata. */
OmnixRemote *omnix_remote_open(const char *spec, omnix_remote_cb cb, void *ctx);
void omnix_remote_close(OmnixRemote *h);

/* Copia l'immagine in buf (cap byte, servono w*h*4). Scrive sempre w e h. */
bool omnix_remote_frame(OmnixRemote *h, uint8_t *buf, size_t cap, uint32_t *w, uint32_t *hh);

/* Tastiera: keyCode del Mac, testo prodotto (characters) e senza modificatori. */
void omnix_remote_key(OmnixRemote *h, uint16_t mac_key, bool down, const char *text, const char *plain);
void omnix_remote_text(OmnixRemote *h, const char *text);
void omnix_remote_release_all(OmnixRemote *h);

/* Mouse in pixel del desktop remoto; buttons: 1 sinistro, 2 centrale, 4 destro.
 * scroll: scatti, dy > 0 = su, dx > 0 = destra. */
void omnix_remote_pointer(OmnixRemote *h, uint32_t x, uint32_t y, uint8_t buttons);
void omnix_remote_scroll(OmnixRemote *h, uint32_t x, uint32_t y, uint8_t buttons, int32_t dy, int32_t dx);

void omnix_remote_paste(OmnixRemote *h, const char *text);
/* Dimensione della vista in pixel e scala in percentuale (RDP). */
void omnix_remote_resize(OmnixRemote *h, uint32_t w, uint32_t hh, uint32_t scale);
void omnix_remote_ctrl_alt_del(OmnixRemote *h);
/* Risposta alla domanda sul certificato del server (RDP). */
void omnix_remote_cert(OmnixRemote *h, bool accept, bool remember);
/* Da chiamare spesso sul thread principale: appunti RDP con NSPasteboard. */
void omnix_remote_poll(OmnixRemote *h);

/* ---------------------------------------------------------------- terminale SSH integrato
 * Client SSH in-process (russh), per l'iPad: chiavi, password dal Portachiavi, gateway,
 * sessioni persistenti. Eventi: OMNIX_EV_CONNECTED, OMNIX_EV_CLOSED (testo),
 * OMNIX_EV_NEED_PASSWORD / OMNIX_EV_WRONG_PASSWORD (vuoto = destinazione, JSON {hop, name, user}
 * = un gateway), OMNIX_EV_NEED_LOGIN, OMNIX_EV_STATUS, OMNIX_EV_CERT (chiave dell'host: JSON
 * {host, port, fingerprint, type, changed}, rispondere con omnix_term_hostkey),
 * OMNIX_EV_DATA (byte per il terminale). Gli eventi arrivano su un altro thread. */
enum { OMNIX_EV_DATA = 11 };
/* Sessione RDP terminata normalmente dal desktop remoto (disconnessione o logoff fatti lì):
 * come OMNIX_EV_CLOSED, ma senza riconnessione automatica. */
enum { OMNIX_EV_ENDED = 12 };
typedef struct Term OmnixTerm;
typedef void (*omnix_term_cb)(void *ctx, int32_t event, const uint8_t *data, size_t len);
/* spec: JSON {id, user?, password?, save?, hop_passwords?: {"<id gateway>": "..."}, cols, rows, tab} */
OmnixTerm *omnix_term_open(const char *spec, omnix_term_cb cb, void *ctx);
void omnix_term_write(OmnixTerm *h, const uint8_t *data, size_t len);
void omnix_term_resize(OmnixTerm *h, uint32_t cols, uint32_t rows);
void omnix_term_hostkey(OmnixTerm *h, bool accept, bool remember);
void omnix_term_close(OmnixTerm *h);

#endif
