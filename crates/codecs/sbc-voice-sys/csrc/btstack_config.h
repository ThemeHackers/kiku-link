/*
 * btstack_config.h for the codec sources built by sbc-voice-sys. They read
 * only these settings, which match crates/stack/btstack-sys's config:
 * failed checks end the process (btstack_assert_failed), and the error and
 * info lines go to BTstack's HCI dump log (hci_dump_log) when BTstack is
 * linked into the same program (csrc/voice_codecs.c, "Without BTstack").
 */

#ifndef BTSTACK_CONFIG_H
#define BTSTACK_CONFIG_H

#define ENABLE_BTSTACK_ASSERT

#define ENABLE_LOG_ERROR
#define ENABLE_LOG_INFO

#endif /* BTSTACK_CONFIG_H */
