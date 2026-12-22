//! What the model is asked, and which answers are accepted.

use std::collections::BTreeMap;

use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Preset {
    #[default]
    GoalMatch,
    NoWatermark,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Question {
    Binary {
        instructions: String,
        criteria: BinaryCriteria,
        #[serde(default = "accept_true")]
        accept: bool,
    },
    Choice {
        instructions: String,
        criteria: BTreeMap<String, String>,
        accept: Vec<String>,
    },
    Score {
        instructions: String,
        criteria: Vec<String>,
        min_score: usize,
    },
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BinaryCriteria {
    pub r#true: String,
    pub r#false: String,
}

fn accept_true() -> bool {
    true
}

impl Preset {
    pub(super) fn question(self) -> Question {
        match self {
            Self::GoalMatch => Question::Binary {
                instructions: "Does the image visibly meet the goal?".into(),
                criteria: BinaryCriteria {
                    r#true: "Visible evidence clearly supports the goal.".into(),
                    r#false: "The image is unrelated, contradicts the goal, or lacks clear visible evidence for it.".into(),
                },
                accept: true,
            },
            Self::NoWatermark => Question::Binary {
                instructions: "Is there a visible watermark, creator signature, or stock-photo overlay?".into(),
                criteria: BinaryCriteria {
                    r#true: "An added watermark, signature, or stock-photo overlay is visible.".into(),
                    r#false: "No such overlay is visible. Ordinary text or logos physically present in the scene do not count.".into(),
                },
                accept: false,
            },
        }
    }
}

impl Question {
    pub(super) fn validate(&self) -> Result<()> {
        let nonempty = |value: &str| !value.trim().is_empty();
        let instructions = match self {
            Self::Binary {
                instructions,
                criteria,
                ..
            } => {
                ensure!(
                    nonempty(&criteria.r#true) && nonempty(&criteria.r#false),
                    "evaluation binary criteria must describe true and false"
                );
                instructions
            }
            Self::Choice {
                instructions,
                criteria,
                accept,
            } => {
                ensure!(
                    criteria.len() >= 2
                        && criteria
                            .iter()
                            .all(|(key, value)| nonempty(key) && nonempty(value)),
                    "evaluation choice criteria require at least two named, described options"
                );
                ensure!(
                    !accept.is_empty() && accept.iter().all(|key| criteria.contains_key(key)),
                    "evaluation choice accept must name at least one configured option"
                );
                instructions
            }
            Self::Score {
                instructions,
                criteria,
                min_score,
            } => {
                ensure!(
                    criteria.len() >= 2 && criteria.iter().all(|value| nonempty(value)),
                    "evaluation score criteria require at least two described levels"
                );
                ensure!(
                    (1..=criteria.len()).contains(min_score),
                    "evaluation min_score must be between 1 and the number of score criteria"
                );
                instructions
            }
        };
        ensure!(
            nonempty(instructions),
            "evaluation question instructions must not be blank"
        );
        Ok(())
    }

    pub(super) fn prompt(&self, goal: &str, state: &BTreeMap<String, String>) -> String {
        let (instructions, criteria, format) = match self {
            Self::Binary {
                instructions,
                criteria,
                ..
            } => (
                instructions,
                json!(criteria),
                "Answer with a JSON boolean: true or false, not a string.",
            ),
            Self::Choice {
                instructions,
                criteria,
                ..
            } => (
                instructions,
                json!(criteria),
                "Answer with exactly one JSON string equal to a listed option key.",
            ),
            Self::Score {
                instructions,
                criteria,
                ..
            } => (
                instructions,
                json!(criteria),
                "Answer with a JSON integer from 1 to the number of criteria, \
                 with 1 for the first item and higher integers for subsequent items.",
            ),
        };
        format!(
            "{format}\nEvaluation context: {}",
            json!({ "goal": goal, "state": state, "instructions": instructions, "criteria": criteria })
        )
    }

    pub(super) fn accepts(&self, answer: &EvaluationAnswer) -> Result<bool> {
        match (self, answer) {
            (Self::Binary { accept, .. }, EvaluationAnswer::Binary(value)) => Ok(value == accept),
            (
                Self::Choice {
                    criteria, accept, ..
                },
                EvaluationAnswer::Choice(key),
            ) => {
                ensure!(
                    criteria.contains_key(key),
                    "evaluation answer is not a configured choice"
                );
                Ok(accept.contains(key))
            }
            (
                Self::Score {
                    criteria,
                    min_score,
                    ..
                },
                EvaluationAnswer::Score(value),
            ) => {
                ensure!(
                    (1..=criteria.len()).contains(value),
                    "evaluation answer is outside the configured score range"
                );
                Ok(value >= min_score)
            }
            _ => bail!("evaluation answer has the wrong type"),
        }
    }
}

/// The model's validated answer, serialized as a JSON boolean, string, or integer.
#[derive(Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum EvaluationAnswer {
    Binary(bool),
    Choice(String),
    Score(usize),
}
