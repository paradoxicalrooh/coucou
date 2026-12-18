// Terminal CLI profiles for launching interactive agent sessions from the notch.
// Registry covers Claude Code, Antigravity (agy), Codex, Gemini CLI, Cursor,
// Copilot CLI, OpenCode, and a user-defined Custom CLI.

use std::path::Path;
use std::process::Command;

use serde::{Deserialize, Serialize};
use tauri::State;

use crate::settings::Settings;
use crate::{platform, Shared};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AgentProfile {
    pub id: String,
    pub name: String,
    pub command: String,
    pub extra_args: Vec<String>,
    pub prompt_flag: Option<String>,
    pub is_installed: bool,
    pub resolved_path: Option<String>,
}

#[derive(Debug, Clone, Copy)]
struct BuiltinProfile {
    id: &'static str,
    name: &'static str,
    bins: &'static [&'static str],
    prompt_flag: Option<&'static str>,
}

const BUILTINS: &[BuiltinProfile] = &[
    BuiltinProfile {
        id: "claude",
        name: "Claude Code",
        bins: &["claude"],
        prompt_flag: None,
    },
    BuiltinProfile {
        id: "antigravity",
        name: "Antigravity",
        bins: &["agy"],
        prompt_flag: None,
    },
    BuiltinProfile {
        id: "codex",
        name: "Codex",
        bins: &["codex"],
        prompt_flag: None,
    },
    BuiltinProfile {
        id: "gemini",
        name: "Gemini CLI",
        bins: &["gemini"],
        prompt_flag: Some("-i"),
    },
    BuiltinProfile {
        id: "cursor",
        name: "Cursor",
        bins: &["cursor-agent", "agent"],
        prompt_flag: None,
    },
    BuiltinProfile {
        id: "copilot",
        name: "Copilot CLI",
        bins: &["copilot"],
        prompt_flag: Some("-i"),
    },
    BuiltinProfile {
        id: "opencode",
        name: "OpenCode",
        bins: &["opencode"],
        prompt_flag: Some("--prompt"),
    },
];

/// Resolves a CLI binary name on %PATH% / common user-local bin folders without
/// ever flashing a console window.
pub fn resolve_binary(bin: &str) -> Option<String> {
    let trimmed = bin.trim();
    if trimmed.is_empty() {
        return None;
    }
    let path = Path::new(trimmed);
    if path.is_absolute() {
        return path.is_file().then(|| trimmed.to_string());
    }
    if let Some(found) = platform::cli_candidates(trimmed).into_iter().next() {
        return Some(found.to_string_lossy().to_string());
    }
    #[cfg(windows)]
    {
        if !trimmed.contains(['/', '\\']) {
            let mut cmd = Command::new("where.exe");
            cmd.arg(trimmed);
            platform::no_console(&mut cmd);
            if let Ok(out) = cmd.output() {
                if out.status.success() {
                    let stdout = String::from_utf8_lossy(&out.stdout);
                    if let Some(first) = stdout.lines().map(str::trim).find(|l| !l.is_empty()) {
                        if Path::new(first).is_file() {
                            return Some(first.to_string());
                        }
                    }
                }
            }
        }
    }
    None
}

/// Splits custom arguments respecting simple single and double quotes.
pub fn split_args(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for c in raw.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => cur.push(c),
            None if c == '\'' || c == '"' => quote = Some(c),
            None if c.is_whitespace() => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            None => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

pub fn profiles_for(settings: &Settings) -> Vec<AgentProfile> {
    let mut list: Vec<AgentProfile> = BUILTINS
        .iter()
        .map(|b| {
            let resolved = b
                .bins
                .iter()
                .find_map(|bin| resolve_binary(bin).map(|path| ((*bin).to_string(), path)));
            let (command, resolved_path, is_installed) = match resolved {
                Some((cmd, path)) => (cmd, Some(path), true),
                None => (b.bins[0].to_string(), None, false),
            };
            AgentProfile {
                id: b.id.to_string(),
                name: b.name.to_string(),
                command,
                extra_args: Vec::new(),
                prompt_flag: b.prompt_flag.map(str::to_string),
                is_installed,
                resolved_path,
            }
        })
        .collect();

    let custom_cmd = settings.custom_terminal_command.trim().to_string();
    let custom_args = split_args(&settings.custom_terminal_args);
    let custom_resolved = if custom_cmd.is_empty() {
        None
    } else {
        resolve_binary(&custom_cmd)
    };
    list.push(AgentProfile {
        id: "custom".to_string(),
        name: "Custom CLI".to_string(),
        command: custom_cmd,
        extra_args: custom_args,
        prompt_flag: None,
        is_installed: custom_resolved.is_some(),
        resolved_path: custom_resolved,
    });
    list
}

/// Active terminal profile selected in Settings -> Agents (falls back to Claude).
pub fn active_profile(settings: &Settings) -> AgentProfile {
    let wanted = settings.default_terminal_agent.trim();
    let profiles = profiles_for(settings);
    if wanted == "custom" {
        if let Some(custom) = profiles.iter().find(|p| p.id == "custom" && !p.command.is_empty()) {
            return custom.clone();
        }
    } else if let Some(found) = profiles.iter().find(|p| p.id == wanted) {
        return found.clone();
    }
    profiles
        .into_iter()
        .find(|p| p.id == "claude")
        .unwrap_or(AgentProfile {
            id: "claude".into(),
            name: "Claude Code".into(),
            command: "claude".into(),
            extra_args: Vec::new(),
            prompt_flag: None,
            is_installed: false,
            resolved_path: None,
        })
}

#[tauri::command]
pub fn list_agent_profiles(shared: State<Shared>) -> Vec<AgentProfile> {
    let settings = shared.settings.lock().unwrap().clone();
    profiles_for(&settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_args_handles_quotes_and_spaces() {
        assert_eq!(split_args(""), Vec::<String>::new());
        assert_eq!(split_args("--model gpt-5 --flag 'hello world'"), vec!["--model", "gpt-5", "--flag", "hello world"]);
        assert_eq!(split_args(r#"--dir "C:\My Code""#), vec!["--dir", r"C:\My Code"]);
    }

    #[test]
    fn profiles_include_all_expected_agents_and_fall_back_to_claude() {
        let mut s = Settings::default();
        let all = profiles_for(&s);
        let ids: Vec<&str> = all.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["claude", "antigravity", "codex", "gemini", "cursor", "copilot", "opencode", "custom"]);

        s.default_terminal_agent = "antigravity".into();
        let active = active_profile(&s);
        assert_eq!(active.id, "antigravity");
        assert_eq!(active.command, "agy");

        // Empty custom command falls back to claude.
        s.default_terminal_agent = "custom".into();
        s.custom_terminal_command = "   ".into();
        assert_eq!(active_profile(&s).id, "claude");

        // Configured custom command is used with parsed args.
        s.custom_terminal_command = "my-agent".into();
        s.custom_terminal_args = "--fast --mode 'chat'".into();
        let custom = active_profile(&s);
        assert_eq!(custom.id, "custom");
        assert_eq!(custom.command, "my-agent");
        assert_eq!(custom.extra_args, vec!["--fast", "--mode", "chat"]);
    }
}
