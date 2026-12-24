use super::*;

pub(super) fn show_query(id: u32) -> String {
    format!("{{ findShowsByExternalId(service: ANILIST, serviceId: \"{id}\") {{ id }} }}")
}
pub(super) fn show_id(show: &V) -> Option<&str> {
    show["id"].as_str().filter(|s| {
        !s.is_empty()
            && s.len() <= 128
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    })
}
pub(super) fn success(v: &V) -> bool {
    v["data"].is_object()
        && (v["errors"].is_null() || v["errors"].as_array().is_some_and(Vec::is_empty))
}
fn segment(start_ms: u64, end_ms: u64, kind: Kind, provider: &'static str) -> Option<Interval> {
    let interval = Interval {
        start_ms,
        end_ms,
        kind,
        provider,
    };
    interval.valid().then_some(interval)
}

fn aniskip(v: &V) -> Option<Vec<Interval>> {
    if v["found"] != true {
        return None;
    }
    Some(
        v["results"]
            .as_array()?
            .iter()
            .take(256)
            .filter_map(|r| {
                let kind = match r["skipType"].as_str()?.trim().to_ascii_lowercase().as_str() {
                    "intro" | "opening" | "op" | "mixed-op" => Kind::Intro,
                    "ed" | "ending" | "mixed-ed" | "credits" | "outro" => Kind::Outro,
                    "recap" => Kind::Recap,
                    _ => return None,
                };
                let t = &r["interval"];
                segment(
                    milliseconds(t["startTime"].as_f64()?)?,
                    milliseconds(t["endTime"].as_f64()?)?,
                    kind,
                    "aniskip",
                )
            })
            .collect(),
    )
}

fn timestamps(episode: &V) -> Option<Vec<Interval>> {
    let rows = episode["timestamps"].as_array()?;
    if rows.len() > 1024 {
        return None;
    }
    let mut marks = Vec::with_capacity(rows.len());
    for row in rows {
        let at = milliseconds(row["at"].as_f64()?)?;
        let kind = match row["type"]["name"]
            .as_str()?
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "intro" | "new intro" | "mixed intro" => Some(Kind::Intro),
            "credits" | "new credits" | "mixed credits" => Some(Kind::Outro),
            "recap" => Some(Kind::Recap),
            _ => None,
        };
        // Story markers delimit an earlier opening, even though they have
        // no action of their own. Never discard them before pairing times.
        marks.push((at, kind));
    }
    marks.sort_by_key(|m| m.0);
    let duration = if episode["baseDuration"].is_null() {
        None
    } else {
        Some(milliseconds(episode["baseDuration"].as_f64()?)?)
    };
    Some(
        marks
            .iter()
            .enumerate()
            .filter_map(|(i, &(start, kind))| {
                let kind = kind?;
                let end = match marks.get(i + 1) {
                    Some(next) => next.0,
                    None if kind == Kind::Outro
                        && duration.is_none_or(|d| start >= d / 2 && start < d) =>
                    {
                        u64::MAX
                    }
                    _ => return None,
                };
                segment(start, end, kind, "animeskip")
            })
            .collect(),
    )
}
fn best(episodes: &[V], episode: u32) -> Vec<Interval> {
    let mut score = (0, 0);
    let mut winner = Vec::new();
    for ep in episodes {
        if parse(&ep["number"]) != Some(episode) {
            continue;
        }
        let Some(items) = timestamps(ep) else {
            continue;
        };
        let categories = items
            .iter()
            .map(|i| i.kind)
            .collect::<std::collections::BTreeSet<_>>();
        let result = (categories.len(), items.len());
        if result > score {
            score = result;
            winner = items;
        }
    }
    winner
}
fn parse(value: &V) -> Option<u32> {
    value
        .as_u64()
        .and_then(|x| u32::try_from(x).ok())
        .or_else(|| number(value.as_str()?))
}

