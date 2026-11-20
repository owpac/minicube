//! Worker thread that runs the tests one at a time.
//!
//! The HTTP handlers run in the task of the HTTP server, which has a
//! small stack. A test runs in this thread, which has a large stack and
//! owns the display. The handler waits for the result.

use std::sync::mpsc::{self, RecvTimeoutError, SyncSender, TrySendError};
use std::thread;
use std::time::Duration;

use anyhow::{Result, anyhow};
use log::error;

use crate::panel::Screen;

/// Stack of the worker thread. The decoders and the ROM JPEG decoder
/// use the stack of their caller.
const STACK_SIZE: usize = 32 * 1024;
/// Time limit of the handler. The test continues after this time, but
/// the handler answers 504.
const JOB_TIMEOUT: Duration = Duration::from_secs(240);
/// Pause between 2 measures, out of the measured time. The idle task
/// can then reset the task watchdog.
const IDLE_PAUSE: Duration = Duration::from_millis(2);

/// The resources of the tests.
pub struct Bench {
    /// The display, or the error of its start.
    pub screen: Result<Screen, String>,
}

impl Bench {
    pub fn screen(&mut self) -> Result<&mut Screen> {
        self.screen
            .as_mut()
            .map_err(|error| anyhow!("the display did not start: {error}"))
    }
}

pub type Job = Box<dyn FnOnce(&mut Bench) -> Result<String> + Send>;

#[derive(Clone)]
pub struct Worker {
    jobs: SyncSender<(Job, mpsc::Sender<Result<String>>)>,
}

/// Why the worker did not give a result.
pub enum Refusal {
    Busy,
    Timeout,
}

impl Worker {
    pub fn start(mut bench: Bench) -> Result<Self> {
        // A channel without capacity: a job goes to the worker only if
        // the worker waits for a job.
        let (jobs, receiver) = mpsc::sync_channel::<(Job, mpsc::Sender<Result<String>>)>(0);
        thread::Builder::new()
            .name("bench".to_owned())
            .stack_size(STACK_SIZE)
            .spawn(move || {
                for (job, reply) in receiver {
                    let result = job(&mut bench);
                    if let Err(error) = &result {
                        error!("Test: {error:#}");
                    }
                    // The handler can stop to wait after its timeout.
                    let _ = reply.send(result);
                }
            })?;
        Ok(Self { jobs })
    }

    /// Runs a test in the worker thread, and waits for its result.
    pub fn run(&self, job: Job) -> Result<Result<String>, Refusal> {
        let (reply, result) = mpsc::channel();
        match self.jobs.try_send((job, reply)) {
            Ok(()) => {}
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => {
                return Err(Refusal::Busy);
            }
        }
        match result.recv_timeout(JOB_TIMEOUT) {
            Ok(result) => Ok(result),
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                Err(Refusal::Timeout)
            }
        }
    }
}

/// Lets the idle tasks run between 2 measures.
pub fn let_idle_tasks_run() {
    thread::sleep(IDLE_PAUSE);
}
