<div align="center">

<img src="https://raw.githubusercontent.com/GiorgiTarsaidze/herdr-tab-sync/assets/logo.svg" alt="herdr-tab-sync logo" width="96">

# herdr-tab-sync

Tab names and agent session names, kept in sync for [Herdr](https://herdr.dev).<br>
Rename a tab or `/rename` a Claude Code or Codex session, and the other follows.

<img src="https://raw.githubusercontent.com/GiorgiTarsaidze/herdr-tab-sync/assets/demo.gif" alt="Renaming a Claude Code session renames its Herdr tab, and renaming the tab renames the session" width="820">

</div>

## What it does

- Rename a tab, and the session in it gets the same name.
- `/rename` a session, and its tab gets the same name.
- Start a session in a named tab, and it takes the tab's name.
- Resume a named session, and its tab takes the session's name.

So `claude --resume` and `codex resume` find your sessions by the names you see in Herdr.

## Install

```sh
herdr plugin install GiorgiTarsaidze/herdr-tab-sync
```

The installer downloads the binary for your platform, or builds it with `cargo`
if there is none. It starts working the next time an agent starts in Herdr.

Claude Code needs nothing else. Codex needs two one-time steps:

```sh
herdr integration install codex
```

and in `~/.codex/config.toml`, so Codex shows the session name in its title:

```toml
[tui]
terminal_title = ["project-name", "thread-title"]
```

## Use

Name your tabs, or `/rename` your sessions, as usual. Both stay the same.

- Only a tab with one agent in it is synced.
- Tabs still named by their number (`1`, `2`, ...) never rename a session, and
  names the agents generate on their own never rename a tab.
- If the agent is busy when you rename its tab, the rename waits until it is idle.
- Agents outside Herdr are never touched.

## With Auto Title

[Auto Title](https://github.com/kryptamine/herdr-auto-title) names tabs on its
own, and Herdr doesn't say who renamed a tab. So while Auto Title is enabled,
tab names are not sent to sessions. `/rename` still names the tab, and a resumed
session still names its tab.

## Settings

In `~/.config/herdr/plugins/config/herdr-tab-sync/config.json`
(`herdr plugin list` shows the folder):

```json
{ "tab_to_session": false }
```

- `false`: tab names are never sent to sessions. Sessions still name their tabs.
- `true`: tab names are sent even while Auto Title is enabled.
- Not set: tab names are sent unless Auto Title is enabled.

Changes apply right away.

## Notes

- The rename is typed into the agent's prompt, so a half-written message there
  gets mixed into it.
- A new Codex session syncs after its first message, when Codex reports it to Herdr.
- Tested on Linux. macOS builds are provided but not yet tested.
- Development: `cargo build --release`, `cargo test`. Releases are tagged
  `vX.Y.Z`, matching `version` in `Cargo.toml` and `herdr-plugin.toml`.
