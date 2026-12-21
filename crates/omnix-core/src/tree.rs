//! Albero delle connessioni: cartelle (creare, rinominare, spostare, eliminare) e spostamento
//! o duplicazione delle connessioni. Comune all'app Windows e a quella per macOS/iPadOS.
//!
//! Le cartelle sono percorsi "A/B/C" nel campo `group` delle connessioni; quelle create a mano
//! restano anche vuote (`folder_list`). Colore/icona (`folders`) e ordine manuale (`order`)
//! seguono la cartella quando cambia nome o posto. Le VM di vCenter non si spostano: la loro
//! cartella la decide la sincronizzazione.

use crate::store::Store;

/// "A / B//C/" → "A/B/C".
pub fn norm_group(g: &str) -> String {
    g.split('/').map(|p| p.trim()).filter(|p| !p.is_empty()).collect::<Vec<_>>().join("/")
}

/// Cartella che contiene `p` ("" = radice).
pub fn parent_folder(p: &str) -> &str {
    p.rsplit_once('/').map(|(a, _)| a).unwrap_or("")
}

/// Ultimo livello del percorso.
pub fn folder_name(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}

fn inside(path: &str, g: &str) -> bool {
    g == path || g.starts_with(&format!("{path}/"))
}

fn check_name(name: &str) -> Result<String, String> {
    let n = name.trim();
    if n.is_empty() {
        return Err(t!("Il nome non può essere vuoto.", "The name cannot be empty.").into());
    }
    if n.contains('/') {
        return Err(t!("Il nome non può contenere «/».", "The name cannot contain \"/\".").into());
    }
    Ok(n.to_string())
}

const VC_MSG: (&str, &str) = (
    "Le VM importate da vCenter restano nelle cartelle decise dalla sincronizzazione (Sorgenti vCenter › Raggruppa per).",
    "VMs imported from vCenter stay in the folders set by the sync (vCenter sources › Group by).",
);

/// Cosa fare del contenuto di una cartella eliminata.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeleteMode {
    /// Connessioni e sottocartelle salgono di un livello.
    MoveUp,
    /// Elimina anche le connessioni (e le loro password).
    All,
}

/// Esito dell'eliminazione: connessioni spostate/eliminate e VM di vCenter rimaste.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Deleted {
    pub moved: usize,
    pub deleted: usize,
    pub synced_kept: usize,
}

impl Store {
    /// La cartella esiste (creata a mano o con connessioni dentro, anche in sottocartelle)?
    pub fn folder_exists(&self, path: &str) -> bool {
        let path = norm_group(path);
        self.connections.iter().any(|c| inside(&path, &norm_group(&c.group))) || self.folder_list.iter().any(|f| inside(&path, &norm_group(f)))
    }

    /// Connessioni dentro la cartella (sottocartelle comprese).
    pub fn connections_in(&self, path: &str) -> Vec<u64> {
        let path = norm_group(path);
        self.connections.iter().filter(|c| inside(&path, &norm_group(&c.group))).map(|c| c.id).collect()
    }

    /// Nuova cartella `name` dentro `parent` ("" = radice). Restituisce il percorso.
    pub fn create_folder(&mut self, parent: &str, name: &str) -> Result<String, String> {
        let name = check_name(name)?;
        let parent = norm_group(parent);
        let path = if parent.is_empty() { name.clone() } else { format!("{parent}/{name}") };
        if self.folder_exists(&path) {
            return Err(tf!("La cartella «{name}» esiste già.", "The folder \"{name}\" already exists."));
        }
        self.folder_list.push(path.clone());
        Ok(path)
    }

