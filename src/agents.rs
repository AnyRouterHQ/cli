//! Every coding agent anyr launches, one row each. Adding or removing an agent
//! is one row here; launch, help, completion, install hints and MCP wiring all
//! read this table.

use crate::mcp_wiring::Strategy;

pub struct Agent {
    /// Canonical id, also the command: `anyr <id>`.
    pub id: &'static str,
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    /// Default executable.
    pub bin: &'static str,
    /// Variable that points anyr at a binary off PATH.
    pub path_env: &'static str,
    pub install: &'static str,
    pub docs: &'static str,
    /// Built-in tool settings; `tools.<id>.*` in config.yaml overrides them.
    pub wire: Wire,
    pub(crate) mcp: Strategy,
    /// An agent flag shown in `anyr <id> --help`.
    pub help_example: &'static str,
    pub tint: Tint,
}

pub struct Wire {
    pub base_url_env: &'static str,
    pub auth_env: &'static str,
    pub model_env: Option<&'static str>,
    pub base_suffix: &'static str,
    pub shadow_env: Option<&'static str>,
    pub gateway_discovery: bool,
}

/// Rows are unique by id, so two references to one row compare equal.
impl PartialEq for Agent {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl std::fmt::Debug for Agent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tint {
    Orange,
    Green,
    White,
    Blue,
    Teal,
    Magenta,
}

const OPENAI: Wire = Wire {
    base_url_env: "OPENAI_BASE_URL",
    auth_env: "OPENAI_API_KEY",
    model_env: Some("OPENAI_MODEL"),
    base_suffix: "/v1",
    shadow_env: None,
    gateway_discovery: false,
};

/// In display order.
pub const AGENTS: &[Agent] = &[
    Agent {
        id: "claude",
        name: "Claude Code",
        aliases: &["cc"],
        bin: "claude",
        path_env: "ANYROUTER_CLAUDE_PATH",
        install: "npm install -g @anthropic-ai/claude-code",
        docs: "https://docs.claude.com/en/docs/claude-code",
        wire: Wire {
            base_url_env: "ANTHROPIC_BASE_URL",
            auth_env: "ANTHROPIC_AUTH_TOKEN",
            model_env: Some("ANTHROPIC_MODEL"),
            base_suffix: "",
            shadow_env: Some("ANTHROPIC_API_KEY"),
            gateway_discovery: true,
        },
        mcp: Strategy::ClaudeInline,
        help_example: "--verbose",
        tint: Tint::Orange,
    },
    Agent {
        id: "codex",
        name: "Codex",
        aliases: &[],
        bin: "codex",
        path_env: "ANYROUTER_CODEX_PATH",
        install: "npm install -g @openai/codex",
        docs: "https://github.com/openai/codex",
        wire: Wire {
            shadow_env: Some("OPENAI_API_KEY"),
            ..OPENAI
        },
        mcp: Strategy::CodexOverrides,
        help_example: "--search",
        tint: Tint::Green,
    },
    Agent {
        id: "opencode",
        name: "OpenCode",
        aliases: &[],
        bin: "opencode",
        path_env: "ANYROUTER_OPENCODE_PATH",
        install: "npm install -g opencode-ai",
        docs: "https://opencode.ai/docs",
        wire: OPENAI,
        mcp: Strategy::OpencodeInline,
        help_example: "--print-logs",
        tint: Tint::Blue,
    },
    Agent {
        id: "pi",
        name: "Pi",
        aliases: &[],
        bin: "pi",
        path_env: "ANYROUTER_PI_PATH",
        install: "npm install -g @earendil-works/pi-coding-agent",
        docs: "https://github.com/earendil-works/pi",
        wire: Wire {
            auth_env: "ANYROUTER_API_KEY",
            model_env: None,
            ..OPENAI
        },
        mcp: Strategy::Unsupported("Pi has no MCP support"),
        help_example: "--tools read,grep",
        tint: Tint::Teal,
    },
    // fx only takes a custom endpoint as a named connection in
    // ~/.fx/settings.json (`prepare_fx_settings`); FX_PROVIDER selects it
    // for this process and the connection reads `$ANYROUTER_API_KEY`.
    Agent {
        id: "fx",
        name: "fx",
        aliases: &[],
        bin: "fx",
        path_env: "ANYROUTER_FX_PATH",
        install: "curl -fsSL https://fx.sh/setup.sh | bash",
        docs: "https://fx.sh/docs",
        wire: Wire {
            base_url_env: "ANYROUTER_BASE_URL",
            auth_env: "ANYROUTER_API_KEY",
            model_env: Some("FX_MODEL"),
            ..OPENAI
        },
        mcp: Strategy::Unsupported("fx reads MCP servers from ~/.fx/mcp.json; add one with `fx mcp add`"),
        help_example: "--verbose",
        tint: Tint::White,
    },
    Agent {
        id: "grok",
        name: "Grok Build",
        aliases: &[],
        bin: "grok",
        path_env: "ANYROUTER_GROK_PATH",
        install: "curl -fsSL https://x.ai/cli/install.sh | bash",
        docs: "https://docs.x.ai/build/overview",
        wire: Wire {
            base_url_env: "GROK_MODELS_BASE_URL",
            auth_env: "GROK_CODE_XAI_API_KEY",
            model_env: None,
            ..OPENAI
        },
        mcp: Strategy::GrokManaged,
        help_example: "--no-plan",
        tint: Tint::White,
    },
    Agent {
        id: "pool",
        name: "Poolside",
        aliases: &["poolside"],
        bin: "pool",
        path_env: "ANYROUTER_POOL_PATH",
        install: "curl -fsSL https://downloads.poolside.ai/pool/install.sh | sh",
        docs: "https://docs.poolside.ai/cli/install",
        wire: Wire {
            base_url_env: "POOLSIDE_STANDALONE_BASE_URL",
            auth_env: "POOLSIDE_API_KEY",
            model_env: Some("POOLSIDE_STANDALONE_MODEL"),
            shadow_env: Some("OPENAI_API_KEY"),
            ..OPENAI
        },
        mcp: Strategy::Unsupported(
            "Poolside only reads MCP servers from its global settings.yaml; add one with `pool mcp add`",
        ),
        help_example: "--worktree",
        tint: Tint::Magenta,
    },
    // Qwen Code reads OPENAI_* ahead of its own settings.json.
    Agent {
        id: "qwen",
        name: "Qwen Code",
        aliases: &[],
        bin: "qwen",
        path_env: "ANYROUTER_QWEN_PATH",
        install: "npm install -g @qwen-code/qwen-code",
        docs: "https://github.com/QwenLM/qwen-code",
        wire: OPENAI,
        mcp: Strategy::Unsupported(
            "Qwen Code only reads MCP servers from its settings.json; add one with `qwen mcp add`",
        ),
        help_example: "--debug",
        tint: Tint::Blue,
    },
    // Goose splits the endpoint into OPENAI_HOST + OPENAI_BASE_PATH; see
    // `build_tool_env`. Environment beats its config.yaml.
    Agent {
        id: "goose",
        name: "Goose",
        aliases: &[],
        bin: "goose",
        path_env: "ANYROUTER_GOOSE_PATH",
        install: "curl -fsSL https://github.com/aaif-goose/goose/releases/download/stable/download_cli.sh | bash",
        docs: "https://goose-docs.ai/docs/getting-started/installation",
        wire: Wire {
            base_url_env: "OPENAI_HOST",
            model_env: Some("GOOSE_MODEL"),
            base_suffix: "",
            ..OPENAI
        },
        mcp: Strategy::Unsupported(
            "Goose takes MCP servers as extensions in its config.yaml; add one with `goose configure`",
        ),
        help_example: "session --name work",
        tint: Tint::Green,
    },
    // AIDER_* outranks `.aider.conf.yml`; plain OPENAI_* does not.
    Agent {
        id: "aider",
        name: "Aider",
        aliases: &[],
        bin: "aider",
        path_env: "ANYROUTER_AIDER_PATH",
        install: "curl -LsSf https://aider.chat/install.sh | sh",
        docs: "https://aider.chat/docs/install.html",
        wire: Wire {
            base_url_env: "AIDER_OPENAI_API_BASE",
            auth_env: "AIDER_OPENAI_API_KEY",
            model_env: Some("AIDER_MODEL"),
            ..OPENAI
        },
        mcp: Strategy::Unsupported("Aider has no MCP support"),
        help_example: "--architect",
        tint: Tint::Green,
    },
    // Crush gets a private CRUSH_GLOBAL_CONFIG (`prepare_crush_config`)
    // whose provider reads `$ANYROUTER_API_KEY`.
    Agent {
        id: "crush",
        name: "Crush",
        aliases: &[],
        bin: "crush",
        path_env: "ANYROUTER_CRUSH_PATH",
        install: "npm install -g @charmland/crush",
        docs: "https://github.com/charmbracelet/crush",
        wire: Wire {
            base_url_env: "ANYROUTER_BASE_URL",
            auth_env: "ANYROUTER_API_KEY",
            model_env: None,
            ..OPENAI
        },
        mcp: Strategy::CrushPrivate,
        help_example: "--debug",
        tint: Tint::Magenta,
    },
    // Kilo is an OpenCode fork: same inline config, its own variable.
    Agent {
        id: "kilo",
        name: "Kilo Code",
        aliases: &[],
        bin: "kilo",
        path_env: "ANYROUTER_KILO_PATH",
        install: "npm install -g @kilocode/cli",
        docs: "https://kilo.ai/docs/code-with-ai/platforms/cli",
        wire: Wire {
            auth_env: "ANYROUTER_API_KEY",
            ..OPENAI
        },
        mcp: Strategy::OpencodeInline,
        help_example: "--print-logs",
        tint: Tint::Blue,
    },
];

/// Every id, in display order.
pub const IDS: &[&str] = &ids::<{ AGENTS.len() }>();

const fn ids<const N: usize>() -> [&'static str; N] {
    let mut out = [""; N];
    let mut i = 0;
    while i < N {
        out[i] = AGENTS[i].id;
        i += 1;
    }
    out
}

/// The agent with this id or alias.
pub fn agent(name: &str) -> Option<&'static Agent> {
    AGENTS
        .iter()
        .find(|a| a.id == name || a.aliases.contains(&name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::dispatch::{cmd_kind, launch_flags, CmdKind};

    #[test]
    fn ids_and_aliases_are_unique() {
        let mut names: Vec<&str> = AGENTS
            .iter()
            .flat_map(|a| std::iter::once(a.id).chain(a.aliases.iter().copied()))
            .collect();
        let count = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), count, "an id or alias names two agents");
        assert_eq!(IDS.len(), AGENTS.len());
    }

