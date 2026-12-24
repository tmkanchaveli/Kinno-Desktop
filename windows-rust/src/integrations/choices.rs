//! The four desktop tracker preferences are viewer settings. Keep the stored
//! selection even if a provider is offline, unsupported or from a newer build.
use super::*;
const RELATED: &str = "moreLikeThisSource";
const WINDOW: &str = "continueWatchingDaysCap";
const ANIME: &str = "simklAnimeIdPreference";
const RATING: &str = "ratingSource";
pub const DAYS: [u16; 7] = [14, 30, 60, 90, 180, 365, 0];
pub const RATINGS: [Provider; 5] = [Simkl, MdbList, AniList, WeTrakr, PublicMetaDb];
#[derive(Clone, Copy, Eq, PartialEq, Debug)]
pub enum More {
    Trakt,
    Tmdb,
    Simkl,
}
impl More {
    pub const ALL: [Self; 3] = [Self::Trakt, Self::Tmdb, Self::Simkl];
    pub fn label(self) -> &'static str {
        match self {
            Self::Trakt => "Trakt",
            Self::Tmdb => "TMDB",
            Self::Simkl => "Simkl",
        }
    }
    pub fn provider(self) -> Option<Provider> {
        match self {
            Self::Trakt => Some(Trakt),
            Self::Tmdb => None,
            Self::Simkl => Some(Simkl),
        }
    }
}
#[derive(Clone, Copy, Eq, PartialEq, Debug)]
pub enum Anime {
    Imdb,
    Mal,
    Kitsu,
    Tvdb,
}
impl Anime {
    pub const ALL: [Self; 4] = [Self::Imdb, Self::Mal, Self::Kitsu, Self::Tvdb];
    pub fn label(self) -> &'static str {
        match self {
            Self::Imdb => "IMDb",
            Self::Mal => "MAL",
            Self::Kitsu => "Kitsu",
            Self::Tvdb => "TVDB",
        }
    }
}
pub(super) fn import(p: &mut Profile, value: &Value) {
    for k in [RELATED, WINDOW, ANIME, RATING] {
        if let Some(v) = value.get(k) {
            p.tracking
                .preferences
                .entry(k.into())
                .or_insert_with(|| v.clone());
        }
    }
}
fn read<'a>(p: &'a Profile, key: &str) -> Option<&'a str> {
    p.tracking.preferences.get(key)?.as_str()
}
fn save(p: &mut Profile, key: &str, value: Value) -> Result<()> {
    if p.needs_pin() {
        return Err(STALE.into());
    }
    p.tracking.preferences.insert(key.into(), value);
    Ok(())
}
pub fn recommendations(p: &Profile) -> More {
    match read(p, RELATED) {
        Some("SIMKL") => More::Simkl,
        Some("TMDB") => More::Tmdb,
        _ => More::Trakt,
    }
}
pub fn effective_recommendations(p: &Profile) -> More {
    let choice = recommendations(p);
    if p.needs_pin() || choice.provider().is_some_and(|v| !p.tracking.connected(v)) {
        More::Tmdb
    } else {
        choice
    }
}
pub fn set_recommendations(p: &mut Profile, value: More) -> Result<()> {
    if value.provider().is_some_and(|v| !p.tracking.connected(v)) {
        return Err(MISSING.into());
    }
    save(p, RELATED, json!(value.label().to_ascii_uppercase()))
}
pub fn days(p: &Profile) -> u16 {
    match p.tracking.preferences.get(WINDOW).and_then(Value::as_i64) {
        Some(0) => 0,
        Some(n) => n.clamp(7, 365) as u16,
        None => 60,
    }
}
pub fn set_days(p: &mut Profile, value: u16) -> Result<()> {
    save(
        p,
        WINDOW,
        json!(if value == 0 { 0 } else { value.clamp(7, 365) }),
    )
}
pub fn cutoff(p: &Profile, now_ms: u64) -> Option<u64> {
    let cap = days(p);
    (cap > 0 && matches!(p.tracking.effective_progress(), Some(Trakt | PublicMetaDb)))
        .then(|| now_ms.saturating_sub(u64::from(cap) * 86_400_000))
}
pub fn visible(p: &Profile, updated_ms: u64, now_ms: u64) -> bool {
    cutoff(p, now_ms).is_none_or(|ms| updated_ms >= ms)
}
pub fn rating(p: &Profile) -> Option<Provider> {
    let raw = p.tracking.preferences.get(RATING)?.as_str()?.trim();
    Provider::ALL
        .into_iter()
        .find(|v| v.label().eq_ignore_ascii_case(raw))
}
pub fn effective_rating(p: &Profile) -> Option<Provider> {
    rating(p).filter(|&v| {
        RATINGS.contains(&v)
            && !p.needs_pin()
            && p.tracking.connected(v)
            && p.tracking
                .rating_viewer
                .as_ref()
                .is_some_and(|id| actions::viewer(p, v).as_ref() == Some(id))
    })
}
pub fn set_rating(p: &mut Profile, value: Option<Provider>) -> Result<()> {
    let before = effective_rating(p);
    if before != value
        && p.tracking
            .lifetime
            .0
            .lock()
            .map_err(|_| STALE)?
            .iter()
            .any(|v| Some(*v) == before || Some(*v) == value)
    {
        return Err("Wait for the tracker request to finish.".into());
    }
    if let Some(v) = value {
        if !RATINGS.contains(&v) {
            return Err("This tracker does not support personal ratings.".into());
        }
        if !p.tracking.connected(v) {
            return Err(MISSING.into());
        }
    }
    let viewer = value
        .map(|v| actions::viewer(p, v).ok_or(STALE))
        .transpose()?;
    save(
        p,
        RATING,
        json!(value.map(|v| v.label().to_ascii_lowercase())),
    )?;
    p.tracking.rating_viewer = viewer;
    if before != value {
        for provider in before.into_iter().chain(value) {
            p.tracking.bump(provider)
        }
    }
    Ok(())
}
pub fn anime(p: &Profile) -> Anime {
    match read(p, ANIME) {
        Some("MAL") => Anime::Mal,
        Some("KITSU") => Anime::Kitsu,
        Some("TVDB") => Anime::Tvdb,
        _ => Anime::Imdb,
    }
}
pub fn set_anime(p: &mut Profile, value: Anime) -> Result<()> {
    if anime(p) == value {
        return save(p, ANIME, json!(value.label().to_ascii_uppercase()));
    }
    let mut replacements = Vec::new();
    for provider in [Simkl, AniList] {
        let Some(feed) = p.tracking.snapshot(provider) else {
            continue;
        };
        let lease = Scope::new(p, provider)?.acquire()?;
        let mut feed = feed.clone();
        remap(&mut feed, provider, value)?;
        replacements.push((provider, feed, lease))
    }
    save(p, ANIME, json!(value.label().to_ascii_uppercase()))?;
    p.fetched.clear();
    for (provider, feed, _lease) in replacements {
        if let Some(account) = p.tracking.accounts.get_mut(&provider) {
            account.snapshot = Some(ArcSnapshot(Arc::new(feed)));
            p.tracking.bump(provider)
        }
    }
    Ok(())
}

