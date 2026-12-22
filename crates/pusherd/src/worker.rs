//! Takes queued jobs one at a time (renders are memory heavy) and records the outcome.

use crate::store::Store;
use pusher_core::render::Renderer;
use std::sync::Mutex;

fn lock(store: &Mutex<Store>) -> std::sync::MutexGuard<'_, Store> {
    store.lock().unwrap_or_else(|e| e.into_inner())
}

/// Runs the oldest queued job, if any. Returns its id. A render failure is
/// recorded on the job and is not an error of the loop.
pub fn run_next(store: &Mutex<Store>, renderer: &dyn Renderer) -> rusqlite::Result<Option<i64>> {
    let mut db = lock(store);
    let Some((id, job)) = db.claim_next()? else { return Ok(None) };
    let token = crate::agent::render_token(std::ptr::from_ref(store) as usize, id);
    drop(db);
    let result = crate::stop::scope(token.clone(), || renderer.render(&job));
    let db = lock(store);
    if token.is_some_and(|t| t.stopped()) { return Ok(Some(id)); }
    match result {
        Ok(_) => db.mark_ready(id)?,
        Err(e) => db.mark_failed(id, &e.to_string())?,
    }
    Ok(Some(id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pusher_core::{JobState, render::*};
    use std::path::PathBuf;

    struct Fake(Result<(), String>);
    impl Renderer for Fake {
        fn render(&self, job: &RenderJob) -> Result<RenderOutput, RenderError> {
            match &self.0 {
                Ok(()) => Ok(RenderOutput { path: job.output.clone(), width: job.width, height: job.height, duration_secs: 1.0 }),
                Err(e) => Err(RenderError::Verification(e.clone())),
            }
        }
    }

    fn job(n: &str) -> RenderJob {
        RenderJob { project_dir: PathBuf::from(n), output: PathBuf::from(format!("{n}.mp4")), quality: Quality::Draft, width: 1080, height: 1920 }
    }

    #[test]
    fn successful_render_marks_ready() {
        let s = Mutex::new(Store::open_in_memory().unwrap());
        let id = s.lock().unwrap().enqueue(&job("a")).unwrap();
        assert_eq!(run_next(&s, &Fake(Ok(()))).unwrap(), Some(id));
        assert_eq!(s.lock().unwrap().state(id).unwrap().unwrap().0, JobState::Ready);
    }

    #[test]
    fn failed_render_marks_failed_with_the_reason_and_next_job_still_runs() {
        let s = Mutex::new(Store::open_in_memory().unwrap());
        let a = s.lock().unwrap().enqueue(&job("a")).unwrap();
        let b = s.lock().unwrap().enqueue(&job("b")).unwrap();
        assert_eq!(run_next(&s, &Fake(Err("bad size".into()))).unwrap(), Some(a));
        let (st, err) = s.lock().unwrap().state(a).unwrap().unwrap();
        assert_eq!(st, JobState::Failed);
        assert!(err.unwrap().contains("bad size"));
        assert_eq!(run_next(&s, &Fake(Ok(()))).unwrap(), Some(b));
        assert_eq!(s.lock().unwrap().state(b).unwrap().unwrap().0, JobState::Ready);
    }

    #[test]
    fn empty_queue_returns_none() {
        let s = Mutex::new(Store::open_in_memory().unwrap());
        assert_eq!(run_next(&s, &Fake(Ok(()))).unwrap(), None);
    }
}
