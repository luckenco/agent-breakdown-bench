use crate::model::{DayActivity, DayKey, Harness, SessionModels, SessionRecord};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// The range builder needs daily contributions, not event identities or session
/// maps. Keep their order (including floating-point additions) and store a
/// single-model session's contributions only once for both grouping modes.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct ActivityIndex {
    pub models: Vec<String>,
    pub rows: Vec<Contribution>,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
pub enum Target {
    Harness,
    Model(usize),
    Both(usize),
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Contribution {
    pub harness: Harness,
    pub target: Target,
    pub day: DayKey,
    pub starts: bool,
    pub activity: DayActivity,
}

impl ActivityIndex {
    pub fn valid_model_ids(&self) -> bool {
        self.rows.iter().all(|row| match row.target {
            Target::Harness => true,
            Target::Model(id) | Target::Both(id) => id < self.models.len(),
        })
    }

    pub fn from_sessions<'a>(sessions: impl IntoIterator<Item = &'a SessionRecord>) -> Self {
        let sessions = sessions.into_iter();
        let mut rows = Vec::with_capacity(sessions.size_hint().0);
        let mut models = Vec::new();
        let mut ids = HashMap::new();
        let mut intern = |key: &'a str| {
            *ids.entry(key).or_insert_with(|| {
                models.push(key.to_owned());
                models.len() - 1
            })
        };
        for session in sessions {
            let harness = session.harness;
            let mut append = |target, days: &HashMap<DayKey, DayActivity>| {
                let mut started = false;
                for (&day, &activity) in days {
                    let starts = day == session.start_day;
                    started |= starts;
                    rows.push(Contribution { harness, target, day, starts, activity });
                }
                // A session (or a model it mentioned) can start on an idle day.
                if !started {
                    rows.push(Contribution {
                        harness,
                        target,
                        day: session.start_day,
                        starts: true,
                        activity: DayActivity::default(),
                    });
                }
            };
            match &session.models {
                SessionModels::Single(key) => {
                    append(Target::Both(intern(key)), &session.activity_by_day);
                }
                SessionModels::Empty => append(Target::Harness, &session.activity_by_day),
                SessionModels::Multiple(by_model) => {
                    append(Target::Harness, &session.activity_by_day);
                    for (key, days) in by_model {
                        append(Target::Model(intern(key)), days);
                    }
                }
            }
        }
        Self { models, rows }
    }
}