    /// Sposta tutto ciò che sta sotto `path` sotto `new_path` (connessioni, cartelle create a
    /// mano, colori/icone, ordine).
    fn repath(&mut self, path: &str, new_path: &str) {
        let re = |g: &str| format!("{new_path}{}", &g[path.len()..]);
        for c in self.connections.iter_mut() {
            let g = norm_group(&c.group);
            if inside(path, &g) {
                c.group = re(&g);
            }
        }
        for f in self.folder_list.iter_mut() {
            let g = norm_group(f);
            if inside(path, &g) {
                *f = re(&g);
            }
        }
        for g in self.folders.keys().filter(|g| inside(path, g)).cloned().collect::<Vec<_>>() {
            if let Some(st) = self.folders.remove(&g) {
                self.folders.insert(re(&g), st);
            }
        }
        for g in self.order.keys().filter(|g| inside(path, g)).cloned().collect::<Vec<_>>() {
            if let Some(o) = self.order.remove(&g) {
                self.order.insert(re(&g), o);
            }
        }
    }

    fn has_synced_in(&self, path: &str) -> bool {
        self.connections.iter().any(|c| inside(path, &norm_group(&c.group)) && c.is_synced())
    }

    /// Rinomina la cartella. Restituisce il nuovo percorso.
    pub fn rename_folder(&mut self, path: &str, name: &str) -> Result<String, String> {
        let path = norm_group(path);
        let name = check_name(name)?;
        let old = folder_name(&path).to_string();
        if name == old {
            return Ok(path);
        }
        let parent = parent_folder(&path).to_string();
        let mut new_path = if parent.is_empty() { name.clone() } else { format!("{parent}/{name}") };
        // Cartella radice di una sorgente vCenter/ESXi: rinominarla cambia la radice della
        // sorgente, così la sincronizzazione successiva la rispetta.
        let source_root = if parent.is_empty() { self.vcenters.iter().position(|v| v.root_folder() == path) } else { None };
        if let Some(i) = source_root {
            let new_root = crate::vcenter::VcenterSource { root: name.clone(), ..Default::default() }.root_folder();
            if let Some(other) = crate::vcenter::root_taken(&self.vcenters, self.vcenters[i].id, &new_root) {
                return Err(tf!("«{new_root}» è già la cartella radice di «{}».", "\"{new_root}\" is already the root folder of \"{}\".", other.name));
            }
            if !new_root.eq_ignore_ascii_case(&old) && self.folder_exists(&new_root) {
                return Err(tf!("Esiste già una cartella «{new_root}».", "A folder named \"{new_root}\" already exists."));
            }
            self.vcenters[i].root = new_root.clone();
            new_path = new_root;
        } else if self.has_synced_in(&path) {
            return Err(t!(
                "La cartella contiene VM di vCenter: il suo nome lo decide la sincronizzazione (Sorgenti vCenter › Raggruppa per).",
                "The folder contains vCenter VMs: its name is set by the sync (vCenter sources › Group by)."
            )
            .into());
        }
        if !name.eq_ignore_ascii_case(&old) && self.folder_exists(&new_path) {
            return Err(tf!("Esiste già una cartella «{name}».", "A folder named \"{name}\" already exists."));
        }
        self.repath(&path, &new_path);
        // Posizione nella cartella madre.
        let name = folder_name(&new_path).to_string();
        if let Some(o) = self.order.get_mut(&parent) {
            for k in o.iter_mut().filter(|k| **k == format!("f:{old}")) {
                *k = format!("f:{name}");
            }
        }
        Ok(new_path)
    }

    /// Sposta la cartella dentro `target` ("" = radice). Restituisce il nuovo percorso.
    pub fn move_folder(&mut self, path: &str, target: &str) -> Result<String, String> {
        let path = norm_group(path);
        let target = norm_group(target);
        if inside(&path, &target) {
            return Err(t!("Una cartella non può stare dentro sé stessa.", "A folder cannot go inside itself.").into());
        }
        if parent_folder(&path) == target {
            return Ok(path);
        }
        if self.has_synced_in(&path) {
            return Err(tf!(
                "La cartella contiene VM di vCenter: non si può spostare. {}",
                "The folder contains vCenter VMs and can't be moved. {}",
                t!(VC_MSG.0, VC_MSG.1)
            ));
        }
        let name = folder_name(&path).to_string();
        let new_path = if target.is_empty() { name.clone() } else { format!("{target}/{name}") };
        if self.folder_exists(&new_path) {
            return Err(tf!("Esiste già una cartella «{name}» lì.", "A folder named \"{name}\" already exists there."));
        }
        self.repath(&path, &new_path);
        if let Some(o) = self.order.get_mut(parent_folder(&path)) {
            o.retain(|k| *k != format!("f:{name}"));
        }
        Ok(new_path)
    }

