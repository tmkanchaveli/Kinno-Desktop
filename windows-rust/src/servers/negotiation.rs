//! A restart keeps the same viewer, server, item and edition. Only an explicit
//! direct-play failure or a valid server track selection can request one.
use super::{playback::NO_SOURCE, *};
use crate::tasks::check;
use sha2::{Digest, Sha256};

const MAX_RATE: u64 = 1_000_000_000;
const CHANGED: &str = "The selected edition changed. Refresh the list of sources.";
const TRACK: &str = "This server track is no longer available.";

#[derive(Clone, PartialEq)]
struct Viewer {
    slot: u8,
    owner: String,
    server: String,
    remote: String,
    revision: String,
    created: String,
    index: Option<u8>,
    account: Option<(String, String)>,
    allowed: Vec<[u8; 32]>,
}
impl Viewer {
    fn read(p: &Profile) -> Result<Self> {
        if p.needs_pin() {
            return Err(REMOVED.into());
        }
        Ok(Self {
            slot: p.slot,
            allowed: connected(p).map(Connection::binding).collect(),
            owner: p.identity.owner.clone(),
            server: p.identity.server.clone(),
            remote: p.identity.remote_id.clone(),
            revision: p.identity.revision.clone(),
            created: p.identity.created_at.clone(),
            index: p.identity.remote_index,
            account: p.account.as_ref().map(|a| (a.base.clone(), a.user.clone())),
        })
    }
}

