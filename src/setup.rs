use anyhow::{bail, Result};
use std::io::{BufRead, Write};
use std::path::Path;

use crate::settings::{Settings, GUARDS};

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Record { owner: String, project: String },
    Folder,
}

pub struct Answers {
    pub settings: Settings,
    pub kind: Kind,
    pub install_hooks: Option<std::path::PathBuf>,
}

pub struct Wizard<'a, R: BufRead, W: Write> {
    input: &'a mut R,
    out: &'a mut W,
}

impl<'a, R: BufRead, W: Write> Wizard<'a, R, W> {
    pub fn new(input: &'a mut R, out: &'a mut W) -> Self {
        Wizard { input, out }
    }

    fn line(&mut self) -> Result<String> {
        let mut s = String::new();
        if self.input.read_line(&mut s)? == 0 {
            bail!("setup ended before every question was answered");
        }
        Ok(s.trim().to_string())
    }

    fn say(&mut self, s: &str) -> Result<()> {
        writeln!(self.out, "{s}")?;
        self.out.flush()?;
        Ok(())
    }

    fn ask_text(&mut self, q: &str, default: &str, explain: &str) -> Result<String> {
        loop {
            write!(self.out, "{q} [{default}] ")?;
            self.out.flush()?;
            let a = self.line()?;
            if a == "?" {
                self.say(&format!("  {explain}"))?;
                continue;
            }
            if a.chars().any(|c| c.is_control()) {
                self.say("  that answer has control characters; try again")?;
                continue;
            }
            return Ok(if a.is_empty() { default.to_string() } else { a });
        }
    }

    fn ask_yes(&mut self, q: &str, default: bool, explain: &str) -> Result<bool> {
        loop {
            write!(self.out, "{q} [{}] ", if default { "Y/n" } else { "y/N" })?;
            self.out.flush()?;
            let a = self.line()?.to_lowercase();
            match a.as_str() {
                "" => return Ok(default),
                "y" | "yes" => return Ok(true),
                "n" | "no" => return Ok(false),
                "?" => self.say(&format!("  {explain}"))?,
                _ => self.say("  answer y, n, or ? for more")?,
            }
        }
    }

    fn endpoint(&mut self, q: &str, current: &str, explain: &str, probe: &dyn Fn(&str) -> std::result::Result<String, String>) -> Result<String> {
        loop {
            let url = self.ask_text(q, if current.is_empty() { "none" } else { current }, explain)?;
            if url == "none" || url.is_empty() {
                return Ok(String::new());
            }
            if let Err(e) = crate::netclient::require_local(&[Some(&url)], false) {
                self.say(&format!("  {e}"))?;
                if !self.ask_yes("  Keep it anyway?", false, "Keeping it means query text leaves this machine; the endpoint_locality guard must also be off for kb to use it.")? {
                    continue;
                }
            }
            match probe(&url) {
                Ok(what) => {
                    self.say(&format!("  answered: {what}"))?;
                    return Ok(url);
                }
                Err(e) => {
                    self.say(&format!("  no answer: {e}"))?;
                    if self.ask_yes("  Keep it anyway?", false, "Keep it if the server is simply not running yet.")? {
                        return Ok(url);
                    }
                }
            }
        }
    }

