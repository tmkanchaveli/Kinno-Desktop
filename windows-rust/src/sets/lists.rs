//! A folder can combine add-on offsets, TMDB pages and Trakt item offsets.
//! Each reader advances its own cursor. The viewer only schedules and retries.
use super::*;
use crate::{integrations::public_lists as trakt, tmdb::lists as tmdb};
use std::sync::atomic::AtomicBool;

const UNAVAILABLE: &str = "Source unavailable. Check the source in Edit collection.";

pub(super) fn normalized(source: &V) -> Option<String> {
    tmdb::query_id(source).or_else(|| trakt::query_id(source))
}

pub fn source_key(d: &Data, source: &V) -> Result<String> {
    let provider = text(source, "provider");
    if provider.eq_ignore_ascii_case("tmdb") {
        return tmdb::Client::from_data(d)?
            .query_id(source)
            .ok_or_else(|| "Check this TMDB source and its filters.".into());
    }
    if provider.eq_ignore_ascii_case("trakt") {
        return trakt::scoped_id(d.active(), source);
    }
    let (addon, catalog) = resolve(d, source).ok_or(UNAVAILABLE)?;
    Ok(query_id(addon, catalog, genre(source)))
}

enum Reader {
    Addon(Box<(Addon, Catalog)>),
    Tmdb(tmdb::Client),
    Trakt(trakt::Client),
}
pub struct Load {
    reader: Reader,
    source: V,
    skip: usize,
}
pub struct Reply(Load, Batch);

impl Load {
    pub fn new(d: &Data, source: &V, skip: usize) -> Result<Self> {
        let provider = text(source, "provider");
        let reader = if provider.eq_ignore_ascii_case("tmdb") {
            Reader::Tmdb(tmdb::Client::from_data(d)?)
        } else if provider.eq_ignore_ascii_case("trakt") {
            Reader::Trakt(trakt::Client::from_profile(d.active())?)
        } else {
            let (addon, catalog) = resolve(d, source).ok_or(UNAVAILABLE)?;
            Reader::Addon(Box::new((addon.clone(), catalog.clone())))
        };
        Ok(Self {
            reader,
            source: source.clone(),
            skip,
        })
    }

    pub fn run(self, agent: &ureq::Agent, alive: &AtomicBool) -> Result<Reply> {
        crate::tasks::check(alive)?;
        let batch = match &self.reader {
            Reader::Addon(pair) => {
                providers::catalog(agent, &pair.0, &pair.1, "", self.skip, genre(&self.source))?
            }
            Reader::Tmdb(client) => client.page(agent, alive, &self.source, self.skip)?,
            Reader::Trakt(client) => client.page(agent, alive, &self.source, self.skip)?,
        };
        Ok(Reply(self, batch))
    }
}

impl Reply {
    pub fn commit(self, d: &mut Data, key: &str, page: Page) -> Result<()> {
        let Self(load, batch) = self;
        let paging = match load.reader {
            Reader::Addon(pair) => pair.1.paging,
            Reader::Tmdb(client) => {
                client.check_data(d)?;
                true
            }
            Reader::Trakt(client) => {
                client.check_profile(d.active())?;
                true
            }
        };
        if source_key(d, &load.source)? != key {
            return Err("The source changed. Reopen the folder.".into());
        }
        let p = d.active_mut();
        apply(p, key, page, load.skip, paging, batch)?;
        providers::prune(p);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn title(id: &str, count: usize) -> Batch {
        Batch {
            count,
            titles: vec![Title {
                id: id.into(),
                kind: "movie".into(),
                ..Default::default()
            }],
        }
    }

    fn imported(source: &V) -> Data {
        let mut d = Data::default();
        d.active_mut().replica.collections = sync::collections(json!([{
            "id":"films","title":"Films","folders":[{"id":"a","title":"A","sources":[source]}]
        }]))
        .unwrap();
        d
    }

    #[test]
    fn tmdb_cache_and_late_reply_follow_the_viewer_and_language() {
        let s = json!({"provider":"tmdb","tmdbSourceType":"LIST","tmdbId":901,"title":"Imported"});
        let mut d = imported(&s);
        assert!(source_key(&d, &s).is_err());
        d.active_mut()
            .settings
            .insert(crate::tmdb::CREDENTIAL.into(), "synthetic".into());
        let key = source_key(&d, &s).unwrap();
        assert!(!key.contains("synthetic"));
        let mut other = s.clone();
        other["title"] = json!("Renamed");
        assert!(same_source(&s, &other));
        other["tmdbSourceType"] = json!("COLLECTION");
        assert!(!same_source(&s, &other));
        Reply(Load::new(&d, &s, 0).unwrap(), title("tmdb:10", 1))
            .commit(&mut d, &key, Page::default())
            .unwrap();
        retain(&mut d);
        let first = page(&d, &s).unwrap();
        assert!(first.more && first.next == 1);
        assert!(page(&d, &other).is_none());
        let late = Reply(Load::new(&d, &s, 1).unwrap(), title("tmdb:11", 0));
        d.active_mut().settings.insert(
            crate::prefs::Key::TmdbLanguage.spec().id.into(),
            "fr-FR".into(),
        );
        assert!(late.commit(&mut d, &key, first).is_err());
        assert!(page(&d, &s).is_none());
        assert_eq!(d.active().titles.len(), 1);
        retain(&mut d);
        assert!(d.active().set_pages.is_empty());
    }

    #[test]
    fn trakt_uses_raw_page_cursor_and_never_reuses_another_account() {
        let s = json!({"provider":"trakt","traktListId":55,"sortBy":"rank","mediaType":"movie"});
        let mut d = imported(&s);
        let login = |subject: &str| {
            serde_json::from_value(json!({"accounts":{"trakt":{"login":{
            "client":"fixture-app","subject":subject,"access":"fake","fixture":"http://127.0.0.1:1"
        }}}})).unwrap()
        };
        assert!(source_key(&d, &s).is_err());
        d.active_mut().tracking = login("first-viewer");
        let key = source_key(&d, &s).unwrap();
        assert!(!key.contains("fixture") && !key.contains("first-viewer"));
        let mut alias = s.clone();
        alias["traktListId"] = json!("55");
        assert!(same_source(&s, &alias));
        alias["mediaType"] = json!("tv");
        assert!(!same_source(&s, &alias));
        Reply(Load::new(&d, &s, 0).unwrap(), title("tt7600001", 50))
            .commit(&mut d, &key, Page::default())
            .unwrap();
        retain(&mut d);
        let first = page(&d, &s).unwrap();
        assert!(first.more && first.next == 50);
        let second = || title("tt7600051", 0);
        let late = Reply(Load::new(&d, &s, 50).unwrap(), second());
        Reply(Load::new(&d, &s, 50).unwrap(), second())
            .commit(&mut d, &key, first.clone())
            .unwrap();
        let last = page(&d, &s).unwrap();
        assert!(!last.more && last.keys.len() == 2);
        let mut d: Data = serde_json::from_value(serde_json::to_value(d).unwrap()).unwrap();
        assert!(page(&d, &s).is_some());
        d.active_mut().tracking = login("second-viewer");
        assert!(late.commit(&mut d, &key, first).is_err());
        assert!(page(&d, &s).is_none());
        assert_ne!(key, source_key(&d, &s).unwrap());
        assert!(
            source_key(
                &d,
                &json!({"provider":"trakt","traktListId":"https://invalid.test"})
            )
            .is_err()
        );
    }
}
