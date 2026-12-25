//! Both slots with modules that do next to nothing: the contract can be
//! implemented, and a chain runs them without a `dyn`.

use chain_api::{ChannelLayout, OutputModule, ParamCell, SpatialModule, Stage, StageInfo, UNSEEN};

/// The output slot left empty
struct Identity(ChannelLayout);

impl Stage for Identity {
    type Params = ();

    fn info(&self) -> StageInfo {
        StageInfo::in_place(self.0)
    }

    fn set(&mut self, (): &()) {}

    fn reset(&mut self) {}
}

impl OutputModule for Identity {
    fn process(&mut self, _audio: &mut [f32]) {}
}

/// Stereo folded to mono at a level, a frame later
struct Fold {
    level: f32,
    held: f32,
}

impl Stage for Fold {
    type Params = f32;

    fn info(&self) -> StageInfo {
        StageInfo { input: ChannelLayout::STEREO, output: ChannelLayout::MONO, delay_us: 21 }
    }

    fn set(&mut self, level: &f32) {
        self.level = *level;
    }

    fn reset(&mut self) {
        self.held = 0.0;
    }
}

impl SpatialModule for Fold {
    fn process(&mut self, input: &[f32], output: &mut [f32]) {
        for (f, out) in input.as_chunks::<2>().0.iter().zip(output) {
            *out = std::mem::replace(&mut self.held, self.level * (f[0] + f[1]));
        }
    }
}

/// A chain of one output, its modules known when it is compiled
struct Chain<S: SpatialModule, O: OutputModule> {
    spatial: S,
    seen: u64,
    output: O,
}

impl<S: SpatialModule, O: OutputModule> Chain<S, O> {
    fn block(&mut self, params: &ParamCell<S::Params>, input: &[f32], out: &mut [f32]) {
        if let Some(p) = params.changed(&mut self.seen) {
            self.spatial.set(&p);
        }
        self.spatial.process(input, out);
        self.output.process(out);
    }

    fn delay_us(&self) -> u32 {
        self.spatial.info().delay_us + self.output.info().delay_us
    }
}

#[test]
fn a_chain_runs_its_modules_and_changes_them_between_blocks() {
    let level = ParamCell::new(0.5);
    let spatial = Fold { level: 0.0, held: 0.0 };
    let output = Identity(spatial.info().output);
    let mut chain = Chain { spatial, seen: UNSEEN, output };
    assert_eq!(chain.output.info().input, chain.output.info().output);
    assert_eq!(chain.delay_us(), 21);

    let mut out = [9.0; 2];
    chain.block(&level, &[0.2, 0.4, 1.0, 0.0], &mut out);
    assert_eq!(out, [0.0, 0.5 * (0.2 + 0.4)]);
    level.set(1.0);
    chain.block(&level, &[0.0, 1.0, 0.0, 0.0], &mut out);
    assert_eq!(out, [0.5, 1.0]);
    chain.spatial.reset();
    chain.block(&level, &[0.0, 0.0], &mut out[..1]);
    assert_eq!(out[0], 0.0);
}
