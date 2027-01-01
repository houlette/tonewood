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
`active_arrangement`, an optional `studio_room`, an optional `capo` and these lists: `parts` (each with its `lanes`),
`sections`, `arrangements`, `takes`, `clips`, `lines` (chords and lyrics),
`mix_snapshots`, `snapshot_assignments`, `adjustments`, `curves` and, left out
when empty, `note_clips`.

- Every object has an integer `id`, unique in the song and never reused.
- There are no floating-point numbers. Musical time is in ticks, 960 per
  quarter note; audio time is in frames; levels and gains are in hundredths of
  a dB; pan is -1000 to 1000; distance and blend are 0 to 1000.
- `studio_room` is `barn` (also when absent), `booth` or `plate`. Any other
  name is kept, for a newer version that has such a room.
- `capo`, left out without one, is the fret of the capo that chords are shown
  for. The chords in `lines` are as they sound.
- A part's `make_room`, left out when empty, lists what it steps back for:
  `{ "for": id, "band": "vocal", "amount": 350 }`. `for` is another part or a
  lane of one, `band` is `vocal` or `kick`, and `amount` is 0 to 600
  thousandths. A pair of `for` and `band` appears once per part. An unknown
  band is kept. `for` may name something that is gone, as a version without
  this field can remove it; such an entry does nothing.
