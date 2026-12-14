//! The Slicer's cuts: which frames of its sample a key plays.

use std::sync::Arc;

use loopcraft_dsp::{AudioBuffer, Slicing};
use loopcraft_project::{Plugin, ROOT_KEY, slicer};

use crate::SampleBank;

/// The slices that have a key: `ROOT_KEY` to the top of the keyboard.
pub const SLICE_KEYS: usize = 128 - ROOT_KEY as usize;

/// The sample a Slicer plays and how its parameters cut it: slice `n` (see [`Slicing::bounds`])
/// plays on key `ROOT_KEY + n`. `None` while the sample is not in the bank.
pub fn slices<'a>(p: &Plugin, bank: &'a SampleBank) -> Option<(&'a Arc<AudioBuffer>, Slicing<'a>)> {
    let buf = bank.get(&p.sample)?;
    let mode = p.get(slicer::MODE);
    // The markers inside the sample (they are in order), as many as start a slice with a key: the
    // last slice runs on over any more to the end, so the keys still play the whole sample.
    let inside = bank.markers.get(&p.sample).map(|at| {
        let (from, to) = (at.partition_point(|frame| *frame == 0), at.partition_point(|frame| *frame < buf.frames()));
        let inside = at.get(from..to.max(from)).unwrap_or_default();
        inside.get(..inside.len().min(SLICE_KEYS - 1)).unwrap_or_default()
    });
    let slicing = match inside {
        _ if mode < 0.5 => Slicing::Equal(p.get(slicer::SLICES).round() as usize),
        // A sample without a marker inside it is cut at its transients instead.
        Some(at) if mode >= 1.5 && !at.is_empty() => Slicing::Markers(at),
        // The more sensitive, the weaker the transients that still start a slice.
        _ => Slicing::Onsets(bank.onsets.get(&p.sample).map_or(&[], |found| &found[..]), (1.0 - p.get(slicer::SENSITIVITY)).powi(2)),
    };
    Some((buf, slicing))
}
