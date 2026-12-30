# The `.songproj` bundle, format version 1

Implemented by `crates/tonewood-project`; the field-by-field definition is
[`model.rs`](../crates/tonewood-project/src/model.rs).

```
Name.songproj/
  project.json           the song (pretty JSON, fixed field order)
  Audio/                 Broadcast WAV takes; only ever added to
  journal/edits.log      edits since project.json was last written
  journal/history.json   undo and redo steps
  .lock                  held by the one process writing
```

`journal/` may be deleted, losing the undo history and any edit not yet in
`project.json` (there are none after the song is closed). To track a song in
git, commit `project.json` and ignore `journal/` and `.lock`.

## project.json

```json
{ "format_version": 1, "journal_seq": 12, "next_id": 40, "song": { ... } }
```

`song` holds `title`, `key`, `tempo_milli_bpm`, `time_signature`,
`active_arrangement`, an optional `studio_room` and these lists: `parts` (each with its `lanes`),
`sections`, `arrangements`, `takes`, `clips`, `lines` (chords and lyrics),
`mix_snapshots`, `snapshot_assignments`, `adjustments` and `curves`.

- Every object has an integer `id`, unique in the song and never reused.
- There are no floating-point numbers. Musical time is in ticks, 960 per
  quarter note; audio time is in frames; levels and gains are in hundredths of
  a dB; pan is -1000 to 1000; distance and blend are 0 to 1000.
- `studio_room` is `barn` (also when absent), `booth` or `plate`. Any other
  name is kept, for a newer version that has such a room.
- A part's `make_room`, left out when empty, lists what it steps back for:
  `{ "for": id, "band": "vocal", "amount": 350 }`. `for` is another part or a
  lane of one, `band` is `vocal` or `kick`, and `amount` is 0 to 600
  thousandths. A pair of `for` and `band` appears once per part. An unknown
  band is kept. `for` may name something that is gone, as a version without
  this field can remove it; such an entry does nothing.
- `tempo_milli_bpm` is thousandths of a **quarter note** per minute, whatever
  the time signature, from 20000 to 400000.
- A position is `{ "section": id, "tick": n }`, or without `section` it counts
  from the start of the song. A negative tick in a section is a pickup.
- An arrangement's `order` lists section ids, each at most once. Arrangements
  share sections, clips and words. Each owns its order, `fade_out`
  (measured back from its end), snapshot assignments, adjustments and curves.
- Take paths are exactly `Audio/<file name>`. Links, `..` and absolute paths
  are refused.
- `mix_snapshots`, `snapshot_assignments`, `adjustments` and `curves` change
  the mix over the song; see [Changes over the song](#changes-over-the-song).
  Each value has a `target`, `{ "owner": id, "control": "level" }`, whose
  `owner` is a part or a lane, or is left out for the master. Any control name
  is kept.

## Tempo and signatures

A section has a length in ticks and may override the song's `time_signature`.
It may also carry two lists, both left out when empty:

```json
"tempo": [
  { "tick": 23040, "milli_bpm": 120000, "bend": -500 },
  { "tick": 30720, "milli_bpm": 90000 }
],
"signatures": [ { "tick": 7680, "beats": 2, "unit": 4 } ]
```

Ticks count from the section's start, so both move and are copied with it.
Each list is in tick order with no tick twice.

- **Tempo points** lie from 0 to the section's length (a point at the length is
  where a curve arrives as the section ends). Without `bend` the tempo holds
  until the next point. With it the tempo moves to the next point's: with `u`
  from 0 to 1 across the segment and `k = bend / 1000`,
  `from + (to - from) * u * (1 + k * (1 - u))`, a quadratic Bezier over ticks.
  0 is a straight line; positive moves early, negative late. `bend` runs from
  -1000 to 1000 and does nothing on the last point.
- Before a section's first point its tempo applies; after the last it holds. A
  section with no points plays at the song tempo. Nothing carries into the next
  section.
- **Signature changes** are inside the section (not at 0 or its end), each on a
  bar line of the signature before it, and start a new bar. So one 2/4 bar is a
  change to 2/4 and another back.
