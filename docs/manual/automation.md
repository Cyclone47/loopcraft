# Automation

What you can do here: make a parameter change over the course of the song with an automation clip,
shape its curve, add an LFO to it, record the moves you make, and link parameters to the knobs of a
MIDI controller.

## Making an automation clip

Right-click the control and choose **Create automation clip**:

- a mixer fader or pan knob, a send knob, an effect's mix knob;
- a channel's volume or pan knob in the rack;
- any knob in an instrument or effect window;
- the tempo display.

The clip appears on the first free playlist track, as long as the song, flat at the control's
present value. It is also listed under the patterns at the left of the playlist, from where you can
place it again; right-click it there to delete it.

**Add ▸ Automation for last tweaked parameter** does the same for whatever you moved last.
**Tools ▸ Last tweaked** shows which parameter that is.

While a clip plays, the parameter follows its curve. Where no clip plays, the parameter stays where
you set it.

## Editing the curve in the playlist

With the draw tool:

- Click the clip to add a point; drag a point to move it. Right-click a point for its menu.
- Drag the handle in the middle of a stretch to bend it.

![An automation clip for the Lead track's volume in the playlist, with the menu of one of its points open on the Mode submenu](images/automation-clip.png)

The point menu:

| Item | What it does |
|---|---|
| Mode | The shape of the stretch after this point: **Single curve**, **Hold** (stays until the next point), **Smooth**, **Half sine**, **Stairs**, **Pulse** |
| Steps | How many stairs or pulses |
| Reset tension | Straightens the stretch |
| Type in value… | Sets the point's level in the target's own units: "-6 dB", "50% left", "138 BPM", "on" |
| Copy value, Paste value | |
| Delete | |

## The automation editor

Double-click a clip, or open its menu (the triangle at its top right) and choose **Edit curve…**,
for the curve at full size.

![The automation editor with a four-point curve, its tools above and its commands below](images/automation-editor.png)

- **Draw**: click to add points, drag to draw a run of them.
- **Line**: drag a straight ramp.
- **Select**: drag a box around points; drag the selection to move it as one.
  <kbd>Ctrl</kbd>+<kbd>A</kbd> selects every point, <kbd>Delete</kbd> removes the selected ones.
- **Snap**: points land on the grid of the toolbar's snap setting.
- The scale at the left reads in the target's units.

Along the bottom: **Simplify** (drops points a straight line already covers, within the tolerance in
the box beside Paste), **Flip vertically**, **Flip horizontally**, **Copy**, **Paste** (after the
curve's end), **Delete**, **Scale levels** and **LFO…**.

## LFO

**Properties and LFO…** in the clip's menu, or **LFO…** in the editor, adds an oscillation on top of
the drawn curve.

![The automation clip's properties: the LFO switched on, a sine one beat long at 50% depth, previewed over the curve](images/automation-lfo.png)

| Control | What it does |
|---|---|
| LFO light | On or off |
| Shape | Sine, triangle, saw, square or random hold |
| Sync | Timed by the song's beats; off, by the clock in Hz |
| Multiply | The LFO takes away from the curve instead of swinging about it |
| Rate | One cycle's length in beats, or its speed in Hz |
| Depth, Phase | How far it swings and where in its cycle it starts |

The LFO depends only on the position inside the clip, so it sounds the same on every pass and in
the export, the random shape included.

## Recording automation

1. Switch on **Options ▸ Record automation**.
2. Arm **Record** and play the song.
3. Move a fader or knob.

The move is written as a curve for that parameter, thinned to a point a sixteenth, in a new clip if
the parameter had none. The whole pass is one undo step.

## MIDI controller links

Right-click a control and choose **Link to controller…**, then move a knob or slider on your MIDI
controller. From then on that controller moves the parameter. The hint bar says what is waiting.

**View ▸ Remote control** lists the links and removes them.

![The Remote control window listing one link: controller 7 on channel 1 moves the Hats track's volume](images/remote-control.png)

- **Remote control** (also **Options ▸ Enable MIDI remote control**): while off, the links are not
  heard.
- **Multilink** (also **Options ▸ Multilink to controllers**): every control you tweak waits for a
  controller; move one for each, in the same order.
- The sustain pedal and the pitch wheel link like any knob. Linked, with Remote control on, they
  move their parameter instead of holding or bending the notes; unlinked, they keep playing the
  selected channel.

Links are saved with the project. Controller moves are not undo steps.

## Known limits

- Instrument knobs, channel pitch and channel note settings under automation change from note to
  note, not inside a held note.
- Automation is read once per audio block.
- A tempo curve moves the song and its export. An audio clip of a sampler stretched to tempo follows
  the curve; notes that play a stretched sampler, and a looping or reversed one, keep the stored tempo.
- A [Peak Controller](effects.md#peak-controller) and an [Envelope Controller](effects.md#envelope-controller)
  are effects: each drives one control, from the level of its mixer track or from an envelope its
  notes start.
- Recording automation was checked with a standing playhead only; controller links were checked
  with simulated controller messages, not hardware.
