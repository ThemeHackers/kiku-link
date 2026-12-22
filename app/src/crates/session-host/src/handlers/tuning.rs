//! Group `tuning` in the agent: applies OS priority class and power-throttling
//! mode requested by the core to the agent process itself.

use serde_json::Value;

use crate::host::tuning::{Request, TuningHost};
use crate::wire::{WireError, decode, reply};
use crate::{AgentContext, Handler, LocalHost};

pub(crate) fn new(_ctx: AgentContext) -> Box<dyn Handler> {
    Box::new(TuningHandler)
}

struct TuningHandler;

impl Handler for TuningHandler {
    fn request(&mut self, body: Value) -> Result<Value, WireError> {
        let request: Request = decode(body)?;
        match request {
            Request::Apply { priority, qos } => {
                LocalHost.tuning_apply(priority, qos).map_err(|e| {
                    tracing::warn!("tuning: apply failed");
                    WireError::failed("apply", &e)
                })?;
                tracing::debug!("tuning: priority={priority:?} qos={qos:?}");
                reply(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ipc::{PowerQosMode, ProcessPriority};

    #[test]
    fn apply_decodes_and_succeeds() {
        let mut h = new(AgentContext::detached());
        let body = serde_json::to_value(Request::Apply {
            priority: ProcessPriority::Normal,
            qos: PowerQosMode::Default,
        })
        .unwrap();
        let res = h.request(body);
        assert!(res.is_ok(), "{res:?}");
    }
}
