# Piano roll

What you can do here: write and edit the notes of one channel in one pattern, with six tools, chord
stamps, a scale to snap to, a menu of note tools and a lane for velocity, pan, fine pitch and the filter.

Open it with <kbd>F7</kbd>, with **Piano roll** in a channel's menu in the rack, or by clicking a
channel's note miniature. It edits the selected channel in the selected pattern.

![The piano roll with the demo song's lead melody: keys at the left, notes on the grid, velocity stems underneath](images/piano-roll.png)

## The bar above the grid

| Control | What it does |
|---|---|
| Six tool buttons | Draw, paint, delete, mute, select, slice |
| Channel box | The channel being edited. Pick another without leaving the piano roll |
| Root and scale boxes | The scale tinted on the keys and rows. Click for the next, right-click for the one before |
| **Snap** | Notes drawn and moved land on the tinted scale |
| **Ghosts** and the padlock | Show the pattern's other channels faintly behind the grid. With the padlock off, a click on a ghost note switches to its channel |
| **Stamp** | A chord, or a run up the scale, that the draw tool lays down |
| **View** | Zoom to the pattern or the selection, taller or shorter keys, velocity shading, clear the time selection |
| **Tools** | The note tools |

## Tools

| Tool | What it does |
|---|---|
| Draw | Click to add a note. Drag a note to move it, drag its right edge to resize it. Right-click a note to delete it |
| Paint | Drag to lay down a run of notes on the snap grid |
| Delete | Click or drag over notes to remove them |
| Mute | Click a note to silence it or bring it back |
| Select | Drag a box around notes; click one to pick it |
| Slice | Click a note to cut it in two |

With Draw, Paint or Select, the pointer over a note's right edge turns into a left-right arrow: drag
it to change the note's length. The new length shows see-through, ending on the grid line nearest
the pointer, until you let go. A selected note takes the whole selection with it, every note longer
or shorter by as much, and no note gets shorter than one grid cell (<kbd>Alt</kbd> ignores snap). Let
go on the grid line you began on, or press <kbd>Esc</kbd>, and nothing changes. The whole drag is one
undo step.

Click a key at the left to hear it.

## Selection and clipboard

With notes selected:

- <kbd>Shift</kbd>+<kbd>Up</kbd> / <kbd>Down</kbd> moves them a semitone,
  <kbd>Ctrl</kbd>+<kbd>Up</kbd> / <kbd>Down</kbd> an octave.
- <kbd>Ctrl</kbd>+<kbd>C</kbd>, <kbd>Ctrl</kbd>+<kbd>X</kbd>, <kbd>Ctrl</kbd>+<kbd>V</kbd> copy, cut and
  paste. Paste puts the notes back where they were copied from, so move them afterwards.
- <kbd>Ctrl</kbd>+<kbd>D</kbd> duplicates them right after themselves. With nothing selected it
  duplicates the whole pattern's notes, doubling its length.
- <kbd>Delete</kbd> removes them.
- <kbd>Ctrl</kbd>+<kbd>A</kbd> selects all, <kbd>Ctrl</kbd>+<kbd>I</kbd> inverts the selection.

Undo clears the selection.

## Time selection

Drag along the ruler to select a stretch of time. The note tools and Select all then act on the
notes inside it. **View ▸ Clear the time selection** removes it. A click on the ruler places the
step-edit cursor (see [Recording](recording.md)); the flag on the ruler marks the pattern's end.

## Stamps and scales

Choose a chord from **Stamp**, and the draw tool lays the whole chord down from the key you click.
The outline under the pointer shows what a click will add. **Scale** in the same list lays a run up
the tinted scale.

Pick a root and a scale and its notes are tinted on the keys and across the grid. With **Snap** on,
notes you draw or move land on the scale.

![A C major scale tinted on the grid, a time selection on the ruler, and the outline of a major chord stamp under the pointer](images/piano-roll-scale.png)

Scales: major, minor, dorian, phrygian, lydian, mixolydian, harmonic minor, major and minor
pentatonic, blues.

## The Tools menu

The tools act on the selected notes; with none selected, on the time selection; with neither, on
every note.

![The Tools menu of the piano roll](images/piano-roll-tools.png)

| Item | What it does |
|---|---|
| Quantize (<kbd>Ctrl</kbd>+<kbd>Q</kbd>) | Moves note starts onto the grid |
| Legato (<kbd>Ctrl</kbd>+<kbd>L</kbd>) | Stretches each note to the next |
| Chop (<kbd>Ctrl</kbd>+<kbd>U</kbd>) | Cuts long notes into repeated short ones |
| Glue | Joins touching notes of one key |
| Chord | Builds a chord on each note: major, minor, diminished, augmented, sus2, sus4, major 7, minor 7, dominant 7, power |
| Flip | Mirrors the notes in time or in pitch |
| Limit to scale | Moves notes onto the tinted scale |
| Quantize…, Staccato…, Arpeggiate…, Strum…, Chop…, Thin out…, Randomize… (<kbd>Alt</kbd>+<kbd>R</kbd>), Humanize…, Scale levels…, LFO… | The same kind of tool with a dialog for its settings |
| Mute or unmute, Slide on or off | Per-note switches. A slide note glides the note it overlaps to its pitch |
| Transpose, Length…, Fine pitch… | Semitones, a fixed length in ticks, cents |
| Properties… | The note properties dialog |
| Select all, Invert selection | |

A dialog shows the tool's settings with small buttons to step each value, says what it will act on,
and has **Apply** (<kbd>Enter</kbd>) and **Close** (<kbd>Esc</kbd>). Apply is one undo step.

![The Arpeggiate dialog](images/piano-roll-dialog.png)

## Note properties

Double-click or <kbd>Alt</kbd>+click a note, or choose **Tools ▸ Properties…**, for its velocity, pan, fine pitch in
cents, filter cutoff and resonance, start and length in ticks, and its mute and slide switches. With several notes selected the
dialog changes them all by the amounts you set.

A note's **Filter cutoff** and **Resonance** run from -1 to 1 and are added to the instrument's own
cutoff and resonance knobs as the note starts: -0.5 closes the filter half the knob's travel for that
note alone, 0 leaves it as the knob is. They work on the instruments with a filter (Sampler with its
filter on, Triple Osc, Bass Line, SuperSaw, Wavetable); every other instrument ignores them.

![The note properties dialog for one note](images/piano-roll-properties.png)

## The event lane

The strip under the grid shows one stem per note. Drag a stem's handle up or down. The button at its
left chooses what the stems show (**Velocity**, **Pan**, **Fine pitch**, **Filter cutoff** or
**Resonance**) and offers **LFO…** and
**Scale levels…** to shape them across many notes.

Notes are shaded by velocity; **View ▸ Velocity shading** switches that off.

## From the browser

Drag a MIDI file or a pattern out of the [browser](browser.md) onto the grid. A line marks the snap
line at or before the pointer (hold <kbd>Alt</kbd> to place freely), and the notes go into the
pattern shown, for the channel shown, starting there:

- **A MIDI file:** its notes. A file that splits into more than one import part (by default one
  part per MIDI channel for a format 0 file, one per track for the other formats) opens the
  [import dialog](files.md) set to **Into pattern**, to take one part or all of them; a file of
  one part goes straight in.
- **A pattern:** the notes that pattern holds for the channel shown, its start on the line. A
  pattern with no notes for the channel cannot be dropped.

Anything else shows no drop. Each drop is one step to undo.

## From the keyboard

With the keyboard on the grid (<kbd>Tab</kbd> to it, or <kbd>Ctrl</kbd>+<kbd>F6</kbd> to the piano
roll and <kbd>Tab</kbd> on), a cursor a snap step wide stands on one key. The arrows move it
(<kbd>Ctrl</kbd>: a bar, an octave) and <kbd>Shift</kbd>+arrows select. The editing keys act on
the selection, or else on the note under the cursor (where notes on that key overlap, the one that
started last):

| Key | Command | What it does |
|---|---|---|
| <kbd>Insert</kbd> | Add note at cursor (`pianoRoll.addNote`) | Writes a note at the cursor, as long as the last one drawn, and selects it until the cursor moves |
| <kbd>Enter</kbd> | Select note at cursor (`pianoRoll.selectNote`) | Selects the note under the cursor; where there is none, writes one |
| <kbd>Alt</kbd>+<kbd>←</kbd> <kbd>→</kbd> | Move notes left, right (`pianoRoll.moveLeft`, `pianoRoll.moveRight`) | A snap step earlier or later, the cursor going along; with <kbd>Ctrl</kbd> as well, a bar |
| <kbd>Alt</kbd>+<kbd>↑</kbd> <kbd>↓</kbd> | Move notes up, down (`pianoRoll.moveUp`, `pianoRoll.moveDown`) | A semitone; with <kbd>Ctrl</kbd> as well, an octave |
| <kbd>=</kbd> (or <kbd>+</kbd>) | Lengthen notes (`pianoRoll.lengthen`) | A snap step longer; with no note there, the next note drawn is |
| <kbd>−</kbd> | Shorten notes (`pianoRoll.shorten`) | A snap step shorter, down to one step |
| <kbd>Delete</kbd> (or <kbd>Backspace</kbd>) | Delete notes at cursor (`pianoRoll.deleteNotes`) | Removes them |

Each is a command of its own, an undo step each, and can be rebound in **Options ▸ Keyboard
shortcuts** (the second keys in brackets work while the command keeps its own key). These keys
are the grid's: they run only while it has the keyboard, and a key given to one of them is taken
from no command elsewhere. <kbd>Tab</kbd>, <kbd>Shift</kbd>+<kbd>Tab</kbd> and <kbd>Esc</kbd>
cannot be given to them: they take the keyboard off the grid. A key given to one of them that
was another's second key (a move with <kbd>Ctrl</kbd>, <kbd>+</kbd>, <kbd>Backspace</kbd>) runs
the new command there from then on, and the shortcut editor says so. (In the editor, bare
<kbd>Backspace</kbd> and <kbd>Delete</kbd> clear the shortcut being edited, as for every command:
to give one of them to another grid command, run the `options.shortcut` command from a script,
the command line or an agent, with `{"command": "pianoRoll.shorten", "shortcut": "Backspace"}`;
see [Agents](agents.md).) A move that would take a
note off the grid moves none of them. What
each key did is said with the cursor's place ("Note added. C5, bar 1 beat 1, on a note 2 steps
long"), so a screen reader speaks it. The rest is under
[Keyboard and screen readers](interface.md#keyboard-and-screen-readers).

## Known limits

- Times in the dialogs are in ticks: 96 to a quarter note, 24 to a sixteenth.
- The keyboard's cursor writes plain notes: stamps, the scale snap, velocity and the event lane
  are the pointer's.
- Arpeggiate works on chords; on single notes it changes nothing.
- No per-note release settings. Per-note filter settings are not written to exported MIDI files.
