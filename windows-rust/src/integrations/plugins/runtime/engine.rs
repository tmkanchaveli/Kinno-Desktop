//! Each worker owns a new JS heap. Only the capability closure below crosses
//! into the host. Neither exceptions nor console arguments leave the heap.
use super::*;
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD},
};
use rquickjs::{Context, Function, Promise, Runtime, promise::PromiseHookType};
use std::{
    cell::Cell,
    rc::Rc,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
#[cfg(test)]
mod tests;
mod transport;
pub(super) use transport::media;

const BUSY: &str = "Other plugins are still working. Try again.";
const EXPIRED: &str = "The plugin took too long. Try again.";
const FAILED: &str = "The plugin could not complete this request.";
const UNSUPPORTED: &str = "The plugin requested an unavailable feature.";
const CONCURRENCY: usize = 4;
const MAX_JOBS: usize = 4096;
const MAX_HOST_CALLS: usize = 256;
const MAX_RESULT: usize = 1024 * 1024;
const POLL: Duration = Duration::from_millis(5);
const MEMORY: usize = 16 * 1024 * 1024;
static RUNNING: AtomicUsize = AtomicUsize::new(0);

struct Permit;
impl Permit {
    fn acquire(alive: &AtomicBool) -> Result<Self> {
        let until = Instant::now() + Duration::from_secs(2);
        loop {
            tasks::check(alive)?;
            if RUNNING
                .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                    (n < CONCURRENCY).then_some(n + 1)
                })
                .is_ok()
            {
                return Ok(Self);
            }
            if Instant::now() >= until {
                return Err(BUSY.into());
            }
            thread::sleep(POLL)
        }
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        RUNNING.fetch_sub(1, Ordering::Release);
    }
}

#[derive(Clone)]
struct Limits {
    deadline: Instant,
    alive: Arc<AtomicBool>,
    jobs: Rc<Cell<usize>>,
    calls: Rc<Cell<usize>>,
    blocked: Rc<Cell<bool>>,
}
impl Limits {
    fn stopped(&self) -> bool {
        !self.alive.load(Ordering::Acquire)
            || Instant::now() >= self.deadline
            || self.jobs.get() > MAX_JOBS
            || self.calls.get() > MAX_HOST_CALLS
    }
    fn validate(&self) -> Result<()> {
        tasks::check(&self.alive)?;
        if Instant::now() >= self.deadline {
            return Err(EXPIRED.into());
        }
        if self.stopped() {
            return Err(LIMIT.into());
        }
        if self.blocked.get() {
            return Err(UNSUPPORTED.into());
        }
        Ok(())
    }
}

impl Invocation {
    /// Run on the cancellable pool only. The owner verifies the active
    /// viewer immediately before submission and again when applying data.
    pub fn execute(&self, agent: &ureq::Agent, alive: &AtomicBool) -> Result<String> {
        let budget = if self.layout {
            Duration::from_millis(1500)
        } else {
            Duration::from_secs(6)
        };
        self.execute_for(agent, alive, budget)
    }
    fn execute_for(
        &self,
        agent: &ureq::Agent,
        alive: &AtomicBool,
        budget: Duration,
    ) -> Result<String> {
        let _slot = Permit::acquire(alive)?;
        if self.code.len() > MAX_CODE
            || self.code.is_empty()
            || self.scraper_id != self.original_id
            || self.network != self.original_network
            || digest(self.code.as_bytes()) != self.original_digest
            || self.input_digest != input_digest(&self.args, &self.settings, &self.language)
            || self.layout && (self.network || self.settings != json!({}) || self.args != json!({}))
        {
            return Err(STALE.into());
        }
        let deadline = Instant::now() + budget;
        // The interrupt handler must be 'static. Bridge the borrowed pool
        // cancellation flag without raw pointers or an unjoined watchdog.
        let active = Arc::new(AtomicBool::new(true));
        let worker_signal = active.clone();
        let result = thread::scope(|scope| {
            let (done, finish) = mpsc::sync_channel::<()>(1);
            let observer = thread::Builder::new()
                .name("plugin-cancel".into())
                .stack_size(128 * 1024)
                .spawn_scoped(scope, move || {
                    while alive.load(Ordering::Acquire) {
                        if !matches!(
                            finish.recv_timeout(POLL),
                            Err(mpsc::RecvTimeoutError::Timeout)
                        ) {
                            return;
                        }
                    }
                    worker_signal.store(false, Ordering::Release);
                })
                .map_err(|_| BUSY)?;
            let limits = Limits {
                deadline,
                alive: active,
                jobs: Rc::default(),
                calls: Rc::default(),
                blocked: Rc::default(),
            };
            let result = run(self, agent, limits);
            drop(done);
            observer.join().map_err(|_| FAILED)?;
            result
        });
        tasks::check(alive)?;
        result
    }
}

