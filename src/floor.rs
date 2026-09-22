use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

pub const DEFAULT_MISS_COST: f64 = 3.0;
pub const MIN_USEFUL_J: f64 = 0.5;
pub const ARM_PREFERENCE: [&str; 3] = ["rerank", "dense", "lexical"];

#[derive(Clone, Debug, Serialize, Deserialize)]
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

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Floor {
    #[serde(default)]
    pub arms: BTreeMap<String, Calibration>,
    #[serde(default)]
    pub snapshot: String,
    #[serde(default)]
    pub calibrated_utc: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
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
    pub fn judge(&self, scores: &HashMap<String, f64>) -> (Verdict, Option<&Calibration>) {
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
        I: IntoIterator<Item = &'a HashMap<String, f64>>,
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
        serde_json::from_slice(&bytes).with_context(|| format!("{} is not a readable floor", path.display()))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        std::fs::write(path, serde_json::to_vec_pretty(self)?).with_context(|| format!("write {}", path.display()))
    }

    pub fn calibrate(
        positives: &[HashMap<String, f64>],
        negatives: &[HashMap<String, f64>],
        min_sample: usize,
        miss_cost: f64,
        embed_model: &str,
        rerank_model: &str,
        snapshot: &str,
        calibrated_utc: &str,
    ) -> Result<Floor> {
        if miss_cost < 0.0 {
            bail!("miss_cost must be >= 0");
        }
        let mut arms = BTreeMap::new();
        for arm in ARM_PREFERENCE {
            let pos: Vec<f64> = positives.iter().filter_map(|m| m.get(arm).copied()).collect();
            let neg: Vec<f64> = negatives.iter().filter_map(|m| m.get(arm).copied()).collect();
            if pos.len() < min_sample || neg.len() < min_sample {
                continue;
            }
            let mut candidates: Vec<f64> = pos.iter().chain(neg.iter()).copied().collect();
            candidates.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            candidates.dedup();
            let mut best: Option<(f64, f64, f64, f64)> = None;
            for t in candidates {
                let keeps = pos.iter().filter(|&&s| s >= t).count() as f64 / pos.len() as f64;
                let admits = neg.iter().filter(|&&s| s >= t).count() as f64 / neg.len() as f64;
                let objective = keeps - miss_cost * admits;
                let better = match best {
                    None => true,
                    Some((o, _, k, _)) => objective > o || (objective == o && keeps > k),
                };
                if better {
                    best = Some((objective, t, keeps, admits));
                }
            }
            if let Some((_, threshold, keeps, admits)) = best {
                arms.insert(
                    arm.to_string(),
                    Calibration {
                        arm: arm.to_string(),
                        threshold,
                        keeps_positives: keeps,
                        admits_negatives: admits,
                        n_positive: pos.len(),
                        n_negative: neg.len(),
                        embed_model: embed_model.to_string(),
                        rerank_model: rerank_model.to_string(),
                        miss_cost,
                        note: String::new(),
                    },
                );
            }
        }
        Ok(Floor { arms, snapshot: snapshot.to_string(), calibrated_utc: calibrated_utc.to_string() })
    }
}
