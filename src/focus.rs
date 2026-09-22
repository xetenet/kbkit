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

fn constraint_re() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| Regex::new(r"(?s)^([A-Za-z_][A-Za-z0-9_.]*)\s*(=|~)\s*(.+)$").unwrap())
}

fn inline_re() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| Regex::new(r#"(^|\s)([+-])(~?"[^"]+"|[A-Za-z_][A-Za-z0-9_.]*\s*[=~]\s*"[^"]+"|\S+)"#).unwrap())
}

fn bare_number_re() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| Regex::new(r"^[0-9][0-9,]*(?:\.[0-9]+)?\s*[%£€$]?$").unwrap())
}

fn strip_quotes(s: &str) -> String {
    s.trim().trim_matches('"').trim_matches('\'').to_string()
}

pub fn parse_constraint(spec: &str) -> Result<Constraint> {
    let spec = spec.trim();
    if let Some(rest) = spec.strip_prefix('~') {
        let val = strip_quotes(rest);
        if val.is_empty() {
            bail!("topical constraint '~' needs a phrase after it");
        }
        return Ok(Constraint { op: Op::Topical, field: None, value: val, negate: false });
    }
    let c = match constraint_re().captures(spec) {
        Some(c) => c,
        None => bail!("cannot parse {spec:?}. Use one of: field=value (exact), field~value (contains), ~text (topical)"),
    };
    let value = strip_quotes(&c[3]);
    if value.is_empty() {
        bail!("constraint {spec:?} has an empty value");
    }
    Ok(Constraint { op: if &c[2] == "=" { Op::Eq } else { Op::Has }, field: Some(c[1].to_string()), value, negate: false })
}

pub fn parse_query(q: &str) -> (String, Vec<Constraint>) {
    let mut constraints: Vec<Constraint> = Vec::new();
    let cleaned = inline_re().replace_all(q, |m: &regex::Captures| {
        let lead = &m[1];
        let sign = &m[2];
        let mut body = m[3].trim().to_string();
        let quoted = body.starts_with('"') && body.ends_with('"') && body.len() >= 2;
        if quoted {
            body = body[1..body.len() - 1].to_string();
        }
        if !quoted && bare_number_re().is_match(&body) {
            return m[0].to_string();
        }
        if !body.chars().any(|c| c.is_alphanumeric()) {
            return m[0].to_string();
        }
        let parsed = if body.starts_with('~') || (!quoted && (body.contains('=') || body.contains('~'))) {
            parse_constraint(&body)
        } else if !body.is_empty() {
            Ok(Constraint { op: Op::Has, field: Some(ANY_FIELD.into()), value: body.clone(), negate: false })
        } else {
            return m[0].to_string();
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
    let squeezed = Regex::new(r"\s{2,}").unwrap().replace_all(&cleaned, " ").trim().to_string();
    (squeezed, constraints)
}

fn raw_values(meta: &Value, field: &str) -> Vec<String> {
    match meta.get(field) {
        None | Some(Value::Null) => vec![],
        Some(Value::Object(o)) => o.values().map(scalar).collect(),
        Some(Value::Array(a)) => a.iter().map(scalar).collect(),
        Some(v) => vec![scalar(v)],
    }
}

fn scalar(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Bool(b) => if *b { "True".into() } else { "False".into() },
        other => other.to_string(),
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
    if let Some(obj) = meta.as_object() {
        for (key, raw) in obj {
            if raw.is_null() || key == "vec" {
                continue;
            }
            let vals: Vec<String> = match raw {
                Value::Object(o) => o.values().map(scalar).collect(),
                Value::Array(a) => a.iter().map(scalar).collect(),
                other => vec![scalar(other)],
            };
            if vals.iter().any(|x| x.to_lowercase().contains(&v)) {
                return true;
            }
        }
    }
    false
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

pub fn matches<F>(meta: &Value, constraints: &[Constraint], topical: Option<&F>) -> Result<bool>
where
    F: Fn(&Value, &str) -> f64,
{
    let mut results: Vec<bool> = Vec::new();
    for c in constraints {
        let hit = match c.op {
            Op::Topical => match topical {
                Some(f) => f(meta, &c.value) >= TOPIC_FLOOR,
                None => bail!("topical constraint ~{:?} has no way to be evaluated: dense retrieval is not configured. It would otherwise match every chunk.", c.value),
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
    Ok(results.is_empty() || results.iter().all(|&r| r))
}

pub fn describe(constraints: &[Constraint]) -> String {
    constraints.iter().map(|c| c.spec()).collect::<Vec<_>>().join(" AND ")
}
