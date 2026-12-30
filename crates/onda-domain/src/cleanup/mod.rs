//! Optional local transcript cleanup using Onda's built-in on-device model.
//!
//! Everything here is pure: guardrails, outcome decisions, error types, and
//! notice copy. The local subprocess client lives in `onda-cleanup-local`.

mod guardrails;
mod outcome;

pub use guardrails::{GuardrailViolation, check_guardrails};
pub use outcome::{
    CleanupError, CleanupNotice, CleanupOutcome, CleanupRequest, LOCAL_MODEL_NAME,
    LocalModelStatus, TEST_FAILED_TITLE, TEST_SAMPLE, finish, should_run, test_result_line,
    test_said_line, unavailable, unavailable_error,
};
