use super::*;
use regex::{RegexSet, RegexSetBuilder};
use std::collections::HashSet;

#[derive(Clone, Default, Debug, Eq, PartialEq)]
pub struct Projection {
    /// Filter names in file order, case-insensitive image/name de-duplication.
    pub labels: Vec<String>,
    /// Canonical Windows release facts, including imported technical tags.
    pub facts: Vec<String>,
    pub size: String,
}

#[derive(Default)]
struct Matcher {
    set: Option<RegexSet>,
    tags: Vec<Tag>,
}
struct Tag {
    label: String,
    group: String,
    key: String,
}

pub(super) fn supported(filter: &Value) -> bool {
    usable(filter)
        && RegexSetBuilder::new([filter["pattern"].as_str().unwrap_or("").trim()])
            .size_limit(128 * 1024)
            .dfa_size_limit(64 * 1024)
            .nest_limit(32)
            .build()
            .is_ok()
}

impl Matcher {
    fn compile(item: &Value, summary: &mut Summary, alive: &AtomicBool) -> Result<Self> {
        let mut patterns = Vec::new();
        let mut tags = Vec::new();
        summary.skipped = 0;
        for f in filters(item) {
            tasks::check(alive)?;
            if !supported(f) {
                summary.skipped += 1;
                continue;
            }
            if !enabled(f) {
                continue;
            }
            let Some(label) = f["name"].as_str().and_then(inputs::text) else {
                continue;
            };
            let image = f["imageURL"].as_str().unwrap_or("").trim();
            tags.push(Tag {
                key: if image.is_empty() {
                    label.to_lowercase()
                } else {
                    image.to_lowercase()
                },
                label,
                group: f["groupId"].as_str().unwrap_or("").trim().into(),
            });
            patterns.push(f["pattern"].as_str().unwrap_or("").trim());
        }
        summary.enabled = tags.len();
        summary.examples = tags.iter().take(3).map(|t|t.label.clone()).collect();
        if tags.is_empty() {
            return Ok(Self::default());
        }
        tasks::check(alive)?;
        let set = RegexSetBuilder::new(patterns)
            .size_limit(2 * 1024 * 1024)
            .dfa_size_limit(256 * 1024)
            .nest_limit(32)
            .build()
            .map_err(|_| TOO_LARGE)?;
        tasks::check(alive)?;
        Ok(Self {
            set: Some(set),
            tags,
        })
    }

    fn labels(&self, fields: &[String], playback: Option<&str>) -> Vec<String> {
        let Some(set) = &self.set else {
            return Vec::new();
        };
        let mut hits = vec![false; self.tags.len()];
        let mut covered = HashSet::new();
        if let Some(decoder) = playback {
            for i in set.matches(decoder).iter() {
                hits[i] = true;
                let group = self.tags[i].group.as_str();
                if !group.is_empty() {
                    covered.insert(group);
                }
            }
        }
        for field in fields {
            for i in set.matches(field).iter() {
                if !covered.contains(self.tags[i].group.as_str()) {
                    hits[i] = true;
                }
            }
        }
        let mut seen = HashSet::new();
        self.tags
            .iter()
            .zip(hits)
            .filter(|(tag, hit)| *hit && seen.insert(&tag.key))
            .map(|(tag, _)| tag.label.clone())
            .collect()
    }
}

pub(super) fn validate(item: &Value, summary: &mut Summary, alive: &AtomicBool) -> Result<()> {
    Matcher::compile(item, summary, alive)?;
    if summary.skipped == filters(item).len() {
        return Err(INVALID.into());
    }
    Ok(())
}

pub struct Engine {
    plan: Plan,
    settings: Settings,
    list: Matcher,
    player: Option<Matcher>,
}
impl Plan {
    /// Compile only the active rule set and the optional separate player
    /// selection. Never run regex compilation on the render thread.
    pub fn compile(self, alive: &AtomicBool) -> Result<Engine> {
        tasks::check(alive)?;
        let rules = Rules::read(&self.settings)?;
        let mut settings = Settings::from_rules(&self.settings, &rules);
        let active = settings.imports.iter().position(|s| s.active);
        let mut compile =
            |i: usize| Matcher::compile(&rules.entries[i], &mut settings.imports[i], alive);
        let list = active.map(&mut compile).transpose()?.unwrap_or_default();
        let player = if settings.player && settings.player_source != active {
            settings.player_source.map(compile).transpose()?
        } else {
            None
        };
        tasks::check(alive)?;
        Ok(Engine {
            plan: self,
            settings,
            list,
            player,
        })
    }
}
impl Engine {
    /// Synchronous convenience for background callers. When cancellation or
    /// validation feedback is needed, use Plan::compile.
    pub fn new(p: &Profile) -> Self {
        let plan = Plan::new(p);
        match plan.clone().compile(&AtomicBool::new(true)) {
            Ok(engine) => engine,
            Err(_) => Self {
                settings: Settings::from_rules(&plan.settings, &Rules::default()),
                plan,
                list: Matcher::default(),
                player: None,
            },
        }
    }
    pub fn current(&self, p: &Profile) -> bool {
        self.plan.current(p)
    }
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub fn list(&self, source: &Source) -> Projection {
        let mut fields = metadata(source);
        let count = fields.len();
        if count > 1 && self.list.set.is_some() {
            fields.push(fields.join(" "));
        }
        let labels = self.list.labels(&fields, None);
        let facts = facts(&fields[..count], &labels);
        Projection {
            labels,
            facts,
            size: if self.settings.size {
                size(source.video_size)
            } else {
                String::new()
            },
        }
    }

    /// Supply only decoder facts, e.g. the measured resolution, channels
    /// and audio codec. Different metadata fields never share a player hit.
    pub fn player(&self, source: &Source, decoder: &str) -> Projection {
        if !self.settings.player || self.settings.imports.is_empty() {
            return Projection::default();
        }
        let fields = metadata(source);
        let decoder = inputs::text(decoder);
        let labels = self
            .player
            .as_ref()
            .unwrap_or(&self.list)
            .labels(&fields, decoder.as_deref());
        let facts = facts(decoder.as_slice(), &labels);
        Projection {
            labels,
            facts,
            size: String::new(),
        }
    }
}

fn metadata(source: &Source) -> Vec<String> {
    let mut fields = Vec::new();
    for raw in source.badge_inputs.iter().take(24) {
        inputs::push(&mut fields, raw);
    }
    if fields.is_empty() {
        // Other adapters and saved sources have no original provider labels.
        // Never turn the basename guessed from a playback URL into input.
        let guessed = source.uri.contains("://")
            && !source.filename.is_empty()
            && source
                .uri
                .split(['?', '#'])
                .next()
                .and_then(|v| v.rsplit('/').next())
                == Some(source.filename.as_str());
        if !guessed {
            inputs::push(&mut fields, &source.filename);
        }
        for raw in [&source.name, &source.detail] {
            if !guessed || !raw.contains(&source.filename) {
                inputs::push(&mut fields, raw);
            }
        }
    }
    fields
}
fn facts(fields: &[String], labels: &[String]) -> Vec<String> {
    let values = fields
        .iter()
        .chain(labels)
        .map(String::as_str)
        .collect::<Vec<_>>();
    release::describe("", "", &values)
        .facts
        .into_iter()
        .map(str::to_owned)
        .collect()
}
fn size(bytes: u64) -> String {
    let mib = bytes as f64 / (1024. * 1024.);
    if bytes == 0 {
        String::new()
    } else if mib < 1024. {
        format!("{mib:.0} MB")
    } else {
        format!("{:.1} GB", mib / 1024.)
    }
}
