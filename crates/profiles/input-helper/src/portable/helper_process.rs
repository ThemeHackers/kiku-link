//! The helper process where there is nothing it could pass input to

use crate::helper::{EXIT_ARGS, EXIT_STATION, parse};

/// The helper process; `args` are those after
/// [`HELPER_ARG`](crate::helper::HELPER_ARG). Returns its exit code: it can
/// never run here.
pub fn run(args: &[String]) -> i32 {
    match parse(args) {
        Some(_) => EXIT_STATION,
        None => EXIT_ARGS,
    }
}
