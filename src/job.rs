use std::time::{Duration, Instant};

use generational_arena::Arena;

// Job is an equivalent beanstalkd job
pub struct Job {
    pub id: u64,
    pub pri: u32,
    pub deadline_at: Instant,
    pub delay: u32,
    pub ttr: Duration,
    pub body: bytes::Bytes,
    pub state: JobState,
}

pub enum JobState {
    Ready,
    Delayed,
    Reserved,
    Buried,
}

#[derive(Copy, Clone, Eq, PartialEq, Hash)]
pub(crate) struct JobId(pub generational_arena::Index);

// JobAlloc is the store that owns all jobs
pub(crate) struct JobAlloc {
    pub arena: generational_arena::Arena<Job>,
    pub next_id: u64,
}

impl JobAlloc {
    pub fn new() -> Self {
        JobAlloc {
            arena: Arena::new(),
            next_id: 0,
        }
    }
    pub fn insert(&mut self, mut job: Job) -> JobId {
        job.id = self.next_id;
        let idx = self.arena.insert(job);
        self.next_id += 1;
        JobId(idx)
    }

    pub fn get(&self, job_id: JobId) -> Option<&Job> {
        self.arena.get(job_id.0)
    }

    pub fn get_mut(&mut self, job_id: JobId) -> Option<&mut Job> {
        self.arena.get_mut(job_id.0)
    }

    pub fn remove(&mut self, job_id: JobId) -> Option<Job> {
        self.arena.remove(job_id.0)
    }
}

#[cfg(test)]
mod tests {
    use generational_arena::Arena;

    use super::*;
    #[test]
    fn arena_slots_should_be_reused() {
        let job = Job {
            id: 123,
            pri: 999,
            deadline_at: Instant::now() + Duration::from_secs(5),
            delay: 1,
            ttr: Duration::from_secs(1),
            body: bytes::Bytes::from_static(b"vanakam"),
            state: JobState::Ready,
        };

        let mut job_alloc = JobAlloc::new();

        let job_id = job_alloc.insert(job);
        assert_eq!(job_alloc.arena.len(), 1);

        let removed_job = job_alloc.remove(job_id).expect("job should be present");
        assert_eq!(job_alloc.arena.len(), 0);

        let next_job = Job {
            id: 124,
            ..removed_job
        };

        let next_job_id = job_alloc.insert(next_job);

        // Both index of the JobIds must be the same.
        assert_eq!(
            job_id.0.into_raw_parts().0,
            next_job_id.0.into_raw_parts().0
        );

        // Both generation of the JobIds must be different
        assert_ne!(
            job_id.0.into_raw_parts().1,
            next_job_id.0.into_raw_parts().1
        );
    }
}