- Every section starts a new bar, so a short last bar is legal.
- An edit that would leave a point outside its section, or a change off its bar
  lines, is refused; move or remove it first. That includes changing the song's
  signature under a section that has changes.

Audio is not stretched: a tempo change moves where clips start, and they play
as recorded.

Audio time is worked out by
[`tempo_map.rs`](../crates/tonewood-dsp/src/tempo_map.rs), which documents how
curves are integrated.

## How a song plays

`crates/tonewood-playback` plays the active arrangement.

**Which clips, and when.** A clip placed in a section plays if the section is
in the arrangement; a clip counted from the song start always does. It starts
on the timeline's sample for its position and plays `length_frames` of its
take from `source_offset_frames`, unstretched, even past its section's end. A
pickup before the song starts at a negative frame. There is no resampling:
every take that plays must be at the playback rate. A mono take feeds both
sides; of more than two channels the first two play.

**Sources.** Each lane is a source, and so are a part's clips without a lane.
Clips of one source that overlap are added together.

**Gains**, in the order applied:

| Value | Linear gain |
| --- | --- |
| clip `gain_centi_db` | `10^(value / 2000)` |
| clip fades | `sqrt(s)`, `s = x * x * (3 - 2x)` |
| lane `blend` | `blend / 500` (500 unity, 0 silent, 1000 +6 dB) |
| part `level_centi_db` | `10^(value / 2000)`; -12000 is silence |
| part `pan`, `p = pan / 1000` | left `sqrt(1 - p)`, right `sqrt(1 + p)` |
| part `distance`, `d = distance / 1000` | direct `10^(-9d / 20)`, room `d` |

For a fade-in `x` runs from 0 on the clip's first frame to 1 at
`fade_in_frames`; for a fade-out it is the frames left in the clip over
`fade_out_frames`. So a fade-out under a fade-in of the same length keeps
constant power. A lane pair set by one slider, such as DI/amp, stores `a` and
`1000 - a`. Pan is constant power and exactly unity at the centre, +3 dB on
the near side at either end. Mute wins over solo, and with any part soloed the
others are silent. Lanes are summed into their part and parts into the master,
both at 64 bits; there is no limiter.

**Making room.** While what an entry of `make_room` is for is heard in the
band, the part is turned down there, before its level, pan and distance: by
`amount` at the centre of the band (600 is 8 dB) and less towards its edges
(there 600 is 2.4 dB). The bands are 1 to 3.5 kHz for `vocal` and 50 to 110 Hz
for `kick`. Left and right are turned down alike, with no delay. How far depends on the level of the other
sound within the band, after its clip gain, fades and blend but before its
part's fader, so moving that fader does not change it; muted, not soloed or
at -12000 it gets no room. Two parts may make room for each other, as each is
listened to before its own cuts. At 0, or once the other sound has been quiet
for a while, the part is left exactly as is. The levels and times are defined
by [`carve.rs`](../crates/tonewood-dsp/src/carve.rs) and may be retuned.

**Studio room and distance.** The song has one room. Each part sends it its
sound after level, pan, mute and solo, times `d`; what comes back is added to
the master. At distance 0 nothing is sent and the part is left exactly as is;
at 1000 its direct sound is 9 dB down. The direct sound is never delayed. What
the parts send is filtered together on its way in, 24 dB/octave below 180 Hz
and 12 dB/octave above 5 kHz, to keep mud and sibilance out of the room. The
rooms and their exact sound are defined by
[`studio_room.rs`](../crates/tonewood-dsp/src/studio_room.rs) and may be
retuned. Changing the room lets the old one ring out. The room goes on ringing
through edits, but is empty after a stop or a locate. A render goes on after
the last clip of a part with any distance until the room has died away. A room
this version does not know is played as `barn`, and playback says so.

**Play, stop and locate** fade over 10 ms, so they do not click. Play starts
once the disk side is ready and fades in. Stop, and a locate while sounding,
fade out over the audio that follows the playhead, but the reported position
does not move with that fade: it stays where playback stopped, or shows the new
place at once. A render has no such fades.

**Audio that cannot be played** (missing, unreadable, shorter than its take,
or changed since the song was read) leaves its clip silent, is reported, and
does not stop playback. Before a render this is an error unless
`--allow-missing`.

