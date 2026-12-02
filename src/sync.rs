//! The sync rules.
//!
//! A tab and a session are linked when the tab has exactly one agent pane and
//! that agent is Claude Code or Codex with a known session. Tabs still named by
//! their number count as unnamed. Only names the user chose rename a tab, never
//! names the agent generated.
//!
//! - Tab renamed: `/rename <tab name>` is typed into the agent once it is idle.
//! - Session renamed (the agent retitles its pane): the tab takes the name.
//! - Session first seen in a named tab without a chosen name: it takes the tab name.
//! - Session first seen with a chosen name (resumed): the tab takes it.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use serde_json::Value;

use crate::herdr::Herdr;
use crate::{claude, codex};

pub const EVENTS: &[&str] = &["tab.renamed", "pane.updated", "pane.agent_detected", "pane.closed"];

#[derive(Clone)]
pub struct Sync {
    herdr: Arc<Herdr>,
    state: Arc<Mutex<State>>,
}

struct State {
    claude: claude::Sessions,
    codex: codex::Threads,
    /// Pane -> tab name being sent to its session. While set, that pane's
    /// title changes do not rename the tab back to the old session name.
    pending: HashMap<String, String>,
    /// Sessions already linked once, so the first-seen rules apply once.
    seen: HashSet<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Agent {
    Claude,
    Codex,
}

struct Linked {
    agent: Agent,
    pane_id: String,
    session_id: String,
}

impl State {
    /// The session's current name, whoever set it.
    fn name(&mut self, linked: &Linked) -> Option<String> {
        match linked.agent {
            Agent::Claude => self.claude.name(&linked.session_id),
            Agent::Codex => self.codex.name(&linked.session_id),
        }
    }

    /// Whether `name` is known to be chosen by the user. Claude only records
    /// names set with `/rename`; Codex also records generated ones.
    fn is_chosen(&self, linked: &Linked, name: &str) -> bool {
        match linked.agent {
            Agent::Claude => true,
            Agent::Codex => self.codex.is_chosen(&linked.session_id, name),
        }
    }