fn run(inv: &Invocation, agent: &ureq::Agent, limits: Limits) -> Result<String> {
    let runtime = Runtime::new().map_err(|_| FAILED)?;
    runtime.set_memory_limit(MEMORY);
    runtime.set_max_stack_size(256 * 1024);
    runtime.set_gc_threshold(MEMORY / 3);
    let interrupt = limits.clone();
    runtime.set_interrupt_handler(Some(Box::new(move || interrupt.stopped())));
    let jobs = limits.jobs.clone();
    runtime.set_promise_hook(Some(Box::new(move |_, kind, _, _| {
        if matches!(kind, PromiseHookType::Before | PromiseHookType::Init) {
            jobs.set(jobs.get().saturating_add(1))
        }
    })));
    let context = Context::full(&runtime).map_err(|_| FAILED)?;
    let max = if inv.layout { MAX_SETTINGS } else { MAX_RESULT };
    let network = transport::Network::new(inv, agent);
    let host = limits.clone();
    let value = context.with(|ctx| -> rquickjs::Result<String> {
        let setup: Function = ctx.eval(include_str!("engine/bootstrap.js"))?;
        let bridge = Function::new(
            ctx.clone(),
            move |op: String, input: String| -> Option<String> {
                host.calls.set(host.calls.get().saturating_add(1));
                if host.stopped() {
                    return None;
                }
                match op.as_str() {
                    "fetch" => match &network {
                        Some(net) => net.read(&host, &input),
                        None => {
                            host.blocked.set(true);
                            None
                        }
                    },
                    "sleep" => {
                        let delay = input.parse::<u64>().ok()?;
                        if delay > 1000 {
                            return None;
                        }
                        let end = Instant::now() + Duration::from_millis(delay);
                        while let Some(remaining) = end.checked_duration_since(Instant::now()) {
                            if host.stopped() {
                                return None;
                            }
                            thread::sleep(remaining.min(POLL))
                        }
                        Some(String::new())
                    }
                    "url" if input.len() <= 16384 => url_data(&input),
                    "btoa" if input.len() <= 128 * 1024 => {
                        let bytes = input
                            .chars()
                            .map(|c| u8::try_from(c as u32).ok())
                            .collect::<Option<Vec<u8>>>()?;
                        Some(STANDARD.encode(bytes))
                    }
                    "atob" if input.len() <= 128 * 1024 => {
                        let raw = input.split_ascii_whitespace().collect::<String>();
                        let bytes = STANDARD
                            .decode(&raw)
                            .or_else(|_| STANDARD_NO_PAD.decode(raw))
                            .ok()?;
                        Some(bytes.into_iter().map(char::from).collect())
                    }
                    _ => None,
                }
            },
        )?;
        let entry: Function = setup.call((
            bridge,
            inv.scraper_id.as_str(),
            inv.args.to_string(),
            inv.settings.to_string(),
            inv.layout,
            max as u32,
        ))?;
        // Compile the reviewed body independently of all arguments and
        // credentials. It cannot close over the native bridge or host data.
        let body: Function = ctx.eval(format!("(function(){{\n{}\n}})", inv.code))?;
        let output: Promise = entry.call((body,))?;
        output.finish::<String>()
    });
    limits.validate()?;
    let raw = value.map_err(|_| FAILED)?;
    if raw.len() > max {
        return Err(LIMIT.into());
    }
    if inv.layout {
        form::parse(&raw)?;
    } else {
        let rows: Vec<Value> = serde_json::from_str(&raw).map_err(|_| BAD_RESULT)?;
        if rows.len() > 300 {
            return Err(LIMIT.into());
        }
    }
    Ok(raw)
}

fn url_data(input: &str) -> Option<String> {
    let (raw, base): (String, Option<String>) = serde_json::from_str(input).ok()?;
    let url = match base {
        Some(base) => Url::parse(&base).ok()?.join(&raw).ok()?,
        None => Url::parse(&raw).ok()?,
    };
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    Some(
        json!({
            "origin":url.origin().ascii_serialization(),"protocol":format!("{}:",url.scheme()),
            "hostname":url.host_str()?,"port":url.port().map(|v| v.to_string()).unwrap_or_default(),
            "pathname":url.path(),"query":url.query().unwrap_or_default(),
            "hash":url.fragment().map(|s|format!("#{s}")).unwrap_or_default()
        })
        .to_string(),
    )
}
