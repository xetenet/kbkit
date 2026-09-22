pub struct Template {
    pub path: &'static str,
    pub body: &'static str,
    pub executable: bool,
}

pub const TEMPLATES: &[Template] = &[
    Template { path: "STATE_BY_PROJECT.md", body: include_str!("../templates/STATE_BY_PROJECT.md"), executable: false },
    Template { path: "STATE_BY_TOPIC.md", body: include_str!("../templates/STATE_BY_TOPIC.md"), executable: false },
    Template { path: "STATE_INDEX.md", body: include_str!("../templates/STATE_INDEX.md"), executable: false },
    Template { path: "STATE_LINEAGE.md", body: include_str!("../templates/STATE_LINEAGE.md"), executable: false },
    Template { path: "OTHER_PROJECTS.md", body: include_str!("../templates/OTHER_PROJECTS.md"), executable: false },
    Template { path: "ARCHIVAL_PROTOCOL.md", body: include_str!("../templates/ARCHIVAL_PROTOCOL.md"), executable: false },
    Template { path: "VERIFIER_PROTOCOL.md", body: include_str!("../templates/VERIFIER_PROTOCOL.md"), executable: false },
    Template { path: "SUNSET_PROTOCOL.md", body: include_str!("../templates/SUNSET_PROTOCOL.md"), executable: false },
    Template { path: "WORKING_AGREEMENT.md", body: include_str!("../templates/WORKING_AGREEMENT.md"), executable: false },
    Template { path: "roles/registrar.md", body: include_str!("../templates/roles/registrar.md"), executable: false },
    Template { path: ".gitignore", body: include_str!("../templates/gitignore"), executable: false },
    Template { path: ".githooks/pre-commit", body: include_str!("../templates/githooks/pre-commit"), executable: true },
    Template { path: ".githooks/pre-push", body: include_str!("../templates/githooks/pre-push"), executable: true },
];

pub struct Vars<'a> {
    pub owner: &'a str,
    pub project: &'a str,
    pub date: &'a str,
    pub kb_exe: &'a str,
}

pub fn render(body: &str, v: &Vars) -> String {
    body.replace("{{OWNER}}", v.owner)
        .replace("{{PROJECT}}", v.project)
        .replace("{{DATE}}", v.date)
        .replace("{{KB_EXE}}", v.kb_exe)
        .replace("\r\n", "\n")
}
