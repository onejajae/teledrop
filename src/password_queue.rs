use crate::HttpResult;
use axum::http::StatusCode;
use std::sync::Arc;
use tokio::sync::Semaphore;

const MAX_WAITING: usize = 2;

pub struct PasswordQueue {
    capacity: Arc<Semaphore>,
    worker: Arc<Semaphore>,
}

impl PasswordQueue {
    pub fn new() -> Self {
        Self {
            capacity: Arc::new(Semaphore::new(1 + MAX_WAITING)),
            worker: Arc::new(Semaphore::new(1)),
        }
    }

    pub async fn run<T: Send + 'static>(
        &self,
        job: impl FnOnce() -> T + Send + 'static,
    ) -> HttpResult<T> {
        // Bound admission before joining the FIFO wait for the single worker.
        let admission = self
            .capacity
            .clone()
            .try_acquire_owned()
            .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
        let worker = self
            .worker
            .clone()
            .acquire_owned()
            .await
            .map_err(anyhow::Error::from)?;
        Ok(tokio::task::spawn_blocking(move || {
            // A disconnected client cannot cancel an already running Argon2 job.
            let _permits = (admission, worker);
            job()
        })
        .await
        .map_err(anyhow::Error::from)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HttpError;
    use tokio::sync::oneshot;

    #[tokio::test]
    async fn each_queue_runs_one_job_and_accepts_two_waiters() {
        let login = PasswordQueue::new();
        let files = PasswordQueue::new();
        let (release, hold) = oneshot::channel();
        let (first, second, third, ()) = tokio::join!(
            biased;
            files.run(move || hold.blocking_recv().unwrap()),
            files.run(|| 2),
            files.run(|| 3),
            async {
                assert!(matches!(
                    files.run(|| panic!("overloaded job ran")).await,
                    Err(HttpError::Status(StatusCode::TOO_MANY_REQUESTS))
                ));
                assert!(login.run(|| ()).await.is_ok());
                release.send(1).unwrap();
            },
        );
        assert_eq!(
            (first.ok(), second.ok(), third.ok()),
            (Some(1), Some(2), Some(3))
        );
        assert!(files.run(|| ()).await.is_ok());
    }

    #[tokio::test]
    async fn cancellation_frees_a_waiter_but_keeps_the_running_job_counted() {
        let queue = Arc::new(PasswordQueue::new());
        let (started, ready) = oneshot::channel();
        let (release, hold) = oneshot::channel();
        let running = queue.clone();
        let request = tokio::spawn(async move {
            running
                .run(move || {
                    started.send(()).unwrap();
                    hold.blocking_recv().unwrap()
                })
                .await
        });
        ready.await.unwrap();
        request.abort();
        assert!(request.await.is_err());
        assert_eq!(queue.worker.available_permits(), 0);

        // Poll a waiting request once and drop it before it acquires the worker.
        tokio::select! {
            biased;
            _ = queue.run(|| panic!("cancelled job ran")) => panic!("worker still busy"),
            _ = std::future::ready(()) => {}
        }
        assert_eq!(queue.capacity.available_permits(), MAX_WAITING);
        release.send(()).unwrap();
        assert!(queue.run(|| ()).await.is_ok());
    }
}
