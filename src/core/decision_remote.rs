//! Advisory decisions over a bounded, operator-selected model port.
use super::{Baseline, Decision, DecisionModel, Difficulty, Level, model_worker::Worker, token};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs::File, io::Read, path::Path, time::Duration};

/// Reusable transport for typed decisions. This port grants no action capability.
pub struct JsonDecisionPort(Worker);

impl JsonDecisionPort {
    pub fn new(worker: &Path, model_config: &Path) -> Result<Self> {
        Ok(Self(
            Worker::new(worker)?.with_model_config(Some(model_config))?,
        ))
    }

    pub fn decide<I: Serialize, O: DeserializeOwned>(&self, input: &I) -> Result<O> {
        self.0.call_bounded(input, Duration::from_secs(6))
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Symptom {
    RequestTimeout,
    SaveFailed,
    NavigationFailed,
    VisualMismatch,
    SlowResponse,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Recurrence {
    Single,
    Several,
    Many,
}

impl From<usize> for Recurrence {
    fn from(count: usize) -> Self {
        match count {
            0..=1 => Self::Single,
            2..=9 => Self::Several,
            _ => Self::Many,
        }
    }
}

#[derive(Serialize)]
struct TriageRequest {
    role: &'static str,
    symptom: Symptom,
    recurrence: Recurrence,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TriageReply {
    source: Source,
    difficulty: Difficulty,
    threat: Level,
    importance: Level,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Source {
    Model,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MapEntry {
    area: String,
    code: String,
    symptom: Symptom,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MapFile {
    signal: Vec<MapEntry>,
}

pub struct AdvisoryTriage {
    port: JsonDecisionPort,
    signals: BTreeMap<(String, String), Symptom>,
}

impl AdvisoryTriage {
    pub fn new(worker: &Path, model_config: &Path, signal_map: &Path) -> Result<Self> {
        ensure!(signal_map.is_file(), "signal map must be a regular file");
        let mut contents = String::new();
        File::open(signal_map)?
            .take(8193)
            .read_to_string(&mut contents)?;
        ensure!(contents.len() <= 8192, "signal map exceeds the size limit");
        let catalog: MapFile = toml::from_str(&contents)?;
        ensure!(
            (1..=64).contains(&catalog.signal.len()),
            "invalid signal map size"
        );
        let mut signals = BTreeMap::new();
        for entry in catalog.signal {
            ensure!(
                token(&entry.area) && token(&entry.code),
                "invalid signal map key"
            );
            ensure!(
                signals
                    .insert((entry.area, entry.code), entry.symptom)
                    .is_none(),
                "duplicate signal mapping"
            );
        }
        Ok(Self {
            port: JsonDecisionPort::new(worker, model_config)?,
            signals,
        })
    }

    /// Add recommendations to a local snapshot. No database or queue mutations.
    /// Unmapped codes and interaction signals never cross the model boundary.
    pub fn annotate_issues(&self, issues: &mut [Value], limit: usize) -> Result<()> {
        ensure!((1..=4).contains(&limit), "model decision limit must be 1–4");
        let mut remaining = limit;
        for issue in issues {
            if remaining == 0 || issue["kind"] != "product" {
                continue;
            }
            let (Some(area), Some(code), Some(count)) = (
                issue["area"].as_str(),
                issue["code"].as_str(),
                issue["evidence"].as_u64(),
            ) else {
                continue;
            };
            if !self
                .signals
                .contains_key(&(area.to_owned(), code.to_owned()))
            {
                continue;
            }
            remaining -= 1;
            let result = self.classify(area, code, count.min(10) as usize);
            issue["advisory"] = json!({
                "suggested_queue": result.queue(),
                "decision": result,
            });
        }
        Ok(())
    }
}

impl DecisionModel for AdvisoryTriage {
    fn classify(&self, area: &str, code: &str, count: usize) -> Decision {
        let fallback = || Baseline.classify(area, code, count);
        let Some(&symptom) = self.signals.get(&(area.to_owned(), code.to_owned())) else {
            return fallback();
        };
        let request = TriageRequest {
            role: "issue-triage-v1",
            symptom,
            recurrence: count.into(),
        };
        match self.port.decide::<_, TriageReply>(&request) {
            Ok(TriageReply {
                source: Source::Model,
                difficulty,
                threat,
                importance,
            }) => Decision {
                difficulty,
                threat,
                importance,
                rationale:
                    "Advisory estimate from symptom class and recurrence only; not verified impact."
                        .into(),
                classifier: "issue-triage-model-v1".into(),
            },
            Err(_) => Decision {
                rationale: "The configured decision model did not return a valid classification."
                    .into(),
                classifier: "issue-triage-abstained-v1".into(),
                ..fallback()
            },
        }
    }
}