    #[test]
    fn an_alias_finds_its_agent_and_nothing_else_does() {
        assert_eq!(agent("cc").map(|a| a.id), Some("claude"));
        assert_eq!(agent("poolside").map(|a| a.id), Some("pool"));
        assert!(agent("whoami").is_none());
        assert!(agent("cursor").is_none());
    }

    #[test]
    fn every_agent_is_launchable_documented_and_listed() {
        // A row with no wiring would be a launch that fails, a help page
        // without the agent, or a command that never completes.
        let completions = crate::completion::complete(&["".to_string()], &Default::default());
        let tree = crate::registry::tree();
        for a in AGENTS {
            let id = a.id;
            assert_eq!(cmd_kind(id), Some(CmdKind::Implemented), "{id}: dispatch");
            assert!(launch_flags(id).is_some(), "{id}: launch flags");
            assert!(
                crate::spawn::resolve_tool(None, id).is_ok(),
                "{id}: built-in tool"
            );
            let help = crate::help::command_help(id).unwrap_or_default();
            assert!(help.contains("through AnyRouter"), "{id}: help\n{help}");
            assert!(
                completions.iter().any(|c| c.split('\t').next() == Some(id)),
                "{id}: completion"
            );
            assert_eq!(crate::mcp_wiring::strategy(id), a.mcp, "{id}: MCP strategy");
            let entry = tree["commands"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["name"] == id);
            assert_eq!(
                entry.map(|c| c["group"].clone()),
                Some("launch".into()),
                "{id}: commands --json"
            );
            assert!(
                crate::cmd::portable::alias("yolo").is_some_and(|y| y.native(id).is_some()),
                "{id}: portable --yolo cell"
            );
        }
    }

