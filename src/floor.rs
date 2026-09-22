use anyhow::{Context, Result};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::Path;

pub const DEFAULT_MISS_COST: f64 = 3.0;
pub const MIN_USEFUL_J: f64 = 0.5;
pub const ARM_PREFERENCE: [&str; 3] = ["rerank", "dense", "lexical"];

#[derive(Clone, Debug, Deserialize)]
pub struct Calibration {
    pub arm: String,
    pub threshold: f64,
    pub keeps_positives: f64,
    pub admits_negatives: f64,
    pub n_positive: usize,
    pub n_negative: usize,
    #[serde(default)]
    pub embed_model: String,
    #[serde(default)]
    pub rerank_model: String,
    #[serde(default = "default_miss_cost")]
    pub miss_cost: f64,
    #[serde(default)]
    pub note: String,
}

fn default_miss_cost() -> f64 {
    DEFAULT_MISS_COST
}

impl Calibration {
    pub fn j(&self) -> f64 {
        self.keeps_positives - self.admits_negatives
    }
    pub fn useful(&self) -> bool {
        self.j() >= MIN_USEFUL_J
    }
    pub fn describe(&self) -> String {
        format!(
            "{} >= {:.4} (kept {:.0}% of {} answerable, admitted {:.0}% of {} unanswerable)",
            self.arm,
            self.threshold,
            100.0 * self.keeps_positives,
            self.n_positive,
            100.0 * self.admits_negatives,
            self.n_negative
        )
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Floor {
    #[serde(default)]
    pub arms: BTreeMap<String, Calibration>,
    #[serde(default)]
    pub snapshot: String,
    #[serde(default)]
    pub calibrated_utc: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Strong,
    Weak,
    Uncalibrated,
}

impl Verdict {
    pub fn name(self) -> &'static str {
        match self {
            Verdict::Strong => "strong",
            Verdict::Weak => "weak",
            Verdict::Uncalibrated => "uncalibrated",
        }
    }
}

impl Floor {
    pub fn judge(&self, scores: &BTreeMap<String, f64>) -> (Verdict, Option<&Calibration>) {
        for arm in ARM_PREFERENCE {
            let cal = match self.arms.get(arm) {
                Some(c) => c,
                None => continue,
            };
            let s = match scores.get(arm) {
                Some(s) => *s,
                None => continue,
            };
            if !cal.useful() {
                continue;
            }
            return (if s >= cal.threshold { Verdict::Strong } else { Verdict::Weak }, Some(cal));
        }
        (Verdict::Uncalibrated, None)
    }

    pub fn judge_results<'a, I>(&self, results: I) -> (Verdict, Option<&Calibration>)
    where
        I: IntoIterator<Item = &'a BTreeMap<String, f64>>,
    {
        let mut best = (Verdict::Uncalibrated, None);
        for scores in results {
            let (v, c) = self.judge(scores);
            if v == Verdict::Strong {
                return (v, c);
            }
            if v == Verdict::Weak {
                best = (v, c);
            }
        }
        best
    }

    pub fn load(path: &Path) -> Result<Floor> {
        if !path.exists() {
            return Ok(Floor::default());
        }
        let bytes = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
        let mut f: Floor = serde_json::from_slice(&bytes).with_context(|| format!("{} is not a readable floor", path.display()))?;
        f.arms.retain(|k, c| ARM_PREFERENCE.contains(&k.as_str()) && c.arm == *k && [c.threshold, c.keeps_positives, c.admits_negatives, c.miss_cost].iter().all(|v| v.is_finite()));
        for c in f.arms.values_mut() {
            c.note.clear();
            c.embed_model.clear();
            c.rerank_model.clear();
        }
        Ok(f)
    }

    pub fn calibrated(&self) -> bool {
        self.arms.values().any(|c| c.useful())
    }
}