#[derive(Clone, Default)]
pub struct Request {
    viewer: Option<Viewer>,
    access: relay::Access,
    restart: Option<Candidate>,
    audio: Option<i32>,
    subtitle: Option<i32>,
    clear_subtitle: bool,
}
impl Request {
    /// Shared with every restart of this attempt. An explicit user retry
    /// can discard it and construct a new request from the active profile.
    pub fn revoked(&self) -> bool {
        self.access.revoked()
    }
    /// Validate the current viewer before dispatch, even when a profile
    /// clone still keeps the old viewer lifetime alive.
    pub fn check_viewer(&self, p: &Profile) -> Result<()> {
        if !self.access.matches(p)
            || !Viewer::read(p).is_ok_and(|v| self.viewer.as_ref() == Some(&v))
        {
            self.access.revoke();
            return Err(REMOVED.into());
        }
        Ok(())
    }
    /// A user retry may start over with a new access flag. It cannot cross
    /// a profile reopen, credential rotation or library selection change.
    pub fn explicit_retry(&self, p: &Profile) -> Result<Self> {
        self.check_viewer(p)?;
        Self::for_profile(p)
    }
    pub fn for_profile(p: &Profile) -> Result<Self> {
        Ok(Self {
            viewer: Some(Viewer::read(p)?),
            access: relay::Access::for_profile(p),
            ..Default::default()
        })
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PlayMethod {
    DirectPlay,
    DirectStream,
    Transcode,
}
impl PlayMethod {
    pub fn label(self) -> &'static str {
        match self {
            Self::DirectPlay => "Direct play",
            Self::DirectStream => "Direct stream",
            Self::Transcode => "Transcode",
        }
    }
    fn wire(self) -> &'static str {
        match self {
            Self::DirectPlay => "DirectPlay",
            Self::DirectStream => "DirectStream",
            Self::Transcode => "Transcode",
        }
    }
}
#[derive(Clone, PartialEq)]
pub struct Track {
    pub index: i32,
    pub label: String,
    pub language: String,
    pub selected: bool,
}
#[derive(Clone)]
pub struct Playback {
    pub method: PlayMethod,
    pub audio: Vec<Track>,
    pub burn_in: Vec<Track>,
    pub reasons: Vec<String>,
    target: Candidate,
    viewer: Option<Viewer>,
    access: relay::Access,
}
impl Playback {
    /// A denied or retired session must not trigger automatic recovery.
    pub fn revoked(&self) -> bool {
        self.access.revoked()
    }
    pub fn check_profile(&self, p: &Profile) -> Result<()> {
        self.access.check()?;
        let current = Viewer::read(p)?;
        let c = self.target.item.active(p).ok_or(REMOVED)?;
        if !self.access.matches(p)
            || self.viewer.as_ref().is_some_and(|v| *v != current)
            || self.target.binding != c.candidate_binding(&self.target.item, &self.target.edition)
        {
            return Err(REMOVED.into());
        }
        c.authorize(&self.target.item)
    }
    fn restart(&self) -> Request {
        let selected = |tracks: &[Track]| tracks.iter().find(|t| t.selected).map(|t| t.index);
        Request {
            viewer: self.viewer.clone(),
            access: self.access.clone(),
            restart: Some(self.target.clone()),
            audio: selected(&self.audio),
            subtitle: selected(&self.burn_in),
            clear_subtitle: false,
        }
    }
    pub fn fallback(&self) -> Option<Request> {
        (self.method == PlayMethod::DirectPlay && self.access.check().is_ok())
            .then(|| self.restart())
    }
    pub fn switch_audio(&self, index: i32) -> Result<Request> {
        self.access.check()?;
        if self.method == PlayMethod::DirectPlay
            || self.audio.len() < 2
            || !self.audio.iter().any(|t| t.index == index)
        {
            return Err(TRACK.into());
        }
        Ok(Request {
            audio: Some(index),
            ..self.restart()
        })
    }
    pub fn switch_subtitle(&self, index: Option<i32>) -> Result<Request> {
        self.access.check()?;
        if self.method == PlayMethod::DirectPlay
            || self.burn_in.is_empty()
            || index.is_some_and(|i| !self.burn_in.iter().any(|t| t.index == i))
        {
            return Err(TRACK.into());
        }
        Ok(Request {
            subtitle: index,
            clear_subtitle: index.is_none(),
            ..self.restart()
        })
    }
}
impl Prepared {
    pub fn check_profile(&self, p: &Profile) -> Result<()> {
        self.info.check_profile(p)?;
        if find(p, &self.report.server.id) != Some(&self.report.server) {
            return Err(REMOVED.into());
        }
        Ok(())
    }
}
fn profile(direct: bool) -> V {
    let mut subtitles = Vec::new();
    for (format, method) in [
        ("srt", "External"),
        ("subrip", "External"),
        ("ass", "External"),
        ("ssa", "External"),
        ("vtt", "External"),
        ("webvtt", "External"),
        ("pgssub", "Encode"),
        ("dvdsub", "Encode"),
        ("dvbsub", "Encode"),
        ("mov_text", "Embed"),
    ] {
        subtitles.push(json!({"Format":format,"Method":"Embed"}));
        if method != "Embed" {
            subtitles.push(json!({"Format":format,"Method":method}));
        }
    }
    let modes = if direct {
        json!([{"Type":"Video"}])
    } else {
        json!([{"Type":"Video","Container":"mp4,m4v,mkv,webm,mov",
        "VideoCodec":"h264,hevc,vp8,vp9,av1","AudioCodec":"aac,mp3,ac3,eac3,flac,opus,vorbis"}])
    };
    json!({"Name":format!("Kinno {}", crate::SYSTEM_NAME),"MaxStreamingBitrate":MAX_RATE,"DirectPlayProfiles":modes,
        "TranscodingProfiles":[{"Type":"Video","Container":"ts","Protocol":"hls","AudioCodec":"aac,mp3,ac3",
            "VideoCodec":"hevc,h264","Context":"Streaming","MaxAudioChannels":"6","MinSegments":1,"BreakOnNonKeyFrames":false}],
        "SubtitleProfiles":subtitles})
}
fn index(v: &V) -> Option<i32> {
    i32::try_from(v.as_u64()?).ok()
}
fn parameter(url: &Url, key: &str) -> Option<String> {
    url.query_pairs()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.into_owned())
}
impl Connection {
    pub(super) fn binding(&self) -> [u8; 32] {
        let mut digest = Sha256::new();
        for field in [
            &self.id,
            &self.address,
            &self.provider_id,
            &self.remote_server_id,
            &self.remote_user_id,
            &self.credential_ref,
            &self.device,
            &self.token,
        ] {
            digest.update((field.len() as u64).to_le_bytes());
            digest.update(field.as_bytes());
        }
        for library in self.libraries.iter().filter(|l| l.selected) {
            digest.update((library.id.len() as u64).to_le_bytes());
            digest.update(library.id.as_bytes());
        }
        digest.finalize().into()
    }
    pub(super) fn candidate_binding(&self, item: &Item, edition: &str) -> [u8; 32] {
        let mut digest = Sha256::new();
        digest.update(self.binding());
        for field in [&*item.id, &*item.library, edition] {
            digest.update((field.len() as u64).to_le_bytes());
            digest.update(field.as_bytes());
        }
        digest.finalize().into()
    }
    pub(super) fn safe_label(&self, s: &str) -> bool {
        let lower = s.to_ascii_lowercase();
        !s.contains(&self.token)
            && ![
                "://",
                "api_key=",
                "token=",
                "bearer ",
                "apikey=",
                "authorization:",
            ]
            .iter()
            .any(|v| lower.contains(v))
            && !s.chars().any(|c| {
                c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
            })
    }
    pub(super) fn safe_id(&self, s: &str) -> bool {
        valid(s)
            && s.len() <= 256
            && self.safe_label(s)
            && !s.contains(['/', '\\', '?', '#', '|', '%'])
    }
    pub(super) fn authorize(&self, item: &Item) -> Result<()> {
        if item.connection != self.id || !self.enabled || !self.usable() {
            return Err(REMOVED.into());
        }
        if !self.safe_id(&item.id) {
            return Err(BAD.into());
        }
        if !self.libraries.iter().any(|l| {
            l.selected
                && (item.library.is_empty() || item.library == "resume" || item.library == l.id)
        }) {
            return Err(DENIED.into());
        }
        Ok(())
    }
    pub fn prepare(&self, agent: &ureq::Agent, target: &Candidate, start: f64) -> Result<Prepared> {
        self.prepare_with(
            agent,
            target,
            start,
            &Request::default(),
            &AtomicBool::new(true),
        )
    }
    pub fn prepare_with(
        &self,
        agent: &ureq::Agent,
        target: &Candidate,
        start: f64,
        request: &Request,
        alive: &AtomicBool,
    ) -> Result<Prepared> {
        check(alive)?;
        request.access.check()?;
        self.authorize(&target.item)?;
        if !self.safe_id(&target.edition)
            || target.binding != self.candidate_binding(&target.item, &target.edition)
            || request
                .viewer
                .as_ref()
                .is_some_and(|viewer| !viewer.allowed.contains(&self.binding()))
            || request
                .restart
                .as_ref()
                .is_some_and(|prior| prior != target)
        {
            return Err(CHANGED.into());
        }
        if !start.is_finite() {
            return Err(BAD.into());
        }
        let direct = request.restart.is_none();
        let item = &target.item.id;
        let edition = &target.edition;
        let mut url = self.url(&format!("/Items/{}/PlaybackInfo", segment(item)))?;
        url.query_pairs_mut()
            .append_pair("userId", &self.remote_user_id)
            .append_pair("mediaSourceId", edition)
            .append_pair("maxStreamingBitrate", &MAX_RATE.to_string())
            .append_pair("enableDirectPlay", if direct { "true" } else { "false" });
        let mut body = json!({"UserId":self.remote_user_id,"MediaSourceId":edition,"MaxStreamingBitrate":MAX_RATE,
            "StartTimeTicks":(start.max(0.)*10_000_000.).round() as u64,
            "EnableDirectPlay":direct,"EnableDirectStream":true,"EnableTranscoding":true,
            "AllowVideoStreamCopy":true,"AllowAudioStreamCopy":true,"AutoOpenLiveStream":false,"IsPlayback":true,
            "DeviceProfile":profile(direct)});
        for (attr, param, value) in [
            ("AudioStreamIndex", "audioStreamIndex", request.audio),
            (
                "SubtitleStreamIndex",
                "subtitleStreamIndex",
                request.subtitle,
            ),
        ] {
            if let Some(value) = value {
                url.query_pairs_mut().append_pair(param, &value.to_string());
                body[attr] = V::from(value);
            }
        }
        let data = self
            .request(agent, url, Method::Post(body))
            .inspect_err(|e| {
                if e == EXPIRED || e == DENIED {
                    request.access.revoke();
                }
            })?;
        request.access.check()?;
        check(alive)?;
        match data.get("ErrorCode") {
            None | Some(V::Null) => {}
            Some(V::String(code)) if code.is_empty() => {}
            Some(V::String(code)) if code.eq_ignore_ascii_case("NotAllowed") => {
                // Both providers can return a successful HTTP status with a
                // denied PlaybackInfo response. Retire the whole attempt,
                // including any pending fallback or old reader.
                request.access.revoke();
                return Err(DENIED.into());
            }
            _ => return Err(NO_SOURCE.into()),
        }
        let mut found = array(&data, "MediaSources")
            .iter()
            .filter(|s| text(s, "Id") == edition && s["IsPlaceholder"] != true);
        let source = found.next().ok_or(CHANGED)?;
        if found.next().is_some() {
            return Err(CHANGED.into());
        }
        let session = required(&data, "PlaySessionId")?;
        if !self.safe_id(&session) {
            return Err(BAD.into());
        }
        let scope = relay::Scope::new(self, item, edition, &session);
        let (url, method) = if direct && source["SupportsDirectPlay"] == true {
            let mut u = self.url(&format!("/Videos/{}/stream", segment(item)))?;
            u.query_pairs_mut()
                .append_pair("static", "true")
                .append_pair("mediaSourceId", edition)
                .append_pair("playSessionId", &session)
                .append_pair("deviceId", &self.device);
            if let Some(tag) = source["ETag"].as_str().filter(|s| self.safe_id(s)) {
                u.query_pairs_mut().append_pair("tag", tag);
            }
            (scope.resolve(u.as_str(), None)?, PlayMethod::DirectPlay)
        } else {
            let raw = text(source, "TranscodingUrl");
            if raw.is_empty() {
                return Err(NO_SOURCE.into());
            }
            let method = if source["SupportsDirectStream"] == true {
                PlayMethod::DirectStream
            } else {
                PlayMethod::Transcode
            };
            let transport = scope.resolve(raw, None)?;
            if transport
                .path()
                .to_ascii_lowercase()
                .contains("/subtitles/")
            {
                return Err(NO_SOURCE.into());
            }
            (transport, method)
        };
        let audio = parameter(&url, "AudioStreamIndex")
            .map(|n| n.parse::<i32>().map_err(|_| TRACK))
            .transpose()?
            .or(request.audio)
            .or_else(|| index(&source["DefaultAudioStreamIndex"]));
        let subtitle = parameter(&url, "SubtitleStreamIndex")
            .map(|n| n.parse::<i32>().map_err(|_| TRACK))
            .transpose()?
            .filter(|n| *n >= 0);
        if request.clear_subtitle && subtitle.is_some() {
            return Err(TRACK.into());
        }
        let mut info = Playback {
            method,
            audio: vec![],
            burn_in: vec![],
            reasons: vec![],
            target: target.clone(),
            viewer: request.viewer.clone(),
            access: request.access.clone(),
        };
        if method != PlayMethod::DirectPlay {
            info.reasons = parameter(&url, "TranscodeReasons")
                .unwrap_or_default()
                .split(',')
                .map(str::trim)
                .filter(|s| {
                    !s.is_empty()
                        && s.len() <= 80
                        && self.safe_label(s)
                        && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b' ')
                })
                .take(12)
                .map(str::to_owned)
                .collect();
        }
        let mut subtitles = Vec::new();
        let mut subtitle_labels = Vec::new();
        for track in array(source, "MediaStreams").iter().take(128) {
            let is_text = text(track, "Type").eq_ignore_ascii_case("Subtitle");
            let delivery = text(track, "DeliveryMethod");
            if is_text && delivery.eq_ignore_ascii_case("External") {
                if let Ok(u) = scope.resolve(text(track, "DeliveryUrl"), None)
                    && let Some((_, tail)) = u.path().to_ascii_lowercase().split_once("/subtitles/")
                    && (track["Index"].is_null()
                        || index(&track["Index"]).is_some_and(|i| {
                            tail.split('/').next().and_then(|s| s.parse::<i32>().ok()) == Some(i)
                        }))
                    && !subtitles.contains(&u)
                {
                    let language = name(track, "Language");
                    let language = if (2..=3).contains(&language.len())
                        && language.bytes().all(|ch| ch.is_ascii_alphabetic())
                    {
                        language
                    } else {
                        String::new()
                    };
                    let label = name(track, "DisplayTitle");
                    let label = if !label.is_empty() && self.safe_label(&label) {
                        label
                    } else {
                        format!("Server captions {}", subtitles.len() + 1)
                    };
                    subtitle_labels.push((label, language));
                    subtitles.push(u)
                }
                continue;
            }
            if method == PlayMethod::DirectPlay {
                continue;
            }
            let Some(index) = index(&track["Index"]) else {
                continue;
            };
            let (out, selected) = if is_text && delivery.eq_ignore_ascii_case("Encode") {
                (&mut info.burn_in, subtitle)
            } else if text(track, "Type").eq_ignore_ascii_case("Audio") {
                (&mut info.audio, audio)
            } else {
                continue;
            };
            if out.iter().any(|t| t.index == index) {
                return Err(BAD.into());
            }
            let language = name(track, "Language");
            let language = if self.safe_label(&language) {
                language
            } else {
                String::new()
            };
            let label = name(track, "DisplayTitle");
            let label = if !label.is_empty() && self.safe_label(&label) {
                label
            } else if !language.is_empty() {
                language.clone()
            } else {
                index.to_string()
            };
            out.push(Track {
                index,
                label,
                language,
                selected: selected == Some(index),
            });
        }
        if request
            .audio
            .is_some_and(|i| !info.audio.iter().any(|t| t.index == i && t.selected))
            || request
                .subtitle
                .is_some_and(|i| !info.burn_in.iter().any(|t| t.index == i && t.selected))
        {
            return Err(TRACK.into());
        }
        check(alive)?;
        request.access.check()?;
        let (reader, uri, subtitles) =
            relay::Reader::open(scope, url, subtitles, request.access.clone())?;
        check(alive)?;
        Ok(Prepared {
            uri,
            subtitles,
            subtitle_labels,
            info,
            report: Report {
                server: self.clone(),
                item: item.clone(),
                edition: edition.clone(),
                session,
                method: method.wire(),
                relay: Some(std::sync::Arc::new(reader)),
                access: request.access.clone(),
            },
        })
    }
}