fn family(id: &str) -> &str {
    id.split_once(':').map_or("imdb", |s| s.0)
}
pub(super) fn preferred(t: &Title, provider: Provider, choice: Anime) -> String {
    let find = |name: &str| {
        std::iter::once(&t.id)
            .chain(&t.external_ids)
            .find(|s| family(s) == name)
    };
    let order: &[&str] = if provider == AniList {
        match choice {
            Anime::Mal => &["mal", "kitsu", "imdb", "anilist"],
            Anime::Kitsu => &["kitsu", "mal", "imdb", "anilist"],
            Anime::Imdb | Anime::Tvdb => &["imdb", "kitsu", "mal", "anilist"],
        }
    } else if ["mal", "kitsu", "anidb"]
        .into_iter()
        .any(|name| find(name).is_some())
    {
        match choice {
            Anime::Mal => &["mal", "kitsu", "anidb"],
            Anime::Kitsu => &["kitsu", "mal", "anidb"],
            Anime::Tvdb => &["tvdb"],
            Anime::Imdb => &[],
        }
    } else {
        return t.id.clone();
    };
    order
        .iter()
        .copied()
        .chain([
            "imdb", "tmdb", "tvdb", "kitsu", "mal", "anidb", "anilist", "simkl",
        ])
        .find_map(find)
        .unwrap_or(&t.id)
        .clone()
}
/// AniList's native media query carries MAL alongside its own ID. Accept
/// additional aliases only from locally verified, unambiguous matches.
/// Never disclose titles to a separate mapping service to infer IDs.
pub(super) fn prepare(p: &Profile, provider: Provider, feed: &mut Snapshot) -> Result<()> {
    if !matches!(provider, Simkl | AniList) {
        return Ok(());
    }
    if provider == AniList {
        let index = aliases(p);
        for title in &mut feed.titles {
            let Ok(Some(i)) = target(p, &index, title) else {
                continue;
            };
            let local = &p.titles[i];
            let Ok(ids) = writes::target(Simkl, local) else {
                continue;
            };
            for id in feeds::ids(&ids) {
                if matches!(family(&id), "imdb" | "kitsu" | "mal")
                    && id != title.id
                    && !title.external_ids.contains(&id)
                {
                    title.external_ids.push(id)
                }
            }
        }
    }
    for t in &mut feed.titles {t.tracker_origin=Some(provider)}
    remap(feed, provider, anime(p))
}
fn remap(feed: &mut Snapshot, provider: Provider, choice: Anime) -> Result<()> {
    let mut titles = BTreeMap::new();
    let mut episodes = BTreeMap::new();
    let mut seen = std::collections::BTreeSet::new();
    for t in &mut feed.titles {
        let next = preferred(t, provider, choice);
        let old_key = t.key();
        if next != t.id {
            let index = t
                .external_ids
                .iter()
                .position(|id| id == &next)
                .ok_or(INVALID)?;
            std::mem::swap(&mut t.id, &mut t.external_ids[index]);
            let key = t.key();
            for ep in &mut t.episodes {
                let old = format!("{}|{}", old_key, ep.id);
                ep.id = if t.kind == "movie" {
                    t.id.clone()
                } else {
                    format!("{}:{}:{}", t.id, ep.season, ep.number)
                };
                episodes.insert(old, format!("{}|{}", key, ep.id));
            }
            titles.insert(old_key, key);
        }
        if !seen.insert(t.key()) {
            return Err(
                "More than one title uses this anime ID. Choose a different ID source.".into(),
            );
        }
    }
    for list in feed.lists.iter_mut().chain(&mut feed.hidden_lists) {
        for id in &mut list.titles {
            if let Some(next) = titles.get(id) {
                id.clone_from(next)
            }
        }
    }
    for (old, next) in episodes {
        if let Some(v) = feed.progress.remove(&old)
            && feed.progress.insert(next.clone(), v).is_some()
        {
            return Err(INVALID.into());
        }
        if let Some(v) = feed.percent.remove(&old)
            && feed.percent.insert(next.clone(), v).is_some()
        {
            return Err(INVALID.into());
        }
        if feed.rewatching.remove(&old) {
            feed.rewatching.insert(next);
        }
    }
    Ok(())
}


 
// The search directory shares these exact preferences with the consumers.
// Avoid a second editable copy in the top-level player properties.
pub(crate) fn stored<'a>(p:&'a Profile,key:&str)->Option<&'a str>{
    let value=p.tracking.preferences.get(key)?;
    if key==WINDOW {
        // Arbitrary imported day caps remain selectable for Undo, even if
        // not among the seven standard choices. Build the labels once.
        static NUMBERS:std::sync::LazyLock<Vec<String>>=std::sync::LazyLock::new(||
            (0..=365).map(|v|v.to_string()).collect());
        return value.as_i64().map(|_|NUMBERS[days(p) as usize].as_str()).or(Some("invalid"))
    }
    if key==RATING{
        return if value.is_null(){None}else{
            Some(match rating(p){
                Some(Simkl)=>"simkl",Some(MdbList)=>"mdblist",Some(AniList)=>"anilist",
                Some(WeTrakr)=>"wetrakr",Some(PublicMetaDb)=>"publicmetadb",_=>"invalid",
            })
        }
    }
    Some(value.as_str().unwrap_or("invalid"))
}
pub(crate) fn edit(p:&mut Profile,key:&str,value:Option<&str>)->Result<()> {
    match key {
        RELATED if value.is_some()&&value!=Some("AUTO")=>{
            let choice=More::ALL.into_iter().find(|v|value.is_some_and(|s|v.label().eq_ignore_ascii_case(s))).ok_or(INVALID)?;
            set_recommendations(p,choice)?
        },
        RATING=>{
            let choice=value.filter(|s|*s!="off").map(|s|RATINGS.into_iter().find(|v|v.label().eq_ignore_ascii_case(s)).ok_or(INVALID)).transpose()?;
            set_rating(p,choice)?
        }
        WINDOW=>set_days(p,value.unwrap_or("60").parse().map_err(|_|INVALID)?)?,
        ANIME=>{
            let choice=Anime::ALL.into_iter().find(|v|v.label().eq_ignore_ascii_case(value.unwrap_or("IMDB"))).ok_or(INVALID)?;
            set_anime(p,choice)?
        }
        RELATED=>{}
        _=>return Err(INVALID.into()),
    }
    if value.is_none()||key==RELATED&&value==Some("AUTO")||key==RATING&&value==Some("off"){
        p.tracking.preferences.remove(key);
    }
    Ok(())
}


