//! Service mode's request rules on other systems than Windows: there is no
//! service, so no client is ever checked ([`Caller`] has no value).

use ipc::{ErrorInfo, Method};
use serde_json::Value;

use crate::state::CoreState;

/// What the rules know of a client in service mode
#[derive(Clone, Copy, Debug)]
pub(crate) enum Caller {}

/// What the rules need of the core's state: nothing here
pub(crate) trait RuleState {}

impl RuleState for CoreState {}

impl Caller {
    pub(crate) fn is_elevated(&self) -> bool {
        match *self {}
    }

    pub(crate) fn ticket(&self) -> Option<String> {
        match *self {}
    }
}

pub(crate) fn check(caller: &Caller, _call: &Method, _state: &dyn RuleState) -> Result<(), ErrorInfo> {
    match *caller {}
}

/// Tickets come from callers only
pub(crate) fn finish(_ticket: &str, _result: &Result<Value, ErrorInfo>) {}

/// `app.run_as_admin`: for service mode only
pub(crate) fn run_as_admin(_call: &Method, _state: &dyn RuleState, _service: bool) -> Result<Value, ErrorInfo> {
    Err(crate::state::bad_request("ipc.bad_request", "app.run_as_admin", "not in service mode".into()))
}
