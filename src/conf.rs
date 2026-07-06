use std::time::Duration;

pub const DEFAULT_TUBE_NAME: &str = "default";
pub const JOB_DATA_SIZE_LIMIT: usize = 65535;
pub const MAX_TUBE_NAME_LEN: usize = 200;
pub const DEADLINE_SOON_THRESHOLD: Duration = Duration::from_secs(1);
pub const MIN_TTR: Duration = Duration::from_secs(1);
