//! The launch flags a host may pass a Claude session or helper, and
//! the settings and MCP files the library passes in their place.
//!
//! `--settings` may carry hooks and nothing else: any other key could
//! set the permission the class alone decides (`permissions`,
//! `defaultMode`, `sandbox`, `env`, `apiKeyHelper`, …), so it is refused
//! by name.  The host's hooks and marspot's own (the pane-name hooks of
//! `marspot-peer claude-hook`) go into one file the library writes per
//! session, so marspot keeps working under `--setting-sources ""`, which
//! leaves out the user's settings and with them the hooks the app put
//! there.  That file also sets `crossSessionInbound` to "accept", as
//! the app does in the accounts' settings, unless the user settings the
//! session reads name a value of their own, or its project settings a
//! stricter one.  Likewise the host's `--mcp-config` servers and marspot's own
//! server (`marspot-peer mcp`, which reaches the host through
//! `MARSPOT_CONTROL`) go into one MCP file.  Both are written again on
//! every launch, from the flags as the host gave them, and removed with
//! the session.
//!
//! The class is never read from any of this: the launch line states it
//! with its own flag after the files are read.

use std::path::{Path, PathBuf};

use marspot_json::{Value, obj};

use crate::error::{Error, Refusal};
use crate::meta::Meta;
use crate::root::Root;
use crate::types::Control;

/// What a flag takes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Takes {
    Nothing,
    One,
    /// every word up to the next flag
    Many,
}

/// Flags that do not touch permission; replayed whenever the agent is
/// started again.
fn carried(flag: &str) -> Option<Takes> {
    match flag {
        "--append-system-prompt" | "--append-system-prompt-file" | "--system-prompt-file" | "--setting-sources"
        | "--settings" | "--effort" => Some(Takes::One),
        "--add-dir" | "--mcp-config" | "--tools" => Some(Takes::Many),
        "--strict-mcp-config" | "--disable-slash-commands" => Some(Takes::Nothing),
        _ => None,
    }
}

fn not_allowed(flag: &str) -> Error {
    Error::Refused { why: Refusal::FlagNotAllowed { flag: flag.to_string() } }
}

/// `args` split into flags, each with its values; a permission flag
/// or any other flag off the list is refused by name.
fn groups(args: &[String]) -> Result<Vec<(String, Vec<String>)>, Error> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let w = &args[i];
        let (name, inline) = match w.split_once('=') {
            Some((n, v)) => (n, Some(v.to_string())),
            None => (w.as_str(), None),
        };
        let takes = carried(name).ok_or_else(|| not_allowed(name))?;
        i += 1;
        let mut values: Vec<String> = inline.into_iter().collect();
        if takes == Takes::Nothing && !values.is_empty() {
            return Err(not_allowed(name));
        }
        if takes != Takes::Nothing && values.is_empty() {
            let first = args.get(i).ok_or_else(|| not_allowed(name))?;
            values.push(first.clone());
            i += 1;
            while takes == Takes::Many && i < args.len() && !args[i].starts_with('-') {
                values.push(args[i].clone());
                i += 1;
            }
        }
        out.push((name.to_string(), values));
    }
    Ok(out)
}

/// What a launch passes beside the class: the host's flags but its
/// settings and MCP files, and what those files held.
pub(crate) struct Plan {
    pub pass: Vec<String>,
    /// the host's hooks, by event
    pub hooks: Vec<(String, Vec<Value>)>,
    /// the host's MCP servers, by name
    pub servers: Vec<(String, Value)>,
}

fn bad_file(flag: &str, value: &str, why: impl Into<String>) -> Error {
    Error::Refused { why: Refusal::LaunchFile { flag: flag.to_string(), value: value.to_string(), why: why.into() } }
}

/// A `--settings` or `--mcp-config` value: a JSON object written out,
/// or a file holding one.
fn read_json(flag: &str, value: &str) -> Result<Vec<(String, Value)>, Error> {
    let text = if value.trim_start().starts_with('{') {
        value.to_string()
    } else {
        std::fs::read_to_string(value).map_err(|e| bad_file(flag, value, e.to_string()))?
    };
    match marspot_json::parse(&text) {
        Ok(Value::Obj(kv)) => Ok(kv),
        Ok(_) => Err(bad_file(flag, value, "not a JSON object")),
        Err(e) => Err(bad_file(flag, value, format!("not JSON: {e:?}"))),
    }
}

