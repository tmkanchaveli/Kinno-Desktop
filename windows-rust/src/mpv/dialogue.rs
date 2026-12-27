//! Observe media timestamps on the selected audio track of this session only.
//! silencedetect passes samples through unchanged. No recording or second read.
use super::{Action, Core, Cue, Session, Snapshot};
use std::{
    sync::{Arc, Weak, mpsc},
    time::{Duration, Instant},
};

const FILTER: &str = "@kinno-dialogue:lavfi=[silencedetect=n=-33dB:d=0.30]";
const STOPPED: &str = "Comparison stopped. Timing unchanged.";
type Reply = Result<Vec<Cue>, &'static str>;

pub struct Probe {
    _life: Arc<()>,
    rx: mpsc::Receiver<Reply>,
}
impl Probe {
    pub fn take(&self) -> Option<Reply> {
        match self.rx.try_recv() {
            Ok(reply) => Some(reply),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(STOPPED)),
        }
    }
}
#[derive(Debug)]
pub(super) struct Request {
    life: Weak<()>,
    tx: mpsc::Sender<Reply>,
    audio: i64,
    target: usize,
}
impl Request {
    fn new(audio: i64, flexible: bool) -> (Self, Probe) {
        let life = Arc::new(());
        let (tx, rx) = mpsc::channel();
        (
            Self {
                life: Arc::downgrade(&life),
                tx,
                audio,
                target: if flexible { 10 } else { 15 },
            },
            Probe { _life: life, rx },
        )
    }
}
impl Session {
    pub fn dialogue(&self, audio: i64, flexible: bool) -> Probe {
        let (request, probe) = Request::new(audio, flexible);
        let _ = self.tx.send(Action::Dialogue(request));
        probe
    }
}

