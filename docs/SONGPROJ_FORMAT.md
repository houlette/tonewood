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
`active_arrangement` and these lists: `parts` (each with its `lanes`),
`sections`, `arrangements`, `takes`, `clips`, `lines` (chords and lyrics),
`mix_snapshots`, `snapshot_assignments`, `adjustments` and `curves`.

- Every object has an integer `id`, unique in the song and never reused.
- There are no floating-point numbers. Musical time is in ticks, 960 per
  quarter note; audio time is in frames; levels and gains are in hundredths of
  a dB; pan is -1000 to 1000; distance and blend are 0 to 1000.
- A position is `{ "section": id, "tick": n }`, or without `section` it counts
  from the start of the song. A negative tick in a section is a pickup.
- An arrangement's `order` lists section ids, each at most once. Arrangements
  share sections, clips and words. Each owns its order, `fade_out`
  (measured back from its end), snapshot assignments, adjustments and curves.
- Take paths are exactly `Audio/<file name>`. Links, `..` and absolute paths
  are refused.
- `mix_snapshots`, `snapshot_assignments`, `adjustments`, `curves` and
  `fade_out` are stored and follow their sections, but nothing evaluates them
  yet (spec Section 8.1).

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
