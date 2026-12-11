//! Profiles on disk: `profiles\*.json`, the same files and format the earlier versions use.
//!
//! v23 never writes a profile on its own: only when you edit it (or change its camera sensitivity) and the
//! change is saved. Deleting moves the file to `profiles\.trash\`, so nothing is ever lost by a misclick.

use std::path::{Path, PathBuf};

use pk_base::profiles;
use serde_json::{Value, json};

#[derive(Clone, Debug)]
pub struct ProfileInfo {
    /// file name without ".json" (the id the UI uses)
    pub id: String,
    pub name: String,
    pub package: Option<String>,
    pub controls: usize,
    pub path: PathBuf,
}

impl ProfileInfo {
    pub fn to_json(&self) -> Value {
        json!({"id": self.id, "name": self.name, "package": self.package, "controls": self.controls})
    }
}

pub struct Store {
    pub dir: PathBuf,
}

impl Store {
    pub fn new(dir: PathBuf) -> Store {
        let _ = std::fs::create_dir_all(&dir);
        Store { dir }
    }

    pub fn list(&self) -> Vec<ProfileInfo> {
        profiles::list_profiles_in(&self.dir)
            .into_iter()
            .filter_map(|path| {
                let text = std::fs::read_to_string(&path).ok()?;
                let v: Value = serde_json::from_str(&text).ok()?;
                let id = path.file_stem()?.to_string_lossy().to_string();
                Some(ProfileInfo {
                    name: v.get("name").and_then(Value::as_str).unwrap_or(&id).to_string(),
                    package: profiles::profile_package(&v),
                    controls: v.get("controls").and_then(Value::as_array).map_or(0, Vec::len),
                    id,
                    path,
                })
            })
            .collect()
    }

    pub fn path_of(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }

    pub fn exists(&self, id: &str) -> bool {
        !id.is_empty() && self.path_of(id).is_file()
    }

    /// The profile `id`, with every default filled in.
    pub fn load(&self, id: &str) -> Result<Value, String> {
        profiles::load(&self.path_of(id))
    }

    pub fn save(&self, id: &str, profile: &Value) -> Result<(), String> {
        profiles::save(profile, &self.path_of(id))
    }

    /// A free id for a profile called `name`.
    fn new_id(&self, name: &str) -> String {
        let p = profiles::path_for_in(&self.dir, name, None);
        p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "profile".into())
    }

    /// A new profile (a joystick and a camera control) called `name`. Returns its id.
    pub fn create(&self, name: &str) -> Result<String, String> {
        let name = if name.trim().is_empty() { "My game" } else { name.trim() };
        let p = profiles::new_profile(name);
        let id = self.new_id(name);
        self.save(&id, &p)?;
        Ok(id)
    }

    pub fn duplicate(&self, id: &str) -> Result<String, String> {
        let mut p = self.load(id)?;
        let name = format!("{} copy", p.get("name").and_then(Value::as_str).unwrap_or(id));
        if let Some(m) = p.as_object_mut() {
            m.insert("name".into(), json!(name));
        }
        let new_id = self.new_id(&name);
        self.save(&new_id, &p)?;
        Ok(new_id)
    }

    /// Give profile `id` a new name. The file keeps its name (other versions and settings refer to it).
    pub fn rename(&self, id: &str, name: &str) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("A profile needs a name".into());
        }
        let mut p = self.load(id)?;
        if let Some(m) = p.as_object_mut() {
            m.insert("name".into(), json!(name));
        }
        self.save(id, &p)
    }

    /// Move profile `id` to `profiles\.trash\` (never deleted for good).
    pub fn trash(&self, id: &str) -> Result<PathBuf, String> {
        let from = self.path_of(id);
        let trash = self.dir.join(".trash");
        std::fs::create_dir_all(&trash).map_err(|e| e.to_string())?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let to = trash.join(format!("{id}.{stamp}.json"));
        std::fs::rename(&from, &to).map_err(|e| format!("cannot move {}: {e}", from.display()))?;
        Ok(to)
    }

    /// Import a PhoneKey profile (`.json`, e.g. one a friend exported). `aspect` / `inset` are kept for callers that
    /// pass the phone's shape. Returns (ids to open, message).
    pub fn import(&self, path: &Path, aspect: f64, inset: f64) -> Result<(Vec<String>, String), String> {
        let _ = (aspect, inset);
        let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        if ext == "json" {
            let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
            let v: Value = serde_json::from_str(&text).map_err(|e| format!("not a profile: {e}"))?;
            if v.get("controls").is_none() {
                return Err("That JSON file is not a PhoneKey profile".into());
            }
            let p = profiles::normalize(&v);
            let name = p.get("name").and_then(Value::as_str).unwrap_or("Imported").to_string();
            let id = self.new_id(&name);
            self.save(&id, &p)?;
            return Ok((vec![id], format!("Imported '{name}'")));
        }
        Err("PhoneKey imports PhoneKey profiles (.json files)".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> Store {
        let dir = std::env::temp_dir().join(format!("pk32-store-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Store::new(dir)
    }

    #[test]
    fn create_duplicate_rename_trash() {
        let s = scratch("cycle");
        let id = s.create("Test Game").unwrap();
        assert!(s.exists(&id));
        let p = s.load(&id).unwrap();
        assert_eq!(p["name"], "Test Game");
        assert_eq!(p["controls"].as_array().unwrap().len(), 2);
        let copy = s.duplicate(&id).unwrap();
        assert_ne!(copy, id);
        assert_eq!(s.load(&copy).unwrap()["name"], "Test Game copy");
        s.rename(&copy, "Other").unwrap();
        assert_eq!(s.load(&copy).unwrap()["name"], "Other");
        assert_eq!(s.list().len(), 2);
        let moved = s.trash(&copy).unwrap();
        assert!(moved.exists());
        assert!(!s.exists(&copy));
        assert_eq!(s.list().len(), 1, "the trash folder is not listed");
    }

    #[test]
    fn the_owners_profiles_load() {
        // every real profile in the project must load and normalize
        let dir = pk_base::paths::profile_dir();
        let s = Store { dir };
        let list = s.list();
        assert!(!list.is_empty());
        for info in list {
            let p = s.load(&info.id).unwrap_or_else(|e| panic!("{}: {e}", info.id));
            assert!(p["controls"].is_array());
        }
    }
}