// The library and bookmark keys are stable. A different tracker ID should
// affect future lookups without orphaning local progress or saved downloads.
pub fn title_lookup(p:&Profile,t:&Title)->Option<String>{
    let owner=t.tracker_origin.or_else(||{
        // Older native copies predate tracker_origin. Their namespace is
        // unambiguous only on imported tracker rows.
        if t.provider!="tracker"{return None}
        let has=|name:&str|std::iter::once(&t.id).chain(t.external_ids.iter()).any(|v|family(v)==name);
        if has("simkl"){Some(Simkl)}else if has("anilist"){Some(AniList)}else{None}
    })?;
    if !matches!(owner,Simkl|AniList)||t.server.is_some()||matches!(t.provider.as_str(),"fixture"|"local"){return None}
    let next=preferred(t,owner,anime(p));
    if next==t.id{return None}
    let valid=match next.split_once(':'){
        Some(("mal"|"kitsu"|"anilist"|"simkl"|"anidb"|"tvdb"|"tmdb",digits))=>writes::numeric(digits),
        Some(_)=>false,
        None=>next.strip_prefix("tt").is_some_and(|s|(5..=12).contains(&s.len())&&writes::numeric(s))
    };
    valid.then_some(next)
}
pub fn episode_lookup(p:&Profile,t:&Title,ep:&Episode)->Option<String>{
    let next=title_lookup(p,t)?;
    if t.kind=="movie"{return (ep.id==t.id).then_some(next)}
    // Preserve opaque provider-specific coordinates. Only replace the
    // canonical title prefix of service-generated episode identifiers.
    let suffix=format!(":{}:{}",ep.season,ep.number);
    if ep.number==0||ep.id.strip_suffix(&suffix)!=Some(t.id.as_str()){return None}
    Some(format!("{next}{suffix}"))
}
pub fn remember_origin(p:&mut Profile,key:&str,incoming:&Title,service:Provider){
    if !matches!(service,AniList|Simkl){return}
    let Some(local)=p.titles.iter_mut().find(|v|v.key()==key)else{return};
    if local.provider!="tracker"&&local.tracker_origin.is_none(){return}
    // Only called after local_key has checked all namespaces for conflicts.
    for id in std::iter::once(&incoming.id).chain(&incoming.external_ids){
        if id!=&local.id&&!local.external_ids.contains(id){local.external_ids.push(id.clone())}
    }
    local.tracker_origin=Some(service);
}

