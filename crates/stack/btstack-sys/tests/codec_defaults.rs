//! The codecs of crate sbc-voice-sys call BTstack's logging and failed
//! check. In a program with BTstack they must get BTstack's own functions,
//! not the quiet defaults sbc-voice-sys has for programs without it.

#[test]
fn the_codecs_use_btstack_s_functions_when_it_is_linked() {
    // A call into the stack crate, so that its C library is linked
    btstack_sys::expect_transport_loss(false);
    assert!(sbc_voice_sys::btstack_linked());
}
