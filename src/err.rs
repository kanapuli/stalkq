use thiserror::Error;

/// ProtoError is the possible error states of beanstalkd
#[derive(Debug, Error)]
pub enum ProtoError {
    #[error("BAD_FORMAT")]
    BadFormat,
    #[error("UNKNOWN_COMMAND")]
    UnknownCommand,
    #[error("JOB_TOO_BIG")]
    JobTooBig,
    #[error("DRAINING")]
    Draining,
    #[error("NOT_FOUND")]
    NotFound,
    #[error("NOT_IGNORED")]
    NotIgnored,
    #[error("DEADLINE_SOON")]
    _DeadlineSoonInterval,
    #[error("OUT_OF_MEMORY")]
    OutOfMemory,
    #[error("INTERNAL")]
    Internal,
}

pub type Result<T> = std::result::Result<T, ProtoError>;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bad_format_displays_wire_format() {
        assert_eq!(ProtoError::BadFormat.to_string(), "BAD_FORMAT");
    }
}
