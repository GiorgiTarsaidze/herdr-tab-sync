//! Reads the name a Claude Code session was given with `/rename`.
//!
//! Claude records each rename as a `{"type":"custom-title",...}` line in the
//! session transcript; the last one wins. Transcripts only grow, so each file
//! is read once and then only from where the previous read stopped.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::PathBuf;

use serde_json::Value;

/// Rename lines are short; longer lines are messages and are skipped unparsed.
const MAX_TITLE_LINE: usize = 4096;

#[derive(Default)]
pub struct Sessions {
    transcripts: HashMap<String, Transcript>,
}

struct Transcript {
    path: PathBuf,
    offset: u64,
    name: Option<String>,
}

impl Sessions {
    /// The session's `/rename` name, or `None` if it was never renamed.
    pub fn name(&mut self, session_id: &str) -> Option<String> {
        if !self.transcripts.contains_key(session_id) {
            let path = find_transcript(session_id)?;
            let transcript = Transcript { path, offset: 0, name: None };
            self.transcripts.insert(session_id.to_string(), transcript);
        }
        let transcript = self.transcripts.get_mut(session_id)?;
        transcript.refresh();
        transcript.name.clone()
    }
}

impl Transcript {
    fn refresh(&mut self) {
        let Ok(mut file) = File::open(&self.path) else { return };
        let len = file.metadata().map(|m| m.len()).unwrap_or(0);
        if len < self.offset {
            // Rewritten from scratch: start over.
            self.offset = 0;
            self.name = None;
        }
        if file.seek(SeekFrom::Start(self.offset)).is_err() {
            return;
        }
        let mut reader = BufReader::new(file);
        let mut line = Vec::new();
        loop {
            line.clear();
            match reader.read_until(b'\n', &mut line) {
                // Stop before a line Claude is still writing.
                Ok(n) if n > 0 && line.ends_with(b"\n") => self.offset += n as u64,
                _ => break,
            }
            if let Some(name) = rename_in(&line) {
                self.name = Some(name);
            }
        }
    }
}

fn rename_in(line: &[u8]) -> Option<String> {
    const MARKER: &[u8] = b"\"custom-title\"";
    if line.len() > MAX_TITLE_LINE || !line.windows(MARKER.len()).any(|w| w == MARKER) {
        return None;
    }
    let entry: Value = serde_json::from_slice(line).ok()?;
    if entry["type"] != "custom-title" {
        return None;
    }
    Some(entry["customTitle"].as_str()?.to_string())
}

/// Transcripts live at `<claude dir>/projects/<project>/<session id>.jsonl`.
fn find_transcript(session_id: &str) -> Option<PathBuf> {
    if session_id.is_empty() || !session_id.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
        return None;
    }
    let claude_dir = match std::env::var_os("CLAUDE_CONFIG_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(std::env::var_os("HOME")?).join(".claude"),
    };
    let file_name = format!("{session_id}.jsonl");
    std::fs::read_dir(claude_dir.join("projects"))
        .ok()?
        .flatten()
        .map(|project| project.path().join(&file_name))
        .find(|path| path.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn reads_the_latest_rename_and_only_new_lines_after() {
        let dir = std::env::temp_dir().join(format!("herdr-tab-sync-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s.jsonl");
        let mut file = File::create(&path).unwrap();
        writeln!(file, r#"{{"type":"user","message":"mentions \"custom-title\""}}"#).unwrap();
        writeln!(file, r#"{{"type":"custom-title","customTitle":"first","sessionId":"s"}}"#).unwrap();
        writeln!(file, r#"{{"type":"custom-title","customTitle":"second","sessionId":"s"}}"#).unwrap();

        let mut transcript = Transcript { path: path.clone(), offset: 0, name: None };
        transcript.refresh();
        assert_eq!(transcript.name.as_deref(), Some("second"));

        // A line still being written is not consumed yet.
        write!(file, r#"{{"type":"custom-title","customTitle":"third""#).unwrap();
        transcript.refresh();
        assert_eq!(transcript.name.as_deref(), Some("second"));
        writeln!(file, r#","sessionId":"s"}}"#).unwrap();
        transcript.refresh();
        assert_eq!(transcript.name.as_deref(), Some("third"));

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rejects_session_ids_that_are_not_ids() {
        assert_eq!(find_transcript("../../etc/passwd"), None);
        assert_eq!(find_transcript(""), None);
    }
}