### Changes over the song

These controls can change while the song plays, by the rule of spec Section
8.1:

| `owner` | `control` | Range | Unit |
| --- | --- | --- | --- |
| part | `level` | -12000 to 1200 | hundredths of a dB |
| part | `pan` | -1000 to 1000 | as `pan` |
| part | `distance` | 0 to 1000 | as `distance` |
| part | `mute` | 0 or 1 | a switch: 1 is muted |
| lane | `blend` | 0 to 1000 | as `blend` |

Values outside a range are kept in the file and limited when played. Any other
control, or one of the master, is kept and left out, and playback says so.
That includes the studio room, solo and the amounts of `make_room`.

**The rule.** In each section a control starts from the value in the mix
snapshot assigned to the section, or from the song's own where there is no
snapshot or it does not list the control. A curve for the control replaces
that. The section's adjustment is added, and the sum is limited to the range.
For a switch the adjustment is the setting itself. What comes before the first
section belongs to the first, and what comes after the last to the last. With
no sections there are only curves counted from the start of the song.

**Curves.** A curve is straight lines between its points, in the control's own
units (so dB for a level) and even in musical time, whatever the tempo does.
Before the first point it stays at that point's value and after the last at
that one's. So it covers all of its section, or all of the song if it counts
from the song's start. A section's own curve wins over one across the song.
Points of a section's curve may lie outside the section; they shape the line up
to its edge and are not heard beyond it. Two points on one tick are a jump. For
a switch every point is one, to 1 for any value but 0. Points are only joined
by straight lines; a curve with fields this version does not know is played
without them, and playback says so.

**Where the value changes at once**, from section to section or at a jump, it
moves during the 50 ms before and arrives on the frame of the downbeat, or of
the point: `from + (to - from) * s`, `s = x * x * (3 - 2x)`, both sides
followed as if the other were not there. A switch takes 10 ms, its gain moving
the same way. Two such changes closer together than that share the time there
is. Nothing ramps where the value stays the same. The format has no length of
its own for a section's ramp yet.

An edit while playing takes 5 ms (time constant) to reach the new course. A
part that is muted or at -12000 for a while is made no room for meanwhile. A
song without any of these plays as it did before they were evaluated, bit for
bit.

**Fade-out.** `fade_out` runs from `start_ticks_before_end` to
`end_ticks_before_end`, both counted back from the end of the last section. It
is applied to the whole mix, after everything else including the limiter of
`project render`. With `x` from 0 to 1 over its time in seconds the gain is

- `linear`: `1 - x`
- `exponential`: `(10^(-3x) - 0.001) / 0.999`, even in dB for most of the way.

Any other shape is kept and played as `linear`, and playback says so. A fade
shorter than 10 ms starts early enough to last that long. From its end on there
is exact silence, so a render stops there, and the loudness a render reports is
that of the faded song. An arrangement without sections has no end to count
from: its fade-out is not applied.

## Compatibility

Fields this version does not know are kept, on every object, through load,
edit and save. Numbers in them are kept if they fit a 64-bit integer or float.
A larger `format_version` (or journal or history version) is refused and
nothing is written. A change that an old reader could damage, such as a new
rule about ids it does not know, needs a new format version.

## Saving

Each edit appends one line to `journal/edits.log`: a CRC-32 in hex, a space and
a JSON record with a sequence number and the objects before and after. The
edit is **saved** once that line is synced (`F_FULLFSYNC` on macOS). The first
line names the format and the `project.json` the records follow.

A checkpoint (on close, on recovery and every 1000 records or 4 MiB) writes
`history.json`, `project.json` (with the last sequence it includes) and an
empty journal to temporary files and syncs them, then renames them into place
in that order. Running out of space therefore replaces nothing, and replaying
skips records `project.json` already includes, so a crash at any point is safe.

Opening drops an unfinished last record. Damage anywhere else, or a journal or
history that does not match `project.json`, is reported; everything before it
is kept and the file is preserved as `<name>.damaged-<n>`.

The history also starts afresh, and says so, if a replayed undo, redo or drag
update does not follow from it (an earlier part is missing), or if an undo or
redo step no longer fits the song. The song itself is not affected.
