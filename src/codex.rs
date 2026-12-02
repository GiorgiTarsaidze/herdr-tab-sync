//! Reads Codex thread names, and remembers which ones the user chose.
//!
//! Codex appends `{"id":...,"thread_name":...}` to `session_index.jsonl` on
//! every rename, including the name it generates for each new thread, and
//! stores nothing that tells the two apart. So names seen being set with
//! `/rename` are remembered in the plugin state dir; only those rename tabs.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::PathBuf;

use serde_json::Value;

pub struct Threads {
    index: Option<PathBuf>,
    offset: u64,
    names: HashMap<String, String>,
    chosen_path: Option<PathBuf>,
    /// Thread id -> name the user set.
    chosen: HashMap<String, String>,
}

impl Threads {
    pub fn load() -> Self {
        let codex_home = std::env::var_os("CODEX_HOME")
            .map(PathBuf::from)
            .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".codex")));
        let chosen_path = std::env::var_os("HERDR_PLUGIN_STATE_DIR").map(|dir| PathBuf::from(dir).join("codex-names.json"));
        let chosen = (chosen_path.as_ref())
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            index: codex_home.map(|home| home.join("session_index.jsonl")),
            offset: 0,
            names: HashMap::new(),
            chosen_path,
            chosen,
        }
    }

    /// The thread's current name, whoever set it.
    pub fn name(&mut self, thread_id: &str) -> Option<String> {
        self.refresh();
        self.names.get(thread_id).cloned()
    }

    pub fn is_chosen(&self, thread_id: &str, name: &str) -> bool {
        self.chosen.get(thread_id).is_some_and(|chosen| chosen == name)
    }

    pub fn mark_chosen(&mut self, thread_id: &str, name: &str) {
        if self.is_chosen(thread_id, name) {
            return;
        }
        self.chosen.insert(thread_id.to_string(), name.to_string());
        if let Some(path) = &self.chosen_path {
            let json = serde_json::to_vec(&self.chosen).unwrap_or_default();
            if let Err(err) = std::fs::write(path, json) {
                eprintln!("saving {}: {err}", path.display());
            }
        }
    }

    fn refresh(&mut self) {
        let Some(Ok(mut file)) = self.index.as_ref().map(File::open) else { return };
        let len = file.metadata().map(|m| m.len()).unwrap_or(0);
        if len < self.offset {
            self.offset = 0;
            self.names.clear();
        }
        if file.seek(SeekFrom::Start(self.offset)).is_err() {
            return;
        }
        let mut reader = BufReader::new(file);
        let mut line = Vec::new();
        loop {
            line.clear();
            match reader.read_until(b'\n', &mut line) {
                // Stop before a line Codex is still writing.
                Ok(n) if n > 0 && line.ends_with(b"\n") => self.offset += n as u64,
                _ => break,
            }
            let Ok(entry) = serde_json::from_slice::<Value>(&line) else { continue };
            if let (Some(id), Some(name)) = (entry["id"].as_str(), entry["thread_name"].as_str()) {
                self.names.insert(id.to_string(), name.to_string());
            }
        }
    }
}

/// What Codex prints when the user renames a thread with `/rename`.
pub fn renamed_message(name: &str) -> String {
    format!("Session renamed to {name}.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn latest_name_wins_and_chosen_names_persist() {
        let dir = std::env::temp_dir().join(format!("herdr-tab-sync-codex-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let index = dir.join("session_index.jsonl");
        let mut file = File::create(&index).unwrap();
        writeln!(file, r#"{{"id":"a","thread_name":"first message","updated_at":"x"}}"#).unwrap();
        writeln!(file, r#"{{"id":"a","thread_name":"Generated title","updated_at":"x"}}"#).unwrap();

        let chosen_path = dir.join("codex-names.json");
        let mut threads = Threads {
            index: Some(index),
            offset: 0,
            names: HashMap::new(),
            chosen_path: Some(chosen_path.clone()),
            chosen: HashMap::new(),
        };
        assert_eq!(threads.name("a").as_deref(), Some("Generated title"));
        assert!(!threads.is_chosen("a", "Generated title"));

        writeln!(file, r#"{{"id":"a","thread_name":"my task","updated_at":"x"}}"#).unwrap();
        assert_eq!(threads.name("a").as_deref(), Some("my task"));
        threads.mark_chosen("a", "my task");
        let saved: HashMap<String, String> = serde_json::from_slice(&std::fs::read(&chosen_path).unwrap()).unwrap();
        assert_eq!(saved.get("a").map(String::as_str), Some("my task"));

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