    pub fn run(&mut self, root: &Path, record_default: bool, settings_only: bool, probe_embed: &dyn Fn(&str) -> std::result::Result<String, String>, probe_rerank: &dyn Fn(&str) -> std::result::Result<String, String>) -> Result<Answers> {
        let mut s = match crate::settings::load_trusted(root)? {
            crate::settings::Trust::Approved(s) => s,
            crate::settings::Trust::Unapproved(_) => {
                self.say("The kbkit.toml here was not saved on this machine or was edited by hand, so setup starts from the defaults and replaces it.")?;
                Settings::defaults()
            }
            crate::settings::Trust::Missing => Settings::defaults(),
        };
        self.say(&format!("kbkit setup for {}", crate::paths::display_path(root)))?;
        self.say("Every setting has a default. Press Enter to accept one, ? for more about it.")?;
        write!(self.out, "Press Enter to go through each setting, or k then Enter to keep every default: ")?;
        self.out.flush()?;
        let keep = self.line()?.eq_ignore_ascii_case("k");
        let is_record = if settings_only { false } else if keep { record_default } else { self.ask_yes("Is this directory a record (state files and rules) rather than a folder to index?", record_default, "A record holds the state files, rules, and hooks that kb init lays down. A folder to index is any directory of documents you want to search.")? };
        let kind = if is_record {
            let owner_default = crate::settings::who();
            let project_default = root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "project".into());
            if keep {
                Kind::Record { owner: owner_default, project: project_default }
            } else {
                let owner = self.ask_text("Owner's name", &owner_default, "The person the rules and the record answer to. It is written into the rule documents.")?;
                let project = self.ask_text("Project name", &project_default, "The name the record's documents use for this project.")?;
                Kind::Record { owner, project }
            }
        } else {
            Kind::Folder
        };
        if !keep {
            for g in GUARDS {
                let current = s.guard(g.key);
                let on = self.ask_yes(g.label, current, &format!("{} Turning it off frees {}.", g.explain, g.frees))?;
                s.guards.insert(g.key.to_string(), on);
            }
            let embed = s.endpoints.embed_url.clone();
            s.endpoints.embed_url = self.endpoint("Embedding endpoint URL, or none", &embed, "An OpenAI-compatible /v1/embeddings server such as llama.cpp's llama-server --embedding. Without one, search is lexical and literal only.", probe_embed)?;
            let rerank = s.endpoints.rerank_url.clone();
            s.endpoints.rerank_url = self.endpoint("Rerank endpoint URL, or none", &rerank, "A llama.cpp /v1/rerank server. Optional; it re-scores the best forty passages.", probe_rerank)?;
            if s.guard("privilege_audit") {
                let url = s.audit.url.clone();
                s.audit.url = self.ask_text("Audit model server URL, or none", if url.is_empty() { "none" } else { &url }, "An OpenAI-compatible chat server running a small model, used only to add documents to the privilege review list. Or leave none and give a model file below so kb starts and stops it itself.")?;
                if s.audit.url != "none" && crate::netclient::require_local(&[Some(&s.audit.url)], false).is_err() {
                    self.say("  that server is not on this machine; documents would leave it, and the endpoint_locality guard would refuse it")?;
                    if !self.ask_yes("  Keep it anyway?", false, "Keep it only if you trust that server with every document.")? {
                        s.audit.url = "none".into();
                    }
                }
                if s.audit.url == "none" {
                    s.audit.url.clear();
                    let sp = s.audit.server_path.clone();
                    let server = self.ask_text("  Path to llama-server, or none", if sp.is_empty() { "none" } else { &sp }, "kb starts this program with the model below for the length of the audit, then stops it and confirms it is gone. Give the full path.")?;
                    if server == "none" {
                        s.audit.server_path.clear();
                        s.audit.model_path.clear();
                    } else {
                        let mp = s.audit.model_path.clone();
                        let model = self.ask_text("  Path to the audit model file", if mp.is_empty() { "none" } else { &mp }, "A GGUF file, full path. Its name and SHA-256 are recorded with every verdict.")?;
                        s.audit.server_path = server;
                        s.audit.model_path = if model == "none" { String::new() } else { model };
                    }
                }
            }
        }
        let install_hooks = if is_record && !keep && !settings_only {
            if self.ask_yes("Install the Claude Code hooks for this record?", false, "Adds the session-start, stop, and compaction hooks to a Claude Code settings file. The user-wide file applies them in every project.")? {
                let default = crate::hooks::default_claude_settings().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
                Some(std::path::PathBuf::from(self.ask_text("  Settings file", &default, "User-wide is ~/.claude/settings.json; a project's own is <project>/.claude/settings.json.")?))
            } else {
                None
            }
        } else {
            None
        };
        match &kind {
            Kind::Record { owner, project } => self.say(&format!("A record for {project}, owned by {owner}."))?,
            Kind::Folder => {}
        }
        self.say(&s.guard_line())?;
        if !self.ask_yes("Write these settings?", true, "They go to kbkit.toml in this directory. Change them later with kb settings or kb setup.")? {
            bail!("setup cancelled; nothing written");
        }
        Ok(Answers { settings: s, kind, install_hooks })
    }
}