impl Run<'_> {
    pub(super) fn mal(&self, id: u32, episode: u32) -> Option<Vec<Interval>> {
        let mut url = endpoint(
            &self.services.aniskip,
            &format!("skip-times/{id}/{episode}"),
        )?;
        for t in ["op", "ed", "recap", "mixed-op", "mixed-ed"] {
            url.query_pairs_mut().append_pair("types", t);
        }
        url.query_pairs_mut().append_pair("episodeLength", "0");
        aniskip(&self.get(&url, None)?)
    }
    fn graphql(&self, query: String) -> Option<V> {
        let client = &self.services.anime_client;
        if !self.services.anime_enabled || !token(client) {
            return None;
        }
        let url = endpoint(&self.services.graphql, "graphql")?;
        let response = self
            .agent
            .post(url.as_str())
            .config()
            .max_redirects(0)
            .timeout_global(Some(self.remaining()?))
            .build()
            .header("X-Client-ID", client.as_str())
            .header("Content-Type", "application/json")
            .send(json!({"query":query}).to_string())
            .ok()?;
        let data = decode(response)?;
        self.remaining()?;
        success(&data).then_some(data)
    }
    pub(super) fn anilist(&self, id: u32, episode: u32) -> Option<Vec<Interval>> {
        let shows = self.graphql(show_query(id))?;
        let mut tried = std::collections::BTreeSet::new();
        for show in shows["data"]["findShowsByExternalId"]
            .as_array()?
            .iter()
            .take(4)
        {
            let Some(key) = show_id(show) else {
                continue;
            };
            if !tried.insert(key) {
                continue;
            }
            let query = format!(
                "{{ findEpisodesByShowId(showId: \"{key}\") {{ season number baseDuration timestamps {{ at type {{ name }} }} }} }}"
            );
            // A successful, empty catalogue entry may have a sibling.
            // An authentication failure, rate limit, malformed response or
            // transport error must not cause another request with this ID.
            let data = self.graphql(query)?;
            let episodes = data["data"]["findEpisodesByShowId"].as_array()?;
            let candidate = best(episodes, episode);
            if !candidate.is_empty() {
                return Some(candidate);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marker(at: f64, name: &str) -> V {
        json!({"at":at,"type":{"name":name}})
    }

    #[test]
    fn incomplete_openings_duplicates_and_early_endings_are_discarded() {
        for name in [
            "Intro",
            "Recap",
            "New Intro",
            "Mixed Intro",
            "Credits",
            "New Credits",
            "Mixed Credits",
        ] {
            let ep = json!({"baseDuration":240,"timestamps":[marker(90.,name)]});
            assert!(timestamps(&ep).unwrap().is_empty());
        }
        let unknown = json!({"timestamps":[marker(90.,"Mixed Credits")]});
        assert_eq!(timestamps(&unknown).unwrap()[0].end_ms, u64::MAX);
        let duplicates =
            json!({"timestamps":[marker(1.,"Intro"),marker(1.,"Story"),marker(120.,"Story")]});
        assert!(timestamps(&duplicates).unwrap().is_empty());
        let broken = json!({"timestamps":[marker(1.,"Intro"),marker(-1.,"Story")]});
        assert!(timestamps(&broken).is_none());
    }

    #[test]
    fn most_categories_then_most_entries_then_earliest_matching_episode_wins() {
        let item = |start: f64| {
            json!({"number":"6","timestamps":[marker(130.,"Story"),marker(45.,"Intro"),
            marker(40.,"Story"),marker(start,"Intro"),marker(180.,"New Credits")]})
        };
        let first = json!({"number":"6","timestamps":[marker(1.,"Intro"),marker(35.,"Story"),marker(200.,"Credits")]});
        let output = best(&[first, item(3.), item(5.)], 6);
        assert_eq!(output.len(), 3);
        assert_eq!((output[0].start_ms, output[0].end_ms), (3000, 40000));
        assert_eq!(output[1].end_ms, 130000);
        assert_eq!(output[2].kind, Kind::Outro);
    }
}