/// Check `args` and read the files they name.  `with_marspot`: marspot's
/// server joins the MCP file, so the host may not name one `marspot`.
pub(crate) fn plan(args: &[String], with_marspot: bool) -> Result<Plan, Error> {
    let mut plan = Plan { pass: Vec::new(), hooks: Vec::new(), servers: Vec::new() };
    for (flag, values) in groups(args)? {
        match flag.as_str() {
            "--settings" => {
                for (key, v) in read_json(&flag, &values[0])? {
                    if key != "hooks" {
                        return Err(Error::Refused { why: Refusal::SettingNotAllowed { key } });
                    }
                    let Value::Obj(events) = v else { return Err(bad_file(&flag, &values[0], "hooks is not an object")) };
                    for (event, list) in events {
                        let Value::Arr(list) = list else {
                            return Err(bad_file(&flag, &values[0], format!("hooks.{event} is not a list")));
                        };
                        match plan.hooks.iter_mut().find(|(e, _)| *e == event) {
                            Some((_, have)) => have.extend(list),
                            None => plan.hooks.push((event, list)),
                        }
                    }
                }
            }
            "--mcp-config" => {
                for value in &values {
                    for (key, v) in read_json(&flag, value)? {
                        if key != "mcpServers" {
                            return Err(bad_file(&flag, value, format!("unknown key {key}")));
                        }
                        let Value::Obj(servers) = v else { return Err(bad_file(&flag, value, "mcpServers is not an object")) };
                        for (name, server) in servers {
                            if with_marspot && name == MARSPOT_SERVER {
                                return Err(bad_file(&flag, value, "the server name marspot is the library's own"));
                            }
                            plan.servers.retain(|(n, _)| *n != name);
                            plan.servers.push((name, server));
                        }
                    }
                }
            }
            _ => {
                plan.pass.push(flag);
                plan.pass.extend(values);
            }
        }
    }
    Ok(plan)
}

const MARSPOT_SERVER: &str = "marspot";

/// Whether marspot's MCP server joins a session's MCP file: asked for,
/// and with a control socket for it to reach (without one it would
/// reach the app's).
pub(crate) fn wants_server(m: &Meta) -> bool {
    m.reach.marspot_mcp && m.reach.control != Control::None
}

/// The `marspot-peer` the hooks and the MCP server run: the one named
/// by `MARSPOT_PEER_BIN`, beside this program, or the one install-local
/// puts in `~/.local/bin`.
pub(crate) fn peer_bin() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("MARSPOT_PEER_BIN") {
        return Some(PathBuf::from(p));
    }
    let beside = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.join("marspot-peer")));
    let home = std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/bin/marspot-peer"));
    beside.into_iter().chain(home).find(|p| p.is_file())
}

pub(crate) fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// `args` as a session keeps them: each flag with its values as
/// separate words, and the `--settings` and `--mcp-config` files made
/// absolute against this process's working directory now, so a restore
/// reads the same files from wherever the host runs then.  A value
/// written out as JSON is kept as it is.
pub(crate) fn absolute(args: &[String]) -> Result<Vec<String>, Error> {
    let mut out = Vec::new();
    for (flag, values) in groups(args)? {
        let is_file = flag == "--settings" || flag == "--mcp-config";
        out.push(flag);
        for v in values {
            let keep = !is_file || v.trim_start().starts_with('{') || v.is_empty();
            out.push(if keep { v } else { std::path::absolute(&v)?.to_string_lossy().into_owned() });
        }
    }
    Ok(out)
}

/// The MCP file's text; `None` when it would name no server.
fn mcp_text(plan: &Plan, peer: &Path, with_marspot: bool) -> Option<String> {
    let mut servers = plan.servers.clone();
    if with_marspot {
        let entry = obj([("command", Value::from(peer.to_string_lossy().as_ref())), ("args", Value::Arr(vec![Value::from("mcp")]))]);
        servers.push((MARSPOT_SERVER.to_string(), entry));
    }
    (!servers.is_empty() || plan.pass.iter().any(|a| a == "--strict-mcp-config"))
        .then(|| obj([("mcpServers", Value::Obj(servers))]).to_json())
}

/// Written whole or not at all, readable by this user only: an MCP
/// file may carry a server's token.
fn write_file(path: &Path, text: &str) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = path.with_extension("tmp");
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
    std::io::Write::write_all(&mut f, text.as_bytes())?;
    std::fs::rename(&tmp, path)
}

/// `dir` made if missing, readable by this user only.
pub(crate) fn private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

/// The flags session `m` is launched with beside its class: its own,
/// read again now, with the files written for this launch in place of
/// the host's settings and MCP files.  `peer`: what [`peer_bin`] found;
/// without it the session would run without marspot's hooks, so the
/// launch is refused.
pub(crate) fn launch_args(root: &Root, m: &Meta, peer: Option<&Path>) -> Result<Vec<String>, Error> {
    let peer = peer.ok_or(Error::Refused { why: Refusal::NoPeer })?;
    let with_marspot = wants_server(m);
    let plan = plan(&m.args, with_marspot)?;
    let dir = root.launch_dir(m.id.0);
    private_dir(&dir)?;
    let mut out = plan.pass.clone();
    let settings = dir.join("settings.json");
    let (read, person_set) = (crate::launch_hooks::read_hooks(m, &plan), crate::launch_hooks::person_set_inbound(m, &plan));
    write_file(&settings, &crate::launch_hooks::settings_text(&plan, &read, person_set, peer))?;
    out.extend(["--settings".to_string(), settings.to_string_lossy().into_owned()]);
    let mcp = dir.join("mcp.json");
    match mcp_text(&plan, peer, with_marspot) {
        Some(text) => {
            write_file(&mcp, &text)?;
            out.extend(["--mcp-config".to_string(), mcp.to_string_lossy().into_owned()]);
        }
        None => {
            let _ = std::fs::remove_file(&mcp);
        }
    }
    Ok(out)
}

#[cfg(test)]
#[path = "launch_args_tests.rs"]
mod tests;