    fn mark_chosen(&mut self, linked: &Linked, name: &str) {
        if linked.agent == Agent::Codex {
            self.codex.mark_chosen(&linked.session_id, name);
        }
    }
}

impl Sync {
    pub fn new(herdr: Herdr) -> Self {
        let state = State {
            claude: claude::Sessions::default(),
            codex: codex::Threads::load(),
            pending: HashMap::new(),
            seen: HashSet::new(),
        };
        Self { herdr: Arc::new(herdr), state: Arc::new(Mutex::new(state)) }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Applies the rules to every tab with an agent, for state that changed
    /// while no listener was running.
    pub fn reconcile_all(&self) {
        let panes = self.herdr.panes().unwrap_or_default();
        let mut tabs: Vec<&str> = (panes.iter())
            .filter(|pane| pane["agent"].is_string())
            .filter_map(|pane| pane["tab_id"].as_str())
            .collect();
        tabs.sort_unstable();
        tabs.dedup();
        for tab_id in tabs {
            self.tab_changed(tab_id);
        }
    }

    pub fn handle(&self, event: &Value) {
        let data = &event["data"];
        match event["event"].as_str() {
            Some("tab_renamed") => {
                if let (Some(tab_id), Some(label)) = (data["tab_id"].as_str(), data["label"].as_str()) {
                    self.tab_renamed(tab_id, label);
                }
            }
            // Sent when a pane's terminal title changes, which is how the
            // agents show a new session name.
            Some("pane_updated") => {
                if let Some(tab_id) = data["pane"]["tab_id"].as_str() {
                    self.tab_changed(tab_id);
                }
            }
            // Sent when an agent starts or exits. An exit can leave the tab
            // with one agent, which is then linked to it.
            Some("pane_agent_detected") => {
                let pane = data["pane_id"].as_str().and_then(|id| self.herdr.pane(id).ok());
                if let Some(tab_id) = pane.as_ref().and_then(|pane| pane["tab_id"].as_str()) {
                    self.tab_changed(tab_id);
                }
            }
            // The closed pane's tab is unknown, so check them all.
            Some("pane_closed") => self.reconcile_all(),
            _ => {}
        }
    }

    fn tab_renamed(&self, tab_id: &str, label: &str) {
        if !is_named(label) {
            return;
        }
        let Some(linked) = self.linked_in_tab(tab_id) else { return };
        {
            let mut state = self.lock();
            state.seen.insert(linked.session_id.clone());
            // Also true right after this listener renamed the tab itself.
            if state.name(&linked).as_deref() == Some(label) {
                return;
            }
        }
        self.request_session_rename(linked, label);
    }

    fn tab_changed(&self, tab_id: &str) {
        let Some(linked) = self.linked_in_tab(tab_id) else { return };
        let Ok(label) = self.herdr.tab_label(tab_id) else { return };
        let (name, chosen, first_seen) = {
            let mut state = self.lock();
            if state.pending.contains_key(&linked.pane_id) {
                return;
            }
            let first_seen = state.seen.insert(linked.session_id.clone());
            let name = state.name(&linked);
            let chosen = name.as_ref().is_some_and(|name| state.is_chosen(&linked, name));
            (name, chosen, first_seen)
        };
        match name {
            Some(name) if name == label => {}
            Some(name) if chosen || self.renamed_on_screen(&linked, &name) => {
                self.lock().mark_chosen(&linked, &name);
                match self.herdr.rename_tab(tab_id, &name) {
                    Ok(()) => eprintln!("{tab_id}: tab renamed to {name:?}"),
                    Err(err) => eprintln!("{tab_id}: tab rename failed: {err}"),
                }
            }
            _ if first_seen && is_named(&label) => self.request_session_rename(linked, &label),
            _ => {}
        }
    }

    /// Codex prints a confirmation when the user renames a thread, and nothing
    /// when it names one itself.
    fn renamed_on_screen(&self, linked: &Linked, name: &str) -> bool {
        linked.agent == Agent::Codex
            && (self.herdr.recent_text(&linked.pane_id))
                .is_ok_and(|text| text.contains(&codex::renamed_message(name)))
    }

    fn request_session_rename(&self, linked: Linked, label: &str) {
        let already_waiting = self.lock().pending.insert(linked.pane_id.clone(), label.to_string()).is_some();
        if !already_waiting {
            let sync = self.clone();
            thread::spawn(move || sync.rename_session(linked));
        }
    }

    /// Waits until the agent is idle, types `/rename`, then waits for the agent
    /// to record the name. Sends the newer name if the tab is renamed meanwhile.
    fn rename_session(&self, linked: Linked) {
        let pane_id = &linked.pane_id;
        loop {
            if let Err(err) = self.herdr.wait_ready(pane_id) {
                eprintln!("{pane_id}: gave up waiting for the agent: {err}");
                break;
            }
            let Some(label) = self.lock().pending.get(pane_id).cloned() else { return };
            if let Err(err) = self.herdr.prompt(pane_id, &format!("/rename {label}")) {
                eprintln!("{pane_id}: /rename failed: {err}");
                break;
            }
            eprintln!("{pane_id}: session renamed to {label:?}");
            for _ in 0..40 {
                thread::sleep(Duration::from_millis(250));
                if self.lock().name(&linked).as_deref() == Some(label.as_str()) {
                    break;
                }
            }
            let mut state = self.lock();
            if state.pending.get(pane_id) == Some(&label) {
                state.mark_chosen(&linked, &label);
                state.pending.remove(pane_id);
                return;
            }
        }
        self.lock().pending.remove(pane_id);
    }

    /// The tab's agent session, if the tab holds exactly one agent pane.
    fn linked_in_tab(&self, tab_id: &str) -> Option<Linked> {
        let panes = self.herdr.panes().ok()?;
        let mut agents = panes.iter().filter(|p| p["tab_id"] == tab_id && p["agent"].is_string());
        let (Some(pane), None) = (agents.next(), agents.next()) else { return None };
        let session = &pane["agent_session"];
        let agent = match pane["agent"].as_str()? {
            "claude" => Agent::Claude,
            "codex" => Agent::Codex,
            _ => return None,
        };
        if session["agent"] != pane["agent"] || session["kind"] != "id" {
            return None;
        }
        Some(Linked {
            agent,
            pane_id: pane["pane_id"].as_str()?.to_string(),
            session_id: session["value"].as_str()?.to_string(),
        })
    }
}

/// Herdr names new tabs by their number; those count as unnamed.
fn is_named(label: &str) -> bool {
    let label = label.trim();
    !label.is_empty() && !label.bytes().all(|b| b.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::is_named;

    #[test]
    fn numbered_tabs_are_unnamed() {
        assert!(!is_named("3"));
        assert!(!is_named("12"));
        assert!(!is_named(" "));
        assert!(is_named("telavi"));
        assert!(is_named("v2"));
    }
}