- A lane may have a `voice`, what it is in a vocal stack: `lead`, `double`,
  `high`, `mid` or `low`. An unknown one is kept. It may have a `pan` within its
  part, in the part's units; left out, its voice decides (see
  [How a song plays](#how-a-song-plays)).
- A lane may be `turned_over`, `true` or left out, and have `shift_frames`,
  -9600 to 9600 or left out for 0. Both line up two microphones of one
  performance.
- A part or lane may have `effects`, left out when empty; see
  [Effects](#effects).
- A part or lane may have an `instrument`; see
  [Notes and instruments](#notes-and-instruments).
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

## Effects

`effects` lists what the sound of the part or lane goes through, first to last,
at most 16:

```json
"effects": [
  { "id": 41, "kind": "compressor", "blend": 1000,
    "settings": { "character": "opto", "threshold_centi_db": -2400 } },
  { "id": 42, "kind": "eq", "blend": 1000,
    "bands": [ { "on": true, "shape": "low_cut", "frequency_centi_hz": 8000 } ] }
]
```

`blend` is how much of the effect there is, from 0 to 1000; the rest is the
sound that went in. `bypass` is `true` for one that is switched off, and left
out otherwise. An EQ has `bands`, up to 12, instead of `settings`.

The kinds and their settings, with ranges and what each is when left out (new
effects are written with all of them):

| Kind | Setting | Range | Left out |
| --- | --- | --- | --- |
| `eq`, per band | `on` | `true`, `false` | `false` |
| | `shape` | `bell`, `low_shelf`, `high_shelf`, `tilt`, `notch`, `low_cut`, `high_cut` | `bell` |
| | `slope_db_per_octave` (cuts) | 12 to 96, used in steps of 12 | 12 |
| | `placement` | `stereo`, `mid`, `side` | `stereo` |
| | `frequency_centi_hz` | 1000 to 2000000 | 100000 |
| | `gain_centi_db` | -3000 to 3000 | 0 |
| | `q` | 100 to 40000 | 707 |
| | `range_centi_db` (0 is not dynamic) | -3000 to 3000 | 0 |
| | `threshold_centi_db` | -9000 to 1200 | 0 |
| | `ratio` | 1000 to 100000 | 2000 |
| | `attack_us` | 100 to 1000000 | 10000 |
| | `release_us` | 1000 to 5000000 | 100000 |
| `compressor` | `character` | `vca`, `fet`, `opto`, `bus_glue` | `vca` |
| | `threshold_centi_db` | -6000 to 0 | -2000 |
| | `ratio` | 1000 to 100000 | 4000 |
| | `attack_us` | 20 to 300000 | 5000 |
| | `release_us` | 5000 to 3000000 | 100000 |
| | `makeup_centi_db` | -2400 to 2400 | 0 |
| | `key_low_cut_centi_hz` | 1000 to 50000 | 1000 |
| `de_esser` | `frequency_centi_hz` | 200000 to 1200000 | 500000 |
| | `threshold_centi_db` | -4000 to 0 | -800 |
| | `most_centi_db` | 0 to 2400 | 800 |
| `saturation` | `character` | `tape`, `tube` | `tape` |
| | `drive_centi_db` | 0 to 2400 | 600 |
| | `output_centi_db` | -2400 to 2400 | 0 |
| `delay` | `note` | `free`, `half`, `quarter`, `eighth`, `sixteenth` | `eighth` |
| | `feel` | `straight`, `dotted`, `triplet` | `dotted` |
| | `time_us` (`free` only) | 1000 to 2000000 | 500000 |
| | `feedback` | 0 to 950 | 350 |
| | `low_cut_centi_hz` | 2000 to 100000 | 15000 |
| | `high_cut_centi_hz` | 100000 to 1600000 | 500000 |
| | `ping_pong` | `true`, `false` | `false` |
| | `duck_centi_db` | 0 to 2400 | 900 |
| | `duck_threshold_centi_db` | -6000 to 0 | -3600 |
| | `duck_release_us` | 20000 to 2000000 | 250000 |
| `reverb` | `space` | `room`, `plate`, `hall`, `spring` | `plate` |
| | `decay_ms` | 200 to 10000 | 1800 |
| | `predelay_us` | 0 to 200000 | 10000 |
| | `damping_centi_hz` | 100000 to 1600000 | 600000 |
| | `low_cut_centi_hz` | 2000 to 100000 | 15000 |
| `drum_gate` | `threshold_centi_db` | -8000 to 0 | -3000 |
| | `hysteresis_centi_db` | 0 to 2400 | 600 |
| | `ratio` | 1000 to 100000 | 100000 |
| | `most_centi_db` | 0 to 9000 | 4000 |
| | `attack_us` | 20 to 100000 | 100 |
| | `hold_us` | 0 to 2000000 | 50000 |
| | `release_us` | 5000 to 3000000 | 100000 |
| | `key_low_cut_centi_hz` | 1000 to 1000000 | 1000 |
| | `key_high_cut_centi_hz` | 10000 to 2000000 | 2000000 |
| `transient_shaper` | `attack_centi_db` | -2400 to 2400 | 0 |
| | `sustain_centi_db` | -2400 to 2400 | 0 |
| | `attack_us` | 1000 to 200000 | 20000 |
| | `sustain_us` | 20000 to 3000000 | 300000 |
| | `output_centi_db` | -2400 to 2400 | 0 |
| `amp` | `character` | `clean`, `crunch`, `lead`, `bass` | `clean` |
| | `gain` | 0 to 10000 | 4000 |
| | `bass_centi_db`, `mid_centi_db`, `treble_centi_db` | -1200 to 1200 | 0 |
| | `output_centi_db` | -2400 to 2400 | 0 |
| `chorus`, `phaser`, `tremolo` | `note` | `free`, `half`, `quarter`, `eighth`, `sixteenth` | `free` |
| | `feel` | `straight`, `dotted`, `triplet` | `straight` |
| | `rate_milli_hz` (`free` only) | 50 to 12000 | 600, 400, 5000 |
| | `depth` | 0 to 1000 | 500, 600, 500 |
| | `width` | 0 to 1000 | 500, 0, 0 |
| `phaser` also | `feedback` | 0 to 900 | 300 |
| `tremolo` also | `shape` | 0 to 1000 | 0 |
| `gain` | `gain_centi_db` | -6000 to 2400 | 0 |
| | `trim_left_centi_db`, `trim_right_centi_db` | -1200 to 1200 | 0 |
| | `invert_left`, `invert_right` | `true`, `false` | `false` |

Numbers without a unit in their name are in thousandths, so a `ratio` of 4000
is 4 to 1. A number outside its range is not valid. An unknown kind, setting or
name of a choice is kept, and playback says so: the effect is left out, or the
setting played as if it were not there.

The kinds from `drum_gate` on were added later; a version from before them leaves
them out as unknown kinds.

A version from before `effects` keeps the field like any other it does not
know, and plays without it. It cannot use an id twice either, as `next_id` is
in the file. So this field needed no new format version.

## Notes and instruments

`note_clips` places notes on the timeline, for a part or one of its lanes:

```json
"note_clips": [
  { "id": 43, "part": 3, "lane": 12, "at": { "section": 20, "tick": 0 },
    "length_ticks": 3840,
    "notes": [ { "tick": 0, "length_ticks": 960, "key": 60, "velocity": 100 } ],
    "controls": [ { "tick": 0, "controller": 64, "value": 127 } ] }
]
```

Ticks in `notes` and `controls` count from the start of the clip and are not
negative. `length_ticks` is 1 or more, `key` is 0 to 127 with 60 as middle C,
`velocity` is 1 to 127, and `controller` and its `value` are 0 to 127, as in
MIDI. Notes may be in any order; `controls`, left out when empty, are in the
order of their ticks. `part`, `lane` and the section of `at` may name something
that is gone, as a version without `note_clips` can remove it; such a clip
plays nothing.

Moving, copying, shortening or removing a section cuts the note clips that cross
its edges, as it does recordings. Each note goes with the section it is struck
in; one struck less than a 32nd note before the bar line was meant for it, and
goes with the next. Two optional fields record a cut:

- `piece` on a clip, `{ "of": 43, "tick": 3840 }`, says which clip it was cut
  from and where in that one it starts. Clip `of` need not exist any more.
- `"tied": true` on a note marks the rest of one that is held for at least a
  quarter note past the cut. The note before the cut keeps its whole length,
  though its clip ends sooner.

The later piece starts with the pedals and wheels as they were at the cut. A
version without these fields keeps them, and strikes tied notes again.

`instrument`, on a part or lane, is what plays them:

```json
"instrument": { "kind": "electric_piano", "settings": { "model": "reed" } }
```

A new one is written with all of its settings. The presets of the synth are
only places to start from, and the song does not say which it was. What each
setting is when left out:

| Kind | Setting | Range | Left out |
| --- | --- | --- | --- |
| `organ` | `manual` | `upper`, `lower`, `pedals` | `upper` |
| | `upper` | 9 digits, each 0 to 8, as text | `"888000000"` |
| | `lower` | 9 digits, each 0 to 8, as text | `"888000000"` |
| | `pedals` | 2 digits, each 0 to 8, as text | `"80"` |
| | `percussion` | `true`, `false` | `false` |
| | `percussion_harmonic` | `second`, `third` | `second` |
| | `percussion_soft` | `true`, `false` | `false` |
| | `percussion_slow` | `true`, `false` | `false` |
| | `vibrato` | `off`, `v1`, `v2`, `v3`, `c1`, `c2`, `c3` | `off` |
| | `click` | 0 to 1000 | 700 |
| | `drive` | 0 to 1000 | 0 |
| | `rotary` | `true`, `false` | `true` |
| | `rotary_speed` | `slow`, `fast`, `brake` | `slow` |
| | `level_centi_db` | -6000 to 1200 | 0 |
| `electric_piano` | `model` | `tine`, `reed` | `tine` |
| | `bark` | 0 to 1000 | 500 |
| | `bell` | 0 to 1000 | 500 |
| | `tremolo` | 0 to 1000 | 0 |
| | `tremolo_milli_hz` | 50 to 12000 | 5000 |
| | `pan` | `true`, `false` | `true` |
| | `level_centi_db` | -6000 to 1200 | 0 |
| `synth` | `osc1_wave` | `analog`, `pulse`, `vocal`, `glass` | `analog` |
| | `osc1_position` | 0 to 1000 | 667 |
| | `osc1_level` | 0 to 1000 | 700 |
| | `osc1_semitones` | -36 to 36 | 0 |
| | `osc1_cents` | -100 to 100 | 0 |
| | `osc2_wave` | `analog`, `pulse`, `vocal`, `glass` | `analog` |
| | `osc2_position` | 0 to 1000 | 667 |
| | `osc2_level` | 0 to 1000 | 700 |
| | `osc2_semitones` | -36 to 36 | 0 |
| | `osc2_cents` | -100 to 100 | 7 |
| | `unison_voices` | 1 to 5 | 1 |
| | `detune_cents` | 0 to 100 | 12 |
| | `width` | 0 to 1000 | 800 |
| | `filter` | `low_24`, `low_12`, `band`, `high` | `low_24` |
| | `cutoff_centi_hz` | 2000 to 2000000 | 400000 |
| | `resonance` | 0 to 1000 | 100 |
| | `filter_envelope_centi_octaves` | -1000 to 1000 | 0 |
| | `filter_follow_keys` | 0 to 1000 | 500 |
| | `filter_velocity_centi_octaves` | 0 to 500 | 100 |
| | `filter_attack_us` | 1000 to 20000000 | 2000 |
| | `filter_decay_us` | 5000 to 60000000 | 800000 |
| | `filter_sustain` | 0 to 1000 | 0 |
| | `filter_release_us` | 5000 to 60000000 | 300000 |
| | `attack_us` | 1000 to 20000000 | 4000 |
| | `decay_us` | 5000 to 60000000 | 1000000 |
| | `sustain` | 0 to 1000 | 800 |
| | `release_us` | 5000 to 60000000 | 250000 |
| | `lfo_milli_hz` | 20 to 20000 | 5000 |
| | `lfo_cents` | 0 to 100 | 0 |
| | `lfo_centi_octaves` | 0 to 400 | 0 |
| | `lfo_position` | 0 to 1000 | 0 |
| | `velocity` | 0 to 1000 | 600 |
| | `level_centi_db` | -6000 to 1200 | 0 |
| `sampler` | `library` | a path from `/` on, or `""` | `""` |
| | `library_root` | a path from `/` on, or `""` | `""` |
| | `level_centi_db` | -6000 to 1200 | 0 |

Units, and values and kinds that are not known, are as for effects; the notes of
an unknown instrument are silent. The digits of the drawbars go from 16' to 1',
on the pedals 16' and 8'.

`library` is where the samples of a sampler are on this Mac: an SFZ file, or a
folder of WAV files. The song only links to them. They are not in its folder, so
a song that is moved to another Mac, or whose library is moved, plays those
notes in silence and says so until `library` is set again. `library_root` is for
a library that keeps its samples outside the folder of its SFZ file: the folder
that holds both. No file outside it is opened.

A version from before these fields keeps the notes and instruments in
`project.json`, and plays without them. Going from one to the other, either way,
such a song loses its undo history, and so do edits that were still only in the
journal; `project check` reports both, and the files are set aside. Close a song
properly before opening it in another version.

## Where a take was played

A take may have a `home`: the `part` it was recorded for, `at` which position,
and the `source_offset_frames` and `length_frames` of what lies there. It does
not play; clips do. It is what lets a take that no clip uses, or only in part,
be chosen again later. It is set when a take is recorded and has the same
position rules as a clip. A take without one, from before the field existed, is
taken to lie where a clip of it does.

When sections that a take was played over no longer follow one another, or one
is copied, `home` is where the first piece of it lies and `more_homes`, left out
when empty, where the others do, each in the form of a `home`. A version from
before this knows only the first piece.

Takes may share a file: when some bars are recorded over and over, each pass is
a take with a `home` of its own in the one recording. Such takes give the same
`frames`, `sample_rate` and `channels`, which are the file's. A version from
before this refuses to open a song that has them.

## Words and chords

A `line` of kind `lyric` is a piece of a phrase, sung from its position on, and
one of kind `chord` is a chord that sounds from its own. A lyric that begins
with a space goes on with the phrase before it; any other begins one, even if it
is empty, as before a line of chords only. So the lyrics of a phrase put
together are its words. How they are typed as text is described in
`crates/tonewood-project/src/words.rs`.

## How a song plays

`crates/tonewood-playback` plays the active arrangement.

**Which clips, and when.** A clip placed in a section plays if the section is
in the arrangement; a clip counted from the song start always does. It starts
on the timeline's sample for its position and plays `length_frames` of its
take from `source_offset_frames`, unstretched, even past its section's end. A
pickup before the song starts at a negative frame. A take at
another rate than the song is played at is converted. Its clips lie where they
would at the take's own rate, and all their frames, fades and a lane's
`shift_frames` are counted at that rate, so what meets there meets at any rate.
Only 44.1, 48, 88.2 and 96 kHz can be played. A mono take feeds both
sides; of more than two channels the first two play.

**Sources.** Each lane is a source, and so are a part's clips without a lane.
Clips of one source that overlap are added together, and so is what its
instrument plays.

**Notes.** A lane's notes are played by the lane's instrument, and those without
a lane by the part's. Without one they are silent, and playback says so. Where a
note clip plays, and when, is as for clips, but its notes follow the tempo. A
note sounds on the timeline's sample for its tick, on any instrument, plus what
time the instrument itself takes to speak. Notes at or after the clip's end are
not played, and what is held there is let go. Where two pieces of a clip that was
cut meet as they did in it, they play as if whole: nothing is let go between
them, and tied notes are not struck again. Elsewhere they are. All note clips of a source play
one instrument: a key that several notes hold is struck at the start of each and
let go when the last of them ends. In one sample, keys are let go first, then
pedals move, then keys are struck, and the hardest of several strikes of one key
counts.

Controller 64 is the sustain pedal of the electric piano, the synth and the
sampler, down from 64 up; each clip has its own, which is up at its end, and the sound is held
while any is down. On the organ, 64 and 1 set the speed of the rotary speaker,
fast from 64 up and slow below; the last one counts, also after its clip. Other
controllers, and keys that the instrument does not have, are kept and not
played, and playback says so.

Where everything has been let go and has had time to die away (0.1 s for the
organ, 0.5 s with drive; 0.8 s for the electric piano; 5/3 of `release_us` for
the synth, and 10 ms; as long as its keys can ring for the sampler, at most two
minutes), the instrument starts afresh with the next note, its wheels, rotors and
LFOs included. Only the round robins and chance of a sampler go on, by how many
keys were struck before. So playing from anywhere sounds the same as
playing through. The one exception is a live locate to more than 10 seconds, or
an edit made more than 60 seconds, into notes without such a rest: the
instrument then starts that much before, with the keys that are held struck
again.

A render goes on until the last note has died away.

**Gains**, in the order applied:

| Value | Linear gain |
| --- | --- |
| clip `gain_centi_db` | `10^(value / 2000)` |
| clip fades | `sqrt(s)`, `s = x * x * (3 - 2x)` |
| instrument `level_centi_db` | `10^(value / 2000)` |
| lane `effects` | not a gain: see below |
| lane `blend` | `blend / 500` (500 unity, 0 silent, 1000 +6 dB) |
| lane `pan`, its own or its voice's | as for a part |
| part `effects`, then making room | not a gain: see below |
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

**The vocal stack.** A lane with a `pan` is there. Without one, its `voice` puts
it somewhere within its part:

- Doubles go in pairs, in lane order: the first at -800, the second at 800. One
  left over stays in the middle.
- Two harmonies of the same kind are such a pair, at -500 and 500. Of what is
  left over, at most one of each kind, two go to -500 and 500 from the highest
  down, and with three the `mid` stays in the middle. One alone is in the middle.
- The lead, a lane without a voice and one with an unknown voice are in the
  middle.

Every lane with a voice counts, whether or not it has clips or a pan of its own.
These places are not stored, and may be retuned.

While a double or a harmony is recorded, playback can turn the other doubles and
harmonies of its part down by 9 dB for whoever is singing. The lead and the lane
itself stay as they are. That is never stored in the song, and not in a render
unless asked for.

**Lined-up lanes.** The clips of a lane with `shift_frames` play that many frames
later than their positions say, or earlier if negative, and those of a lane that
is `turned_over` with every sample negated. Both come before the lane's effects
and leave its notes alone. Neither moves the start of the song: of a clip pulled
to before it, that much is not heard.

**Effects.** A lane's effects work on the sum of its clips and notes, before its blend and pan; a
part's on the sum of its lanes and what is in none. Those that work late are fed
early by as much, so nothing is moved. Each is defined by its processor in
[`tonewood-dsp`](../crates/tonewood-dsp/src) and may be retuned. A delay set to
a note takes the tempo from the song's tempo map, looked up every 64 frames. The
wave of a chorus, phaser or tremolo set to a note is at its top at every multiple
of that note from the start of the song, also after a locate, in a loop and
through changes of tempo, where it glides over; a `free` one is at its top where
playback starts. The blend of an amp is with the direct sound of the same frames.
Effects go on sounding through edits, but are empty after a stop or a locate.
A render goes on after the last clip of a part or lane with a delay, reverb,
chorus or phaser until they have died away, muted or not; an echo with much feedback takes its
time. A song in which every effect is bypassed, or has a blend of 0, plays bit
for bit as without them.

An effect that is added to, or removed from, something that is playing fades;
one that is moved within its chain fades out where it was and in where it is
now.

**Making room.** While what an entry of `make_room` is for is heard in the
band, the part is turned down there, before its level, pan and distance: by
`amount` at the centre of the band (600 is 8 dB) and less towards its edges
(there 600 is 2.4 dB). The bands are 1 to 3.5 kHz for `vocal` and 50 to 110 Hz
for `kick`. Left and right are turned down alike, with no delay. How far
depends on the level of the other sound within the band, after its clip gain,
fades, effects, blend and lane pan but before its part's fader, so moving that fader does
not change it; muted, not soloed or at -12000 it gets no room. Two parts may make room for each other, as each is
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
the last clip of a part with any distance, and what its effects add to it,
until the room has died away. A room this version does not know is played as
`barn`, and playback says so.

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
That includes the studio room, solo, effects and the amounts of `make_room`.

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