    #[test]
    fn the_command_list_has_one_launch_row_per_agent_and_alias() {
        // COMMANDS is written out so it stays a const; adding an agent here
        // without its rows would hide it from completion and `commands --json`.
        use crate::cmd::dispatch::COMMANDS;
        let want: Vec<(String, String)> = AGENTS
            .iter()
            .flat_map(|a| {
                std::iter::once((a.id.to_string(), format!("Launch {}", a.name))).chain(
                    a.aliases
                        .iter()
                        .map(move |alias| (alias.to_string(), format!("Alias of {}", a.id))),
                )
            })
            .collect();
        let start = COMMANDS
            .iter()
            .position(|(n, _)| *n == AGENTS[0].id)
            .unwrap();
        let got: Vec<(String, String)> = COMMANDS
            .iter()
            .skip(start)
            .take(want.len())
            .map(|(n, d)| (n.to_string(), d.to_string()))
            .collect();
        assert_eq!(got, want);
        let launch_rows = COMMANDS
            .iter()
            .filter(|(_, d)| d.starts_with("Launch "))
            .count();
        assert_eq!(launch_rows, AGENTS.len());
    }

    #[test]
    fn every_id_the_launch_hooks_and_flag_table_name_is_an_agent() {
        // Per-agent hooks stay keyed by id. A misspelled or removed id there
        // would silently never run.
        for (file, src) in [
            ("spawn.rs", include_str!("spawn.rs")),
            ("cmd/launch.rs", include_str!("cmd/launch.rs")),
        ] {
            let code = src.split("#[cfg(test)]").next().unwrap();
            let mut named = Vec::new();
            for pattern in ["tool_name == \"", "tool_name != \""] {
                for rest in code.split(pattern).skip(1) {
                    let id = &rest[..rest.find('"').unwrap()];
                    assert!(IDS.contains(&id), "{file} names \"{id}\"");
                    named.push(id);
                }
            }
            for hook in ["grok", "fx", "pi"] {
                assert!(
                    named.contains(&hook),
                    "{file}: the scan no longer sees the {hook} hook"
                );
            }
        }
        for alias in crate::cmd::portable::ALIASES {
            for (id, _) in &alias.agents {
                assert!(IDS.contains(id), "--{} names \"{id}\"", alias.name);
            }
        }
        for (id, _) in crate::cmd::portable::CHECKED {
            assert!(IDS.contains(&id), "portable::CHECKED names \"{id}\"");
        }
    }
}