    /// Elimina la cartella: il contenuto sale di un livello o viene eliminato.
    pub fn delete_folder(&mut self, path: &str, mode: DeleteMode) -> Deleted {
        let path = norm_group(path);
        let name = folder_name(&path).to_string();
        let parent = parent_folder(&path).to_string();
        let ids = self.connections_in(&path);
        let synced = ids.iter().filter(|id| self.get(**id).is_some_and(|c| c.is_synced())).count();
        let mut out = Deleted { synced_kept: synced, ..Default::default() };
        match mode {
            DeleteMode::MoveUp => {
                let re = |g: &str| {
                    let rest = g[path.len()..].trim_start_matches('/');
                    match (parent.is_empty(), rest.is_empty()) {
                        (true, _) => rest.to_string(),
                        (false, true) => parent.clone(),
                        (false, false) => format!("{parent}/{rest}"),
                    }
                };
                for c in self.connections.iter_mut().filter(|c| !c.is_synced()) {
                    let g = norm_group(&c.group);
                    if inside(&path, &g) {
                        c.group = re(&g);
                        out.moved += 1;
                    }
                }
                let mut list: Vec<String> = Vec::new();
                for f in &self.folder_list {
                    let g = norm_group(f);
                    let nf = if inside(&path, &g) { re(&g) } else { g };
                    if !nf.is_empty() && !list.contains(&nf) {
                        list.push(nf);
                    }
                }
                self.folder_list = list;
                for g in self.folders.keys().filter(|g| inside(&path, g)).cloned().collect::<Vec<_>>() {
                    if let Some(st) = self.folders.remove(&g) {
                        let ng = re(&g);
                        if g != path && !ng.is_empty() {
                            self.folders.entry(ng).or_insert(st);
                        }
                    }
                }
                for g in self.order.keys().filter(|g| inside(&path, g)).cloned().collect::<Vec<_>>() {
                    if let Some(o) = self.order.remove(&g) {
                        if g != path {
                            self.order.entry(re(&g)).or_insert(o);
                        }
                    }
                }
                if let Some(o) = self.order.get_mut(&parent) {
                    o.retain(|k| *k != format!("f:{name}"));
                }
                out.synced_kept = synced;
                return out;
            }
            DeleteMode::All => {
                for id in &ids {
                    self.remove(*id); // anche la password salvata
                }
                out.deleted = ids.len();
                out.synced_kept = 0;
            }
        }
        self.folder_list.retain(|f| !inside(&path, &norm_group(f)));
        self.folders.retain(|g, _| !inside(&path, g));
        self.order.retain(|g, _| !inside(&path, g));
        if let Some(o) = self.order.get_mut(&parent) {
            o.retain(|k| *k != format!("f:{name}"));
        }
        out
    }

    /// Sposta le connessioni nella cartella `target`. Restituisce quante sono state spostate e
    /// quante VM di vCenter sono rimaste dov'erano.
    pub fn move_connections(&mut self, ids: &[u64], target: &str) -> (usize, usize) {
        let target = norm_group(target);
        let (mut moved, mut synced) = (0, 0);
        for c in self.connections.iter_mut().filter(|c| ids.contains(&c.id)) {
            if c.is_synced() {
                synced += 1;
            } else {
                c.group = target.clone();
                moved += 1;
            }
        }
        (moved, synced)
    }

