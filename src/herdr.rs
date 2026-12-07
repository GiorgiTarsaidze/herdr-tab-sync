//! Minimal client for Herdr's socket API: one-shot requests and an event stream.

use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};

const TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub struct Herdr {
    socket: PathBuf,
}

impl Herdr {
    pub fn from_env() -> Option<Self> {
        let socket = std::env::var_os("HERDR_SOCKET_PATH")?;
        Some(Self { socket: socket.into() })
    }

    pub fn socket(&self) -> &Path {
        &self.socket
    }

    fn send(&self, method: &str, params: Value) -> io::Result<UnixStream> {
        let mut stream = UnixStream::connect(&self.socket)?;
        stream.set_write_timeout(Some(TIMEOUT))?;
        let request = json!({ "id": "tab-sync", "method": method, "params": params });
        stream.write_all(format!("{request}\n").as_bytes())?;
        Ok(stream)
    }

    /// Sends one request and returns its `result`. A `None` timeout waits forever.
    fn call_with(&self, method: &str, params: Value, timeout: Option<Duration>) -> io::Result<Value> {
        let stream = self.send(method, params)?;
        stream.set_read_timeout(timeout)?;
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line)?;
        parse(&line)
    }

    fn call(&self, method: &str, params: Value) -> io::Result<Value> {
        self.call_with(method, params, Some(TIMEOUT))
    }

    /// Subscribes to `types` (e.g. "tab.renamed"). The iterator ends when the
    /// server goes away and yields an error when Herdr drops the subscription.
    pub fn subscribe(&self, types: &[&str]) -> io::Result<impl Iterator<Item = io::Result<Value>>> {
        let subs: Vec<Value> = types.iter().map(|t| json!({ "type": t })).collect();
        let stream = self.send("events.subscribe", json!({ "subscriptions": subs }))?;
        let mut lines = BufReader::new(stream).lines();
        let ack = lines.next().ok_or_else(|| io::Error::other("subscription closed"))??;
        parse(&ack)?;
        Ok(lines.map(|line| {
            let event: Value = serde_json::from_str(&line?).map_err(io::Error::other)?;
            match event.get("error") {
                Some(err) => Err(io::Error::other(err.to_string())),
                None => Ok(event),
            }
        }))
    }

    pub fn pane(&self, pane_id: &str) -> io::Result<Value> {
        Ok(self.call("pane.get", json!({ "pane_id": pane_id }))?["pane"].take())
    }

    pub fn panes(&self) -> io::Result<Vec<Value>> {
        match self.call("pane.list", json!({}))?["panes"].take() {
            Value::Array(panes) => Ok(panes),
            _ => Ok(Vec::new()),
        }
    }

    pub fn tab_label(&self, tab_id: &str) -> io::Result<String> {
        let tab = self.call("tab.get", json!({ "tab_id": tab_id }))?;
        Ok(tab["tab"]["label"].as_str().unwrap_or_default().to_string())
    }

    pub fn rename_tab(&self, tab_id: &str, label: &str) -> io::Result<()> {
        self.call("tab.rename", json!({ "tab_id": tab_id, "label": label })).map(drop)
    }

    /// Whether the plugin `plugin_id` is installed and enabled.
    pub fn plugin_enabled(&self, plugin_id: &str) -> io::Result<bool> {
        let list = self.call("plugin.list", json!({}))?;
        let plugins = list["plugins"].as_array().map(Vec::as_slice).unwrap_or_default();
        Ok(plugins.iter().any(|p| p["plugin_id"] == plugin_id && p["enabled"] == true))
    }

    /// The pane's recent output, soft-wrapped lines joined.
    pub fn recent_text(&self, pane_id: &str) -> io::Result<String> {
        let params = json!({ "pane_id": pane_id, "source": "recent_unwrapped", "lines": 200 });
        let read = self.call("pane.read", params)?;
        Ok(read["read"]["text"].as_str().unwrap_or_default().to_string())
    }

    /// Blocks until the agent in `pane_id` is ready for input.
    pub fn wait_ready(&self, pane_id: &str) -> io::Result<()> {
        let params = json!({ "target": pane_id, "until": ["idle", "done"] });
        self.call_with("agent.wait", params, None).map(drop)
    }

    /// Types `text` into the agent's prompt and presses Enter.
    pub fn prompt(&self, pane_id: &str, text: &str) -> io::Result<()> {
        self.call("agent.prompt", json!({ "target": pane_id, "text": text })).map(drop)
    }
}

fn parse(line: &str) -> io::Result<Value> {
    let mut reply: Value = serde_json::from_str(line).map_err(io::Error::other)?;
    if let Some(err) = reply.get("error") {
        return Err(io::Error::other(err.to_string()));
    }
    Ok(reply["result"].take())
}