struct Sample {
    request: Request,
    since: Instant,
    origin: f64,
    voice: Vec<Cue>,
}
#[derive(Default)]
pub(super) struct Monitor(Option<Sample>);
impl Monitor {
    pub(super) fn start(&mut self, core: &Core, request: Request) -> Result<(), String> {
        self.cancel(core);
        if request.life.strong_count() == 0 {
            return Ok(());
        }
        let origin = super::number(core, "time-pos");
        if core.get("aid").and_then(|id| id.parse().ok()) != Some(request.audio)
            || core.command(&["af", "add", FILTER]).is_err()
        {
            let _ = request
                .tx
                .send(Err("Dialogue unavailable. Try matching a line."));
        } else {
            self.0 = Some(Sample {
                request,
                since: Instant::now(),
                origin,
                voice: vec![],
            });
        }
        Ok(())
    }
    pub(super) fn cancel(&mut self, core: &Core) {
        if let Some(sample) = self.0.take() {
            let _ = core.command(&["af", "remove", "@kinno-dialogue"]);
            let _ = sample.request.tx.send(Err(STOPPED));
        }
    }
    pub(super) fn poll(&mut self, core: &Core, snap: &Snapshot) -> bool {
        let Some(sample) = self.0.as_mut() else {
            return false;
        };
        if sample.request.life.strong_count() == 0
            || snap.audio != Some(sample.request.audio)
            || snap.seeking
            || snap.error.is_some()
            || snap.eof
            || sample.since.elapsed() > Duration::from_secs(120)
        {
            self.cancel(core);
            return true;
        }
        // libmpv keeps the latest value of each metadata key. Only consume
        // complete, non-overlapping phrases bracketed by two quiet periods.
        let ms = |key: &str| {
            let t = core.get(key)?.parse::<f64>().ok()?;
            (t.is_finite() && (sample.origin - 0.5..=snap.position + 5.).contains(&t))
                .then(|| (1000. * t).round() as i64)
        };
        if let (Some(start), Some(end)) = (
            ms("af-metadata/kinno-dialogue/lavfi.silence_end"),
            ms("af-metadata/kinno-dialogue/lavfi.silence_start"),
        ) && (250..=12_000).contains(&(end - start))
            && sample.voice.last().is_none_or(|last| last.end < start)
        {
            sample.voice.push(Cue { start, end });
        }
        let enough = sample.voice.len() >= sample.request.target
            && sample.voice.last().unwrap().end - sample.voice[0].start >= 15_000;
        if enough
            || snap.position - sample.origin >= 75.
            || snap.duration.is_some_and(|t| t - snap.position < 0.75)
        {
            let sample = self.0.take().unwrap();
            let result = core
                .command(&["af", "remove", "@kinno-dialogue"])
                .map(|_| sample.voice)
                .map_err(|_| STOPPED);
            let _ = sample.request.tx.send(result);
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use crate::{mpv::*, subtitles};
    use std::path::PathBuf;

    #[test]
    #[ignore = "generated speech fixtures and the pinned library required"]
    fn headless_dialogue() {
        let dir = PathBuf::from(std::env::var_os("KINNO_DIALOGUE_TEST_DIR").unwrap());
        let dll = PathBuf::from(std::env::var_os("KINNO_TEST_MPV").unwrap());
        let api = Api::load(&dll).unwrap();
        let text = subtitles::decode_file(&dir.join("early.srt")).unwrap();
        let lines = subtitles::cues(&text);
        for clip in ["quiet.mkv", "sample.mkv"] {
            let options = Options {
                muted: true,
                speed: 1.,
                decoder: Decoder::Software,
                ..Default::default()
            };
            let mut args = options.arguments().unwrap();
            args.extend([("vo", "null".into()), ("ao", "null".into())]);
            let core = Core::init(api.clone(), &args, None).unwrap();
            let (tx, rx) = mpsc::channel();
            let state = Arc::new(Mutex::new(Snapshot::default()));
            let flags = Arc::new(Flags::default());
            let source = dir.join(clip).to_str().unwrap().to_owned();
            let (play, mirror, stop) = (core.clone(), state.clone(), flags.clone());
            let worker = thread::spawn(move || {
                drive(
                    play,
                    source,
                    options,
                    rx,
                    mirror,
                    egui::Context::default(),
                    stop,
                )
            });
            let session = Session {
                generation: 0,
                tx,
                state,
                worker: Some(worker),
                flags,
                paints: Default::default(),
                updates: Default::default(),
                _local: Default::default(),
            };
            let started = Instant::now();
            let wait = |pass: &dyn Fn(&Snapshot) -> bool| loop {
                let snap = session.snapshot();
                assert!(
                    snap.error.is_none()
                        && !snap.eof
                        && started.elapsed() < Duration::from_secs(40),
                    "Unexpected stop {clip} at {:.3} s: {:?}",
                    snap.position,
                    snap.error
                );
                if pass(&snap) {
                    break snap;
                }
                thread::sleep(Duration::from_millis(20))
            };
            let before = wait(&|s| s.playing && !s.seeking && s.audio.is_some());
            assert!(
                before.muted
                    && before.speed == 1.
                    && before.text_subs.is_empty()
                    && before.ao == "null"
            );
            let audio = before.audio.unwrap();
            session.add_caption_text(text.clone(), "Early".into(), "en".into());
            let initial = wait(&|s| s.caption_changes == 1 && s.provider_sub.is_some());
            let filtered = || {
                core.get("af")
                    .unwrap_or_default()
                    .contains("kinno-dialogue")
            };
            if clip == "sample.mkv" {
                let cancelled = session.dialogue(audio, true);
                wait(&|_| filtered());
                drop(cancelled);
                let stopped = wait(&|_| !filtered());
                assert_eq!(stopped.caption_changes, 1);
                println!(
                    "cancel at {:.3} s: filter removed, no caption change",
                    stopped.position
                );
            }
            let probe = session.dialogue(audio, true);
            let mut acquired = None;
            while acquired.is_none() {
                wait(&|_| true);
                acquired = probe.take();
                thread::sleep(Duration::from_millis(20));
            }
            let voice = acquired.unwrap().unwrap();
            assert!(!filtered());
            let result = subtitles::align_dialogue(&lines, &voice, true);
            let snap = session.snapshot();
            println!(
                "{clip}: {} phrases at {:.3} s, muted, audio={}, speed={}, filter removed",
                voice.len(),
                snap.position,
                snap.ao,
                snap.speed
            );
            if clip == "quiet.mkv" {
                assert!(result.is_none() && voice.is_empty());
                assert_eq!((snap.caption_changes, snap.sub), (1, initial.sub));
                println!("silence: no correction, original track retained");
            } else {
                let fit = result.expect("speech pattern");
                assert!((fit.offset_ms - 1250.).abs() <= 50.);
                println!(
                    "expected +1250 ms, fitted {:+.0} ms, {} matches",
                    fit.offset_ms, fit.matched
                );
                session.add_caption_aligned(
                    text.clone(),
                    "Adjusted".into(),
                    "en".into(),
                    fit.timeline,
                );
                let after = wait(&|s| {
                    s.caption_changes == 2 && s.cue_range.is_some_and(|c| c.start >= 26_000)
                });
                let start = after.cue_range.unwrap().start;
                println!(
                    "libmpv cue {} ms (original {} ms), position {:.3} s, video drops {}/{}",
                    start, lines[10].start, after.position, after.drops, after.decoder_drops
                );
                assert!(start.abs_diff(27_800) <= 50);
                assert!(
                    after.caption_error.is_none()
                        && after.sub == after.provider_sub
                        && after.sub != initial.sub
                );
            }
            drop(session);
            reap(true);
            assert_eq!(Arc::strong_count(&core), 1);
        }
    }
}