    /// Copia della connessione (password compresa), nella stessa cartella. Restituisce l'id.
    pub fn duplicate_connection(&mut self, id: u64) -> Option<u64> {
        let mut c = self.get(id).cloned()?;
        let pw = c.password();
        c.id = self.alloc_id();
        c.name = tf!("{} (copia)", "{} (copy)", c.display_name());
        // La copia di una VM del vCenter è una connessione manuale: libera da spostare e
        // modificare, e la sincronizzazione non la tocca.
        c.source.clear();
        c.vm = None;
        c.favorite = false;
        if let Some(p) = pw {
            c.set_password(Some(&p));
        }
        let new_id = c.id;
        self.upsert(c);
        Some(new_id)
    }

    /// Colore e icona della cartella (chiavi di `look`; vuoto = nessuno).
    pub fn set_folder_style(&mut self, path: &str, color: &str, icon: &str) {
        let path = norm_group(path);
        let st = crate::look::FolderStyle { color: color.to_string(), icon: icon.to_string() };
        if st.is_empty() {
            self.folders.remove(&path);
        } else {
            self.folders.insert(path, st);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Connection, Protocol};

    fn store() -> Store {
        let mut s = Store::default();
        for (name, group) in [("a", "Clienti/ACME"), ("b", "Clienti/ACME/Prod"), ("c", "Clienti"), ("d", "")] {
            let mut c = Connection::new(Protocol::Ssh);
            c.id = s.alloc_id();
            c.name = name.into();
            c.group = group.into();
            s.upsert(c);
        }
        s
    }

    fn group(s: &Store, name: &str) -> String {
        s.connections.iter().find(|c| c.name == name).unwrap().group.clone()
    }

    #[test]
    fn create_rename_move_delete() {
        let mut s = store();
        assert_eq!(s.create_folder("Clienti", "Nuova").unwrap(), "Clienti/Nuova");
        assert!(s.create_folder("Clienti", "Nuova").is_err());
        assert!(s.create_folder("", "a/b").is_err());
        assert!(s.folder_exists("Clienti/Nuova"));

        s.set_folder_style("Clienti/ACME/Prod", "red", "server");
        s.order.insert("Clienti".into(), vec!["f:ACME".into(), "c:3".into()]);
        assert_eq!(s.rename_folder("Clienti/ACME", "Contoso").unwrap(), "Clienti/Contoso");
        assert_eq!(group(&s, "a"), "Clienti/Contoso");
        assert_eq!(group(&s, "b"), "Clienti/Contoso/Prod");
        assert!(s.folders.contains_key("Clienti/Contoso/Prod"));
        assert_eq!(s.order["Clienti"][0], "f:Contoso");

        assert_eq!(s.move_folder("Clienti/Contoso", "").unwrap(), "Contoso");
        assert_eq!(group(&s, "b"), "Contoso/Prod");
        assert!(s.move_folder("Contoso", "Contoso/Prod").is_err());

        let d = s.delete_folder("Contoso", DeleteMode::MoveUp);
        assert_eq!(d.moved, 2);
        assert_eq!(group(&s, "a"), "");
        assert_eq!(group(&s, "b"), "Prod");
        assert!(s.folders.contains_key("Prod"));

        let d = s.delete_folder("Clienti", DeleteMode::All);
        assert_eq!(d.deleted, 1);
        assert!(!s.folder_exists("Clienti"));
        assert!(s.connections.iter().all(|c| c.name != "c"));
    }

    #[test]
    fn move_and_duplicate() {
        let mut s = store();
        let id = s.connections[0].id;
        assert_eq!(s.move_connections(&[id], "/Nuova/"), (1, 0));
        assert_eq!(s.get(id).unwrap().group, "Nuova");
        let copy = s.duplicate_connection(id).unwrap();
        let c = s.get(copy).unwrap();
        assert!(c.name.ends_with("(copy)") || c.name.ends_with("(copia)"));
        assert_eq!(c.group, "Nuova");
    }
}
