/* Omnix core: interfaccia C per l'app Swift (macOS / iPadOS).
 *
 * Tutte le funzioni che restituiscono `char *` danno una stringa UTF-8 (JSON) allocata da
 * Rust: va liberata con omnix_free. Gli argomenti `const char *` sono UTF-8 terminati da zero.
 */
#ifndef OMNIX_H
#define OMNIX_H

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

#endif
