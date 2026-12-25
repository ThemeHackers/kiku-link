//! What the links that do their I/O through nusb share on every OS: its
//! errors and its bulk and interrupt endpoints.

use std::task::{Context, Poll};
use std::time::Duration;

use nusb::transfer::{Buffer, BulkOrInterrupt, Completion, EndpointDirection};
use nusb::{Endpoint, MaybeFuture};

use super::{LinkError, LinkPipe};

impl From<nusb::Error> for LinkError {
    fn from(e: nusb::Error) -> LinkError {
        LinkError {
            refusal: e.kind().into(),
            code: e.os_error(),
            mismatch: None,
            message: e.to_string(),
            detail: format!("{e:?}"),
        }
    }
}

impl<T: BulkOrInterrupt + Send + 'static, D: EndpointDirection + Send + 'static> LinkPipe for Endpoint<T, D> {
    fn address(&self) -> u8 {
        self.endpoint_address()
    }

    fn max_packet_size(&self) -> usize {
        Endpoint::max_packet_size(self)
    }

    fn pending(&self) -> usize {
        Endpoint::pending(self)
    }

    fn submit(&mut self, buffer: Buffer) {
        Endpoint::submit(self, buffer)
    }

    fn cancel_all(&mut self) {
        Endpoint::cancel_all(self)
    }

    fn wait_next_complete(&mut self, timeout: Duration) -> Option<Completion> {
        Endpoint::wait_next_complete(self, timeout)
    }

    fn poll_next_complete(&mut self, cx: &mut Context<'_>) -> Poll<Completion> {
        Endpoint::poll_next_complete(self, cx)
    }

    fn clear_halt(&mut self) -> Result<(), LinkError> {
        Ok(Endpoint::clear_halt(self).wait()?)
    }
}
