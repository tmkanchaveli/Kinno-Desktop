use super::*;
use crate::integrations::debrid::files;
use std::collections::{BTreeMap, BTreeSet};

fn magnet(hash: &str) -> String {
    format!("magnet:?xt=urn:btih:{hash}")
}

impl Client<'_> {
    fn safe_file(&self, name: &str, folder: &str) -> bool {
        let safe = |s: &str| {
            super::super::projection::safe(s) && !(self.key.len() >= 6 && s.contains(self.key))
        };
        safe(name) && !folder.contains("://") && folder.split('/').all(safe)
    }

    fn cached(&mut self, hashes: &[String]) -> Result<BTreeMap<String, u64>> {
        let mut values = BTreeMap::new();
        for chunk in hashes.chunks(50) {
            match self.provider {
                Provider::Torbox => {
                    let data = self.authorized(
                        "/v1/api/torrents/checkcached?format=object",
                        Body::Json(json!({"hashes":chunk})),
                    )?;
                    let entries = data["data"].as_object().ok_or(INVALID)?;
                    for (k, v) in entries {
                        let Some(key) = hash(k) else { continue };
                        if chunk.contains(&key)
                            && v.is_object()
                            && (v["hash"].is_null() || text(&v["hash"]).eq_ignore_ascii_case(&key))
                        {
                            values.insert(key, unsigned(&v["size"]).unwrap_or_default());
                        }
                    }
                }
                Provider::Premiumize => {
                    let body = url::form_urlencoded::Serializer::new(String::new())
                        .extend_pairs(chunk.iter().map(|h| ("items[]", magnet(h))))
                        .finish();
                    let data = self.authorized("/api/cache/check", Body::Form(body))?;
                    let states = data["response"]
                        .as_array()
                        .filter(|a| a.len() == chunk.len())
                        .ok_or(INVALID)?;
                    for (i, state) in states.iter().enumerate() {
                        if state.as_bool().ok_or(INVALID)? {
                            values.insert(
                                chunk[i].clone(),
                                unsigned(&data["filesize"][i]).unwrap_or_default(),
                            );
                        }
                    }
                }
            }
        }
        Ok(values)
    }

    pub fn availability(
        &mut self,
        rows: &mut [Source],
        limit: usize,
        background: bool,
    ) -> Result<()> {
        let mut seen = BTreeSet::new();
        let scope = std::sync::Arc::new(self.scope.clone());
        if rows
            .iter()
            .filter_map(|s| s.debrid.as_ref())
            .any(|c| !scope.accepts(c))
        {
            return Err(STALE.into());
        }
        let mut hashes: Vec<_> = rows
            .iter()
            .filter_map(|s| s.debrid.as_ref())
            .filter(|c| {
                c.details.direct.is_none()
                    && c.cached.is_none()
                    && seen.insert(c.details.hash.clone())
            })
            .map(|c| c.details.hash.clone())
            .take(limit)
            .collect();
        if background {
            let allowed = self.scope.activity.allocate(hashes.len());
            hashes.truncate(allowed);
            seen.retain(|hash| hashes.contains(hash));
        }
        let values = self.cached(&hashes)?;
        for row in rows {
            if let Some(candidate) = row.debrid.as_mut()
                && candidate.details.direct.is_none()
                && seen.contains(&candidate.details.hash)
            {
                candidate.checked = Some(scope.clone());
                candidate.cached = Some(values.contains_key(&candidate.details.hash));
                if candidate.size == 0 {
                    candidate.size = values
                        .get(&candidate.details.hash)
                        .copied()
                        .unwrap_or_default()
                }
            }
        }
        Ok(())
    }

    pub fn resolve(&mut self, source: Source, episode: Option<(u32, u32)>) -> Result<Outcome> {
        let c = source.debrid.as_ref().ok_or(STALE)?;
        if c.cached != Some(true)
            && !self
                .cached(std::slice::from_ref(&c.details.hash))?
                .contains_key(&c.details.hash)
        {
            return Err(MISS.into());
        }
        let magnet = magnet(&c.details.hash);
        let chosen = match self.provider {
            Provider::Torbox => {
                // The foreground consent prompt covers this single cached-only
                // addition. Never replay after an error or remove user content.
                let response = self.authorized("/v1/api/torrents/createtorrent",Body::Cached(magnet))
                    .map_err(|message| {
                        if matches!(message.as_str(),MISS|SIGN_IN|"Cancelled."){
                            message
                        }else{
                            "Torbox might have added this item. Check the cloud library before trying again.".into()
                        }
                    })?;
                let entry = &response["data"];
                let id = files::id(&entry["torrent_id"])
                    .or_else(|| files::id(&entry["id"]))
                    .ok_or(INVALID)?;
                if !entry["hash"].is_null()
                    && !text(&entry["hash"]).eq_ignore_ascii_case(&c.details.hash)
                {
                    return Err(INVALID.into());
                }
                let data = self.authorized(
                    &format!("/v1/api/torrents/mylist?id={id}&bypass_cache=true"),
                    Body::Empty,
                )?;
                let item = &data["data"];
                if (!item["id"].is_null() && files::id(&item["id"]).as_ref() != Some(&id))
                    || (!item["hash"].is_null()
                        && !text(&item["hash"]).eq_ignore_ascii_case(&c.details.hash))
                {
                    return Err(INVALID.into());
                }
                files::select(self.scope, source, episode, Some(&id), &item["files"])?
            }
            Provider::Premiumize => {
                let data = self.authorized(
                    "/api/transfer/directdl",
                    Body::Form(form(&[("src", &magnet)])),
                )?;
                files::select(self.scope, source, episode, None, &data["content"])?
            }
        };
        match chosen {
            Ok(file) => {
                if !self.safe_file(&file.name, &file.folder) {
                    return Err(INVALID.into());
                }
                let mut row = (*file.source).clone();
                row.filename = file.name;
                row.video_size = file.size;
                self.open(row, file.link)
                    .map(Box::new)
                    .map(Outcome::Playable)
            }
            Err(choices) => {
                if !choices.iter().all(|f| self.safe_file(&f.name, &f.folder)) {
                    return Err(INVALID.into());
                }
                Ok(Outcome::Choose(choices))
            }
        }
    }

    pub fn open(&mut self, mut source: Source, link: Link) -> Result<Source> {
        let raw = match (self.provider, link) {
            (Provider::Torbox, Link::Torbox { kind, id, file }) => {
                let param = match kind {
                    "torrents" => "torrent_id",
                    "usenet" => "usenet_id",
                    "webdl" => "web_id",
                    _ => return Err(INVALID.into()),
                };
                let query = form(&[
                    ("token", self.key),
                    (param, &id),
                    ("file_id", &file),
                    ("zip_link", "false"),
                    ("redirect", "false"),
                    ("append_name", "false"),
                ]);
                let response =
                    self.authorized(&format!("/v1/api/{kind}/requestdl?{query}"), Body::Empty)?;
                text(&response["data"]).to_owned()
            }
            (Provider::Premiumize, Link::Premiumize { id }) => {
                let result = self.authorized(&format!("/api/item/details?id={id}"), Body::Empty)?;
                if !result["id"].is_null() && files::id(&result["id"]).as_ref() != Some(&id) {
                    return Err(INVALID.into());
                }
                if !text(&result["name"]).is_empty() {
                    source.filename = files::label(text(&result["name"]))
                }
                if let Some(size) = unsigned(&result["size"]) {
                    source.video_size = size
                }
                text(&result["link"]).to_owned()
            }
            (Provider::Premiumize, Link::Signed(raw)) => raw,
            _ => return Err(STALE.into()),
        };
        // A provider may use a different CDN. Never follow its URL in this
        // client or pass along the add-on or provider Authorization headers.
        let url = net::endpoint(&raw).map_err(|_| INVALID)?;
        if let Some(origin) = self.fixture {
            if url.origin().ascii_serialization() != origin {
                return Err(INVALID.into());
            }
        } else if url.scheme() != "https" || url.domain().is_none() || net::local(&url) {
            return Err(INVALID.into());
        }
        if !self.safe_file(&source.filename, "")
            || raw.contains(self.key)
            || url
                .query_pairs()
                .any(|(k, v)| k.contains(self.key) || v.contains(self.key))
        {
            return Err(INVALID.into());
        }
        source.debrid = None;
        source.peer = None;
        source.headers.clear();
        source.remote.clear();
        source.subtitles.clear();
        source.server = None;
        source.uri = url.to_string();
        source.provider = format!("debrid:{}", self.provider.id());
        Ok(source)
    }

    pub fn browse(&mut self) -> Result<Vec<CloudItem>> {
        let mut rows = Vec::new();
        match self.provider {
            Provider::Torbox => {
                for kind in ["torrents", "usenet", "webdl"] {
                    let mut seen = BTreeSet::new();
                    let mut offset = 0;
                    let mut limit = 100;
                    loop {
                        self.check()?;
                        let data = match self.authorized(
                            &format!("/v1/api/{kind}/mylist?offset={offset}&limit={limit}"),
                            Body::Empty,
                        ) {
                            Err(e)
                                if e == TOO_LARGE && limit > 1 && self.bytes < 48 * 1024 * 1024 =>
                            {
                                limit /= 2;
                                continue;
                            }
                            result => result?,
                        };
                        let page = data["data"]
                            .as_array()
                            .filter(|arr| arr.len() <= limit)
                            .ok_or(INVALID)?;
                        for item in page {
                            let Some(id) = files::id(&item["id"]) else {
                                continue;
                            };
                            if !seen.insert(id.clone()) {
                                return Err(INVALID.into());
                            }
                            let parent = files::label(text(&item["name"]));
                            for value in item["files"].as_array().into_iter().flatten() {
                                let Some(file) = files::id(&value["id"]) else {
                                    continue;
                                };
                                let path = files::file_name(value, &parent);
                                let name =
                                    files::label(path.rsplit('/').next().unwrap_or_default());
                                if name.is_empty()
                                    || !self.safe_file(&name, &parent)
                                    || !["mimetype", "mime_type"]
                                        .into_iter()
                                        .any(|field| files::video(&name, text(&value[field])))
                                {
                                    continue;
                                }
                                if rows.len() >= 20000 {
                                    return Err(TOO_LARGE.into());
                                }
                                rows.push(CloudItem {
                                    provider: self.provider,
                                    name,
                                    folder: parent.clone(),
                                    size: unsigned(&value["size"]).unwrap_or_default(),
                                    scope: self.scope.clone(),
                                    link: Link::Torbox {
                                        kind,
                                        id: id.clone(),
                                        file,
                                    },
                                });
                            }
                        }
                        if page.len() < limit {
                            break;
                        }
                        offset += page.len();
                    }
                }
            }
            Provider::Premiumize => {
                let data = self.authorized("/api/item/listall", Body::Empty)?;
                for value in data["files"].as_array().ok_or(INVALID)? {
                    let path = text(&value["path"]).replace('\\', "/");
                    let (folder, base) = path
                        .trim_matches('/')
                        .rsplit_once('/')
                        .unwrap_or(("", path.trim_matches('/')));
                    let name = files::label(if text(&value["name"]).is_empty() {
                        base
                    } else {
                        text(&value["name"])
                    });
                    if name.is_empty()
                        || !self.safe_file(&name, folder)
                        || !files::video(&name, text(&value["mime_type"]))
                        || value["type"] == "folder"
                    {
                        continue;
                    }
                    let link = if let Some(id) = files::id(&value["id"]) {
                        Link::Premiumize { id }
                    } else if !text(&value["link"]).is_empty() && text(&value["link"]).len() <= 8192
                    {
                        Link::Signed(text(&value["link"]).into())
                    } else {
                        continue;
                    };
                    if rows.len() >= 20000 {
                        return Err(TOO_LARGE.into());
                    }
                    rows.push(CloudItem {
                        provider: self.provider,
                        name,
                        folder: files::label(folder),
                        size: unsigned(&value["size"]).unwrap_or_default(),
                        scope: self.scope.clone(),
                        link,
                    });
                }
            }
        }
        rows.sort_by_cached_key(|v| (v.folder.to_lowercase(), v.name.to_lowercase()));
        Ok(rows)
    }
}
