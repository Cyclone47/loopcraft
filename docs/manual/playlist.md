# Playlist

What you can do here: arrange patterns, audio clips and automation clips along tracks to make a
song; keep several arrangements of it; cut, copy and move whole stretches of time; loop a region;
and mark sections, or make them jump, pause, stop or start recording.

Open it with <kbd>F5</kbd>. The transport must read **SONG** (<kbd>L</kbd>) for Play to play it.

![The playlist: tools, the pattern list, track names, the ruler with two markers, a loop region and a time selection, and the demo song's clips with an audio clip on track 6](images/playlist.png)

## Layout

- **Tools** at the top left, then **Follow the playhead**, **FIT** (zoom to fit the song,
  <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>F</kbd>) and **SEL** (zoom to the selected clips or time,
  <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>E</kbd>), **BPM**, which shows the
  [tempo and signature lane](#tempo-and-time-signature) under the ruler, and **ARR**, the
  [arrangements](#arrangements). The title says which arrangement the playlist shows.
- **The list at the left**: the project's patterns, and under them its automation clips. Click one
  to select it (<kbd>Space</kbd> from the keyboard); the draw and paint tools then place it.
  Double-click a pattern, here or as a clip in the playlist, to open it for editing
  (<kbd>Enter</kbd> on a pattern in the list does the same, and so does the pencil key at the
  right end of its row, **Open for editing**). A pattern the channel rack can show as
  steps opens there, and its channels are brought into view if the rack's group filter hides
  them all. A pattern with melodic notes, or with steps past the 64th that the rack's rows can't
  reach, opens in the piano roll on the first channel that has such notes. With
  **Options ▸ General settings ▸ Always open piano roll** on, every pattern opens in the piano roll.
- **Track headers**: the name, and on a track 40 points tall or more a second line with the menu
  key (**…**), the padlock, the record-arm light and the mute light.
- **The overview** across the top: the whole song in miniature, each clip a short block in its
  colour on its track's row, with the stretch the grid shows as a lighter window. Drag the window
  to scroll, drag either of its edges to zoom, click elsewhere to centre the grid there. It is the
  playlist's scroll bar across; the one down the tracks is at the right.
- **The ruler** with bar numbers; under it the [marker lane](#time-markers) while the song has
  markers; then the grid.

Any kind of clip can go on any track.

## Tools

| Tool | What it does |
|---|---|
| Draw | Click to place the selected pattern. Drag a clip to move it, drag either edge to resize it |
| Paint | Drag to lay copies of the selected pattern end to end along a track |
| Delete | Click or drag over clips to remove them |
| Mute | Click a clip to mute or unmute it |
| Slice | Click a clip to cut it in two at the grid |
| Select | Drag a box around clips, click one to pick it, drag the selection to move it |

With any tool:

- Right-click a clip to delete it.
- <kbd>Shift</kbd>+click adds a clip to the selection; <kbd>Shift</kbd>+drag drags a copy.
- <kbd>Ctrl</kbd>+click slices a clip; <kbd>Ctrl</kbd>+drag on empty space selects.
- <kbd>Alt</kbd> while dragging leaves the grid.
- <kbd>Ctrl</kbd>+<kbd>X</kbd>, <kbd>C</kbd>, <kbd>V</kbd> cut, copy and paste the selected clips;
  <kbd>Ctrl</kbd>+<kbd>B</kbd> duplicates them to the right; <kbd>Delete</kbd> removes them.
- <kbd>Ctrl</kbd>+<kbd>E</kbd> splits the selected clips at the playhead; <kbd>Ctrl</kbd>+<kbd>F</kbd>
  crossfades the selected audio clips (see [Crossfades](#crossfades)). Both work while the pointer is
  over the playlist and clips are selected.

## The clip menu

Click the small triangle at a clip's top right corner, or <kbd>Alt</kbd>+right-click the clip.

| Item | What it does |
|---|---|
| Mute, Duplicate | |
| Slice at the playhead | Cuts the clip where the playhead is, when it is inside the clip |
| Split selected at the playhead | Cuts every selected clip the playhead lies inside (<kbd>Ctrl</kbd>+<kbd>E</kbd>) |
| Make unique | Gives a pattern clip its own copy of the pattern, so editing it leaves the others alone |
| Group, Ungroup | With two or more clips selected: they then move, mute and delete as one while **Options ▸ Enable groups** is on |
| Consolidate selected clips to audio… | Bounces the clip, or the selected clips, in place: see below |
| Select all of this source | Selects every clip of the same pattern or sound |

### Consolidating clips to audio

**Consolidate selected clips to audio…** opens a small dialog, then renders the pattern and audio
clips you selected, from the start of the first to the end of the last, into one WAV in the
project's `recordings` folder (`Consolidated 1.wav`, `Consolidated 2.wav`…) and puts one audio clip
in their place, on the topmost of their tracks.

| Setting | What it does |
|---|---|
| Tail (seconds) | How long the render goes on past the last clip while something still rings (a reverb, a delay). 0 stops at the end of the last clip. The new clip is as much longer as the tail turned out to be |
| Through effects | On: the sound goes through the channels and their mixer tracks, effects included. Off: the mixer tracks' effects and levels are left out, and the new clip is routed to the mixer track the clips played through (when they shared one), so the effects still apply and can still be changed |

The master's effects and level are never in the audio: the new clip plays through the master like
everything else.

It renders in the background (the strip in the corner shows it; see
[Files](files.md#renders-in-the-background)) and the clips are swapped, as one undo step, when it is
done. If you move, change or delete one of them in the meantime, the playlist is left as it is and
the audio is kept in the folder: the notice says so. Undo brings the clips back; the WAV stays on
disk.

The command `playlist.consolidate` also takes a `track` with a `start` and an `end` instead of
clips; `effects` and `tail` are the dialog's two settings.

## Audio clips

An audio clip is drawn with its waveform. Make one by dragging a sound from the
[browser](browser.md) onto the grid, by **File ▸ Import ▸ Audio file…**, by recording (see
[Recording](recording.md)) or by rendering a pattern (**Patterns ▸ Quick render as audio clip**).
Each one plays a sampler channel that is added to the rack.

![The menu of an audio clip](images/playlist-audio-clip-menu.png)

Its menu adds:

| Item | What it does |
|---|---|
| Edit sample… | Opens the [audio editor](audio-editor.md) |
| Reverse / Play forwards | |
| Gain | The clip's own level |
| Remove fades | |
| Fade curve | Straight, equal power or S-curve, for both fades |
| Crossfade | Fades the clip into its neighbours: see [Crossfades](#crossfades) |
| Pitch and stretch… | The clip's own transpose (±24 semitones), fine pitch (±100 cents) and stretch (0.25 to 4 times as long) |
| Fit to bars… | Stretches the clip to last that many bars |
| Reset stretch | Back to the sample's own length |
| Chop at transients… | Cuts the clip at the hits of its sample. Sensitivity sets how faint a hit still cuts |
| Strip silence… | Takes the silent stretches out and leaves what sounds as clips of its own. Threshold is the level below which it counts as silence; the shortest silence is in milliseconds |

Chopping and stripping silence are each one undo step, and need a clip that plays forwards.

### Handles on an audio clip

| Handle | What it does |
|---|---|
| White square at each top corner | Drag along the clip to set the fade in and the fade out. <kbd>Alt</kbd>+drag up bends the fade to equal power, down to an S-curve, back level to a straight line |
| Orange square in the middle | The clip's gain: drag down for quieter, up for louder. The level shows over the handle and in the clip's name; a line across the clip shows a gain that is not 0 dB. Double-click for 0 dB |
| The clip's end, with <kbd>Shift</kbd> | Stretches the clip: it plays what it played, slower or faster, at the same pitch. Without <kbd>Shift</kbd> the end uncovers more of the sample, as for any clip |
| Inside the clip, with <kbd>Ctrl</kbd>+<kbd>Alt</kbd> | Slides what the clip plays under it, without moving the clip. It stops where the sample starts and ends |

The fade and gain handles sit in the upper half of the clip: take hold of an edge below them.

### Crossfades

When two audio clips of the same sound overlap on a track, **Crossfade** (or
<kbd>Ctrl</kbd>+<kbd>F</kbd> with one or both selected) sets the fade out of the first and the fade
in of the second to the length of the overlap. The two fades show as an X over the overlap.

- Two clips that only meet are first made to overlap by a sixteenth: the first plays on and the
  second starts earlier, each as far as its sample has audio there. If neither has any, nothing is
  crossed over.
- The crossfade is equal power, which keeps two different sounds as loud across it. For two clips
  that play the very same audio, choose **Fade curve ▸ Straight** or **S-curve** afterwards: those
  add up to the sound as it was.

### Stretch and pitch

- A clip's **stretch** makes it longer or shorter at the same pitch. The stretched audio is made in
  the background the first time; until it is ready the clip plays unstretched. The quality is the
  sampler's **Stretch quality** (Tonal or Rhythmic).
- A clip's **pitch** on an unstretched clip plays the sample faster or slower, so what the clip
  plays gets shorter or longer. On a stretched clip the pitch changes and the length stays. To
  repitch without changing the length, set the stretch to something other than 1 (1.01 will do).

## Tracks

Double-click a track's name to rename it. Right-click it, or click its menu key (**…**), for its menu.

**Height**: <kbd>Alt</kbd>+wheel over a track's header (or over the grid) makes it 6 points taller
or shorter a notch, from 16 to 280 points (48 to start with); <kbd>Alt</kbd>+<kbd>Shift</kbd>+wheel
does it to every track. One turn of the wheel is one step to undo. Under 40 points a track keeps
only its name and mute light; arm it for recording from its menu.

| Item | What it does |
|---|---|
| Rename…, Color… | |
| Mute, Solo | Solo mutes every other track; again brings them back. The light beside the name does the same: click to mute, right-click to solo |
| Arm for recording | Audio takes land on it, as the record-arm light does |
| Lock to content | The track then takes only clips of what it already holds; a padlock shows on it |
| Freeze to audio / Unfreeze | Plays the track's clips as one rendered audio clip, and brings them back: see below |
| Insert track above, Delete track, Move up, Move down | Clips move with their track |
| Height | Small (24), normal (48) or large (80 points); <kbd>Alt</kbd>+wheel gives any other |

### Freezing a track

**Freeze to audio** renders the track's pattern and audio clips through their channels and mixer
effects (not the master's) into `Frozen 1.wav` in the `recordings` folder and plays that file in
their place, as one audio clip named "(frozen)". It renders in the background, like a consolidate.
Use it to save processor load on a finished track.

- The original clips stay in the project, muted and hidden behind the frozen clip. They are saved
  with the project, so **Unfreeze** brings them back after a save and reload too, not only by undo.
- **Unfreeze** removes the frozen clip and its channel and unmutes the originals. The WAV stays on
  disk.
- Clips that were muted when you froze the track are left alone.
- While a track is frozen, edits to its channels and effects are not heard on it until you unfreeze
  and freeze again.

## The ruler

- Click or drag to move the song position.
- <kbd>Ctrl</kbd>+drag sets the **loop region**: in song mode, playback loops over it.
  <kbd>Ctrl</kbd>+click clears it.
- <kbd>Shift</kbd>+drag makes a **time selection**. <kbd>Shift</kbd>+click clears it.
- Right-click outside a time selection adds a **time marker** there. <kbd>Alt</kbd>+<kbd>T</kbd> adds
  one at the playhead. <kbd>Alt</kbd>+<kbd>Right</kbd> and <kbd>Alt</kbd>+<kbd>Left</kbd> jump to
  the next and the previous marker.

### Time markers

While the song has markers, a lane under the ruler shows each as a tab in the colour of what it
does, with a line down the grid. Click a tab to jump to it, drag it to move the marker (on the
grid; <kbd>Alt</kbd>: off it; the whole drag is one step to undo), double-click it to rename it,
right-click it for its menu.

### What a marker does

Right-click a marker to choose what it does in song mode, or to delete it.

![The right-click menu of a time marker](images/marker-menu.png)

| Kind | Colour | What it does |
|---|---|---|
| Marker | Accent | Names a place |
| Loop back from here | Green | Playback that reaches it goes back to the marker before it, or to the start of the song |
| End the song here | Red | The song ends here: playback wraps or stops, and an export is this long |
| Jump to another marker | Blue | Playback goes on at the marker you pick in its submenu, or at the start of the song. Moving that marker takes the jump with it |
| Pause here | Amber | Playback stops on the marker; Play goes on from it |
| Stop here | Salmon | Playback stops and goes back to the start, as Stop does |
| Start recording | Pink | Record turns on as the song passes it |
| Skip to the next marker | Teal | Playback passes over what lies between it and the next marker |

The song acts on a marker it reaches by playing, not on one it starts or lands on, so Play from a
pause marker plays on. An export plays the song through once: it passes over pause and recording
markers, and each jump marker jumps once, so a jump back repeats a section once and still ends.

**Quantise jumps** in the same menu makes every jump wait for the next beat, bar, 2 or 4 bars: a
jump marker's, and one you ask for while the song plays (a click on the ruler or a marker, or
<kbd>Alt</kbd>+<kbd>Right</kbd>). With **None** a jump is made at once. It is kept with the project.

- A loop region you set on the ruler wins over loop markers.
- With several loop markers, the next one after the playhead counts. Move the playhead past a loop
  marker to play what follows it.

## Arrangements

A project can hold several arrangements of its song: a full mix, a radio edit, a sketch. Each has
its own playlist tracks, clips and markers; the patterns, channels, automation clips and mixer are
the same in all of them. The playlist shows one, and song mode plays and exports that one.

Click **ARR** in the tool strip for the list: pick one to show it, or **New arrangement** (an empty
one), **Clone** (a copy of the one shown), **Move up**, **Move down**, **Delete** and **Rename…**.
Each is one step to undo. A pattern, channel or automation clip you delete goes from every
arrangement; a project keeps one arrangement at least, and one from before there were several
opens as one.

## Tempo and time signature

A song can change its time signature and its tempo as it goes. **BPM** in the tool strip shows a
lane under the ruler for both.

![The tempo and signature lane under the ruler, with three signature changes, the tempo curve and the lane's menu](images/tempo-lane.png)

- The **line** is the tempo along the song: the project's tempo, and the curve of a tempo
  automation clip where one lies. The tempo and the signature at the playhead are written at the
  left.
- Each **flag** is a change of time signature. The first one, at the start, is the project's own
  signature (**Patterns ▸ Set time signature**).

| To | Do this |
|---|---|
| Add a signature change | Right-click the lane, **Add signature change here…**, and type it (`3/4`, `7/8`). It goes to the nearest bar line |
| Move a signature change | Drag its flag. It moves by whole bars, and stops before the next change |
| Type another signature for it | Double-click its flag, or right-click it and choose **Change…** |
| Delete a signature change | Right-click its flag, **Delete** |
| Add a tempo change | Right-click the lane, **Add tempo change here**: a point on the tempo clip's curve, on the beat you clicked |
| Draw the tempo curve | Right-click the lane, **Edit tempo curve…**: the tempo clip opens in the [automation editor](automation.md) |

From a signature change on, the ruler numbers the bars of the new signature, the grid shows its
beats, clips snap to them, the transport counts in them and the metronome clicks them (and counts
in a bar of the signature at the playhead).

- A signature has 1 to 32 beats of a whole, half, quarter, eighth, sixteenth or thirty-second note.
- A change always lies on a bar line. When you move, change or delete one, or change the project's
  signature, the bars after it are other bars: each later change stays where it is if that is
  still a bar line, and else moves on to the next one.
- With no tempo clip in the playlist, the first tempo change makes one over the whole song, on a
  free track. A tempo change past the end of the tempo clip is refused: lengthen the clip first.
- A new tempo point is joined to the one before it by a straight line. For a sudden change, give
  the point before it the mode **Hold** in the automation editor.
- **Patterns are written in the project's own signature**, wherever their clips lie. The channel
  rack's beats and the piano roll's bars follow that signature, not the changes along the song.
- With the lane hidden, a signature change shows in the marker lane as a marker named after it.
- Cutting, deleting or inserting time moves the signature changes after it like the markers they
  are; one that lands inside a bar moves on to the next bar line.

## Time selection

Right-click the selected stretch of the ruler.

![The menu of a time selection](images/playlist-time-menu.png)

| Item | What it does |
|---|---|
| Cut, Copy | Takes everything in the stretch, on every track. Cut closes the gap. Clips across its edges are cut there |
| Paste | Inserts what was copied at the start of the selection; what follows moves later |
| Delete | Removes the stretch and closes the gap |
| Insert silence | Opens a gap as long as the selection; clips across its start are cut there |
| Loop | Makes the selection the loop region |
| Select clips | Selects the clips inside it |
| Zoom | Zooms to it |
| Deselect | |

## From the keyboard

With the keyboard on the grid, a cursor a snap step wide stands on one track. The arrows move it
(<kbd>Ctrl</kbd>+<kbd>←</kbd> <kbd>→</kbd>: a bar), <kbd>Enter</kbd> or <kbd>Insert</kbd> places
the selected pattern (or the automation clip picked in the list) there, <kbd>Delete</kbd> removes
the clip under it, <kbd>Shift</kbd>+arrows select, <kbd>Alt</kbd>+arrows move the selection and
<kbd>+</kbd> and <kbd>−</kbd> make it longer or shorter. The full table is under
[Keyboard and screen readers](interface.md#keyboard-and-screen-readers).

## Known limits

- No track grouping, and no folding of tracks.
- A clip cut inside one of its fades (split, slice, chop, a cut of time) shares the fade between
  the two parts: the part that keeps the clip's end keeps the whole fade and stops where the fade
  had got to, and the other part fades over what was left of it, to or from silence. So the level
  dips at the cut instead of running on; drag the fade handles of the two parts to taste.
- From the keyboard a clip is placed, moved, lengthened and removed; fades, gain, stretch and the
  points of an automation clip are the pointer's (or the clip menu's and the automation editor's).
- A frozen clip stops at the end of the track's last clip unless the command is given a `tail`
  (`playlist.freezeTrack`); the track menu freezes without one.
- Moving or deleting a frozen clip does not move or delete the hidden clips behind it.
- A stretched clip does not follow a tempo automation clip: it keeps the length it has at the
  project tempo.
- Each change of a clip's stretch rounds its start in the sample and its fades to a tick.
- Chop and Strip silence do not count in the sampler's own pitch or tempo-following stretch.
- Crossfades, stretch and pitch were checked by measuring rendered audio, not by ear.
- Automation clips are not consolidated; the automation that plays over the stretch is in the audio.
- Automation clips are covered in [Automation](automation.md).
- A new marker is named "Marker 1", "Marker 2" and so on.
- If the song wraps round by itself past its last loop marker, the first loop marker takes effect
  again only after the next edit or transport command.
