//! Which client processes of Core Audio count as an application that records
//! from a device: headset mode's Auto turns the microphone on for one.

/// BlueCaster's own programs. The core records system audio itself, and so
/// does a second core it starts.
const OWN_PROGRAMS: [&str; 2] = ["bluecaster", "bluecaster-core"];

/// What Core Audio and the system tell about a process, asked for only when
/// it matters. A question without an answer (the process ended meanwhile)
/// is None.
pub(crate) trait Client {
    type Device: PartialEq;

    /// It does audio IO with an input stream in use
    fn runs_input(&self) -> Option<bool>;
    /// The devices it uses for input
    fn input_devices(&self) -> Option<Vec<Self::Device>>;
    /// It is this process
    fn is_this_process(&self) -> bool;
    /// The file name of its program
    fn program(&self) -> Option<String>;
}

/// Whether an application records from `device`. What cannot be told counts
/// as not recording, but a recorder without a known program is an
/// application.
pub(crate) fn records<C: Client>(clients: impl IntoIterator<Item = C>, device: &C::Device) -> bool {
    clients.into_iter().any(|c| {
        c.runs_input() == Some(true)
            && c.input_devices().is_some_and(|devices| devices.contains(device))
            && !c.is_this_process()
            && !c.program().is_some_and(|p| OWN_PROGRAMS.contains(&p.as_str()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CABLE: u32 = 7;
    const MICROPHONE: u32 = 8;

    #[derive(Clone)]
    struct Process {
        runs_input: Option<bool>,
        devices: Option<Vec<u32>>,
        this: bool,
        program: Option<&'static str>,
    }

    impl Client for Process {
        type Device = u32;

        fn runs_input(&self) -> Option<bool> {
            self.runs_input
        }
        fn input_devices(&self) -> Option<Vec<u32>> {
            self.devices.clone()
        }
        fn is_this_process(&self) -> bool {
            self.this
        }
        fn program(&self) -> Option<String> {
            self.program.map(str::to_owned)
        }
    }

    fn recorder() -> Process {
        Process {
            runs_input: Some(true),
            devices: Some(vec![MICROPHONE, CABLE]),
            this: false,
            program: Some("Recorder"),
        }
    }

    #[test]
    fn an_application_that_records_from_the_device_counts() {
        assert!(records([recorder()], &CABLE));
        assert!(records([Process { program: None, ..recorder() }], &CABLE));
        assert!(!records(Vec::<Process>::new(), &CABLE));
    }

    #[test]
    fn other_devices_and_idle_processes_do_not_count() {
        assert!(!records([Process { devices: Some(vec![MICROPHONE]), ..recorder() }], &CABLE));
        // Has the device open, or only plays
        assert!(!records([Process { runs_input: Some(false), ..recorder() }], &CABLE));
        // Ended while it was asked
        let ended = [Process { runs_input: None, ..recorder() }, Process { devices: None, ..recorder() }];
        assert!(!records(ended.clone(), &CABLE));
        // The others are still looked at
        assert!(records(ended.into_iter().chain([recorder()]), &CABLE));
    }

    #[test]
    fn bluecaster_itself_does_not_count() {
        let this = Process { this: true, program: None, ..recorder() };
        let core = Process { program: Some("bluecaster-core"), ..recorder() };
        let window = Process { program: Some("bluecaster"), ..recorder() };
        assert!(!records([this.clone(), core, window], &CABLE));
        assert!(records([this, recorder()], &CABLE));
    }
}
