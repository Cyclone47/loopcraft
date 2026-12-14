//! Lo-Fi: what a worn tape or record does to a sound. Wow and flutter are a delay whose length
//! wanders slowly and quivers fast, which bends the pitch; the tape saturates, passes a narrower
//! band, and hisses; the record crackles, each tick a rare impulse ringing in a small resonator.
//! The noise is drawn from generators that start the same in every chain, so two renders of a
//! song are the same. The hiss and the crackle are the sound of the tape or record running, and
//! it runs while the song plays and while a selection is rendered through it: with the mixer's
//! transport stopped only what comes in is heard ([`crate::more::Song::stopped`]).

use std::f32::consts::{SQRT_2, TAU};

use loopcraft_dsp::{DelayLine, Noise, Svf, fract, svf_g};
use loopcraft_project::{Plugin, lofi as lf};

use crate::more::{Ctx, Song};

/// How fast the pitch wanders and quivers, in Hz, and how far the delay swings for each, in seconds.
const WOW: (f32, f32) = (0.55, 0.003);
const FLUTTER: (f32, f32) = (6.8, 0.0001);
/// The level of the hiss and of a crackle's tick with their knobs all the way up.
const HISS: f32 = 0.02;
const TICK: f32 = 0.5;
/// Ticks a second at full crackle, and where they ring, in Hz.
const TICKS: f32 = 30.0;
const TICK_HZ: f32 = 3000.0;
/// Seconds the hiss and the crackle take to come in as the song starts and to go as it stops.
const SPIN: f32 = 0.02;

pub(crate) struct LoFi {
    lines: [DelayLine; 2],
    /// The phases of the wow and the flutter, in cycles.
    wow: f32,
    flutter: f32,
    /// Per side, the top and the bottom of the band.
    band: [[Svf; 2]; 2],
    hiss: Noise,
    crackle: Noise,
    ring: Svf,
    /// How far the medium is up to speed, from 0 (stopped: no noise) to 1 (running).
    running: f32,
}

impl LoFi {
    pub fn new(sr: f32) -> Self {
        let line = || DelayLine::new((2.0 * (WOW.1 + FLUTTER.1) * sr) as usize + 8);
        LoFi {
            lines: [line(), line()],
            wow: 0.0,
            flutter: 0.0,
            band: Default::default(),
            hiss: Noise(0x1F2E_3D4C),
            crackle: Noise(0x5A69_7887),
            ring: Svf::default(),
            running: 0.0,
        }
    }

    /// Whether a Lo-Fi set as `p` makes a sound of its own with `song` where it is: hiss or
    /// crackle, with the medium running. Smart disable does not let it sleep then.
    pub fn sounds(p: &Plugin, song: &Song) -> bool {
        !song.stopped && p.get(lf::MIX) > 0.0 && (p.get(lf::HISS) > 0.0 || p.get(lf::CRACKLE) > 0.0 || p.get(lf::AGE) > 0.0)
    }

    /// Lets what has died away in the band's filters and the crackle's resonator be nothing
    /// ([`loopcraft_dsp::settle`]).
    pub fn settle(&mut self, floor: f32) -> bool {
        self.band.as_flattened_mut().iter_mut().chain([&mut self.ring]).fold(true, |rest, filter| filter.settle(floor) & rest)
    }

    pub fn process(&mut self, p: &Plugin, l: &mut [f32], r: &mut [f32], ctx: &Ctx) {
        let (sr, age) = (ctx.sr, p.get(lf::AGE));
        // Age adds to every kind of wear and takes off both ends of the band.
        let worn = |i: usize, by: f32| (p.get(i) + age * by).min(1.0);
        let (wow, flutter) = (worn(lf::WOW, 0.5) * WOW.1 * sr, worn(lf::FLUTTER, 0.5) * FLUTTER.1 * sr);
        let drive = 1.0 + worn(lf::SATURATION, 0.5) * 5.0;
        // A full-scale peak stays one: what is under it comes up.
        let level = 1.0 / drive.tanh();
        let (hiss, crackle) = (worn(lf::HISS, 0.5) * HISS, worn(lf::CRACKLE, 0.6));
        let top = p.get(lf::BANDWIDTH) * (1.0 - 0.7 * age);
        let top = (top < 19999.0).then(|| Svf::coefs(svf_g(top, sr), SQRT_2));
        let bottom = (age > 0.0).then(|| Svf::coefs(svf_g(20.0 + age * 180.0, sr), SQRT_2));
        let (chance, ring, wet) = (crackle * TICKS / sr, Svf::coefs(svf_g(TICK_HZ, sr), 0.5), p.get(lf::MIX));
        // The medium runs unless the mixer's transport is stopped, and comes up to speed or stops in a moment.
        let (spin, step) = (if ctx.song.stopped { 0.0 } else { 1.0 }, 1.0 / (SPIN * sr).max(1.0));
        ctx.run(l, r, |_, a, b| {
            self.wow = fract(self.wow + WOW.0 / sr);
            self.flutter = fract(self.flutter + FLUTTER.0 / sr);
            self.running = if self.running < spin { (self.running + step).min(spin) } else { (self.running - step).max(spin) };
            // No wear, no delay: the swing is all on the late side of the frame just written.
            let delay = 1.0 + wow * (1.0 + (self.wow * TAU).sin()) + flutter * (1.0 + (self.flutter * TAU).sin());
            // A tick now and then, of any size either way, ringing on in the resonator.
            let tick = if self.crackle.next() * 0.5 + 0.5 < chance { self.crackle.next() } else { 0.0 };
            let noise = (self.hiss.next() * hiss + self.ring.step(tick * self.running, 0.5, ring).1 * crackle * TICK) * self.running;
            let mut out = [a, b];
            for ((x, line), [high, low]) in out.iter_mut().zip(&mut self.lines).zip(&mut self.band) {
                line.write(*x);
                let mut y = line.read(delay);
                if drive > 1.0 {
                    y = (y * drive).tanh() * level;
                }
                if let Some(g) = top {
                    y = high.step(y, SQRT_2, g).0;
                }
                if let Some(g) = bottom {
                    y = low.step(y, SQRT_2, g).2;
                }
                *x += (y + noise - *x) * wet;
            }
            (out[0], out[1])
        });
    }
}
