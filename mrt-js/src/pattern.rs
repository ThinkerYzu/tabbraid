//! What mrt-dom's validity.rs asks of a value (`VALUE_CHECKS`): whether it is a URL, a domain in ASCII,
//! and whether it matches a `pattern` attribute, which is a JavaScript regular expression.
//!
//! The style threads ask too, and a page's own JavaScript context runs only on the page's thread, where a
//! collection must not start in the middle of a DOM call. So the expressions run on a thread of their own
//! with a small context, one for the process. It starts with the first pattern and ends when no pattern
//! was asked for in a while, which gives its memory back. Answers are kept, so that a restyle does not run
//! the expressions again.

use std::collections::HashMap;
use std::ffi::c_void;
use std::hash::{BuildHasher, RandomState};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

unsafe extern "C" {
    fn mrt_regexp_context_new() -> *mut c_void;
    fn mrt_regexp_context_free(context: *mut c_void);
    fn mrt_regexp_matches(context: *mut c_void, pattern: *const u16, pattern_len: usize, value: *const u16, value_len: usize) -> i32;
    fn mrt_regexp_interrupt(context: *mut c_void);
}

/// How long the thread waits for the next pattern before it ends.
const IDLE: Duration = Duration::from_secs(5);
/// How long an expression may run: some take exponential time. Firefox has no limit. An MCP tool's script
/// may run for 1 s, and must not end for one expression.
const LONGEST_RUN: Duration = Duration::from_millis(500);
/// How many answers are kept.
const MAX_ANSWERS: usize = 4096;

/// The thread's JavaScript context, for `mrt_regexp_interrupt`, the one call that any thread can make.
struct Context(*mut c_void);
unsafe impl Send for Context {}

struct Matcher {
    questions: Sender<(Vec<u16>, Vec<u16>)>,
    /// 1 for a match, 0 for none, -1 for no answer.
    answers: Receiver<i32>,
    context: Context,
    thread: JoinHandle<()>,
}

static MATCHER: Mutex<Option<Matcher>> = Mutex::new(None);
/// The answers by a hash of the pattern and the value, which can be a password.
static ANSWERS: LazyLock<Mutex<HashMap<(u64, u64), Option<bool>>>> = LazyLock::new(Mutex::default);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Matcher {
    /// None when the thread or its context cannot be made.
    fn start() -> Option<Matcher> {
        let (questions, to_answer) = channel::<(Vec<u16>, Vec<u16>)>();
        let (answer, answers) = channel();
        let (ready, started) = channel();
        let run = move || {
            let context = unsafe { mrt_regexp_context_new() };
            let _ = ready.send(Context(context));
            if context.is_null() {
                return;
            }
            while let Ok((pattern, value)) = to_answer.recv_timeout(IDLE) {
                let matches = unsafe { mrt_regexp_matches(context, pattern.as_ptr(), pattern.len(), value.as_ptr(), value.len()) };
                if answer.send(matches).is_err() {
                    break;
                }
            }
            // (nobody interrupts the context once the questions' end is gone)
            drop(to_answer);
            unsafe { mrt_regexp_context_free(context) }
        };
        let thread = std::thread::Builder::new().name("mrt-pattern".into()).stack_size(2 << 20).spawn(run).ok()?;
        let context = started.recv().ok().filter(|context| !context.0.is_null())?;
        Some(Matcher { questions, answers, context, thread })
    }

    /// Err when the thread has ended.
    fn ask(&self, pattern: &[u16], value: &[u16]) -> Result<Option<bool>, ()> {
        self.questions.send((pattern.to_vec(), value.to_vec())).map_err(drop)?;
        let answer = match self.answers.recv_timeout(LONGEST_RUN) {
            Err(RecvTimeoutError::Timeout) => {
                // (the thread is at the expression, so its context is there)
                unsafe { mrt_regexp_interrupt(self.context.0) };
                self.answers.recv().map_err(drop)?
            }
            answer => answer.map_err(drop)?,
        };
        Ok(match answer {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        })
    }
}

/// Whether all of `value` matches the `pattern` attribute (`ValueChecks::matches_pattern`).
fn matches_pattern(pattern: &str, value: &str) -> Option<bool> {
    static HASHERS: LazyLock<(RandomState, RandomState)> = LazyLock::new(Default::default);
    let key = (HASHERS.0.hash_one((pattern, value)), HASHERS.1.hash_one((pattern, value)));
    if let Some(&answer) = lock(&ANSWERS).get(&key) {
        return answer;
    }
    let (pattern, value): (Vec<u16>, Vec<u16>) = (pattern.encode_utf16().collect(), value.encode_utf16().collect());
    let mut matcher = lock(&MATCHER);
    // (twice: the thread can end between two questions)
    let mut answer = None;
    for _ in 0..2 {
        if matcher.is_none() {
            *matcher = Matcher::start();
        }
        match matcher.as_ref()?.ask(&pattern, &value) {
            Ok(got) => {
                answer = got;
                break;
            }
            Err(()) => end(matcher.take()),
        }
    }
    drop(matcher);
    let mut answers = lock(&ANSWERS);
    if answers.len() >= MAX_ANSWERS {
        answers.clear();
    }
    answers.insert(key, answer);
    answer
}

/// Ends a matcher's thread and waits for it.
fn end(matcher: Option<Matcher>) {
    if let Some(Matcher { questions, thread, .. }) = matcher {
        drop(questions);
        let _ = thread.join();
    }
}

/// Ends the thread, before the engine is shut down.
pub(crate) fn stop() {
    end(lock(&MATCHER).take());
}

/// A domain in ASCII (NS_DomainToASCII).
fn domain_to_ascii(domain: &str) -> Option<String> {
    use idna::uts46::{AsciiDenyList, DnsLength, Hyphens, Uts46};
    Uts46::new().to_ascii(domain.as_bytes(), AsciiDenyList::URL, Hyphens::Allow, DnsLength::Ignore).ok().map(String::from)
}

/// Gives mrt-dom these checks.
pub(crate) fn install() {
    mrt_style::mrt_dom::VALUE_CHECKS.get_or_init(|| mrt_style::mrt_dom::ValueChecks { is_url: crate::url::is_url, domain_to_ascii, matches_pattern });
}
