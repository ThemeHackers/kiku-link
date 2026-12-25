//! Where the ASHA encode thread puts the SDUs of one hearing aid. The
//! stack's channel (bt-host's `AshaSink`) implements [`AshaOut`].

/// One SDU: the sequence counter and 20 ms of G.722
pub const SDU_BYTES: usize = 161;

/// Where the SDUs of one hearing aid go
pub trait AshaOut: Send + 'static {
    fn push(&self, sdu: Vec<u8>);
}
