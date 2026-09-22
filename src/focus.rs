use anyhow::{bail, Result};
use regex::Regex;
use serde_json::Value;
use std::sync::OnceLock;

pub const ANY_FIELD: &str = "any";
pub const TOPIC_FLOOR: f64 = 0.45;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    Eq,
    Has,
    Topical,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Constraint {
    pub op: Op,
    pub field: Option<String>,
    pub value: String,
    pub negate: bool,
}

impl Constraint {
    pub fn spec(&self) -> String {
        let sign = if self.negate { "-" } else { "" };
        match self.op {
            Op::Topical => format!("{sign}~\"{}\"", self.value),
            _ if self.field.as_deref() == Some(ANY_FIELD) => format!("{sign}{}", self.value),
            Op::Eq => format!("{sign}{}={}", self.field.as_deref().unwrap_or(""), self.value),
            Op::Has => format!("{sign}{}~{}", self.field.as_deref().unwrap_or(""), self.value),
        }
    }
}

macro_rules! static_re {
    ($name:ident, $pat:expr) => {
        fn $name() -> &'static Regex {
            static CELL: OnceLock<Regex> = OnceLock::new();
            CELL.get_or_init(|| Regex::new($pat).unwrap())
        }
    };
}

static_re!(re_constraint, r"(?s)^([A-Za-z_][A-Za-z0-9_.]*)\s*(=|~)\s*(.+)$");
static_re!(re_inline, r#"(^|\s)([+-])(~?"[^"]+"|[A-Za-z_][A-Za-z0-9_.]*\s*[=~]\s*"[^"]+"|\S+)"#);
static_re!(re_bare_number, r"^[0-9][0-9,]*(?:\.[0-9]+)?\s*[%£€$]?$");
static_re!(re_squeeze, r"\s{2,}");

fn strip_quotes(s: &str) -> String {
    s.trim().trim_matches('"').trim_matches('\'').to_string()
}

fn parse_constraint(spec: &str) -> Result<Constraint> {
    let spec = spec.trim();
    if let Some(rest) = spec.strip_prefix('~') {
        let val = strip_quotes(rest);
        if val.is_empty() {
            bail!("topical constraint '~' needs a phrase after it");
        }
        return Ok(Constraint { op: Op::Topical, field: None, value: val, negate: false });
    }
    let c = match re_constraint().captures(spec) {
        Some(c) => c,
        None => bail!("cannot parse {spec:?}"),
    };
    let value = strip_quotes(&c[3]);
    if value.is_empty() {
        bail!("constraint {spec:?} has an empty value");
    }
    Ok(Constraint { op: if &c[2] == "=" { Op::Eq } else { Op::Has }, field: Some(c[1].to_string()), value, negate: false })
}

pub fn parse_query(q: &str) -> (String, Vec<Constraint>) {
    let mut constraints: Vec<Constraint> = Vec::new();
    let cleaned = re_inline().replace_all(q, |m: &regex::Captures| {
        let lead = &m[1];
        let sign = &m[2];
        let mut body = m[3].trim().to_string();
        let quoted = body.starts_with('"') && body.ends_with('"') && body.len() >= 2;
        if quoted {
            body = body[1..body.len() - 1].to_string();
        }
        if (!quoted && re_bare_number().is_match(&body)) || !body.chars().any(|c| c.is_alphanumeric()) {
            return m[0].to_string();
        }
        let parsed = if body.starts_with('~') || (!quoted && (body.contains('=') || body.contains('~'))) {
            parse_constraint(&body)
        } else {
            Ok(Constraint { op: Op::Has, field: Some(ANY_FIELD.into()), value: body.clone(), negate: false })
        };
        match parsed {
            Ok(mut c) => {
                c.negate = sign == "-";
                constraints.push(c);
                format!("{lead} ")
            }
            Err(_) => m[0].to_string(),
        }
    });
    (re_squeeze().replace_all(&cleaned, " ").trim().to_string(), constraints)
}

fn scalar(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Bool(b) => if *b { "True".into() } else { "False".into() },
        other => other.to_string(),
    }
}

fn raw_values(meta: &Value, field: &str) -> Vec<String> {
    match meta.get(field) {
        None | Some(Value::Null) => vec![],
        Some(Value::Object(o)) => o.values().map(scalar).collect(),
        Some(Value::Array(a)) => a.iter().map(scalar).collect(),
        Some(v) => vec![scalar(v)],
    }
}

pub fn field_values(meta: &Value, field: &str) -> Vec<String> {
    if field == "path" {
        let mut vals = raw_values(meta, "path");
        for key in ["source_path", "folder", "folders", "display_name"] {
            vals.extend(raw_values(meta, key));
        }
        return vals;
    }
    raw_values(meta, field)
}

fn any_field_match(meta: &Value, value: &str) -> bool {
    let v = value.to_lowercase();
    meta.as_object().map(|obj| obj.keys().any(|key| raw_values(meta, key).iter().any(|x| x.to_lowercase().contains(&v)))).unwrap_or(false)
}

fn tag_match(meta: &Value, c: &Constraint) -> bool {
    if c.field.as_deref() == Some(ANY_FIELD) {
        return any_field_match(meta, &c.value);
    }
    let vals = field_values(meta, c.field.as_deref().unwrap_or(""));
    let v = c.value.to_lowercase();
    match c.op {
        Op::Eq => vals.iter().any(|x| x.to_lowercase() == v),
        _ => vals.iter().any(|x| x.to_lowercase().contains(&v)),
    }
}

pub type TopicalScorer<'a> = &'a dyn Fn(&Value, &str) -> f64;

pub fn matches(meta: &Value, constraints: &[Constraint], topical: Option<TopicalScorer>) -> Result<bool> {
    let mut results: Vec<bool> = Vec::new();
    for c in constraints {
        let hit = match c.op {
            Op::Topical => match topical {
                Some(f) => f(meta, &c.value) >= TOPIC_FLOOR,
                None => bail!("topical constraint ~{:?} cannot be evaluated: dense retrieval is not configured", c.value),
            },
            _ => tag_match(meta, c),
        };
        if c.negate {
            if hit {
                return Ok(false);
            }
            continue;
        }
        results.push(hit);
    }
    Ok(results.iter().all(|&r| r))
}

pub fn describe(constraints: &[Constraint]) -> String {
    constraints.iter().map(|c| c.spec()).collect::<Vec<_>>().join(" AND ")
}
