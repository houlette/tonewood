What only a person can check in Tonewood: how it sounds, how it feels to use, and how it behaves with real gear. Automated tests cover the rest.

## How to use this

Each test has a number made of its GitHub issue and a counter, so 81-2 is the second test for [#81](https://github.com/houlette/tonewood/issues/81). Do the steps, compare with what is expected, and fill in the Result line:

- `Result: passed 2027-01-05, MacBook Air speakers`
- `Result: failed 2027-01-05, the click stopped after bar 9`
- `Result: not tried`

Then tell Claude "sync the human tests", or commit the file yourself. Syncing does this:

- **Passed:** the box named under "Ticks" is ticked in the issue, with the date. Where several tests share a box, all of them have to pass first.
- **Failed:** the failure is added to the issue, or gets an issue of its own, and the test stays here with a link to it.
- **Issue closed:** its section is removed from this file.

`./scripts/check-human-tests.sh` lists open issues that need a person and have no test here, and tests whose issue is closed.

Which to do first:

| Session | Where | Tests |
| --- | --- | --- |
| A. Getting around | MacBook, any headphones | 128-1 to 128-5, 81, 80, 85 |
| B. Recording | MacBook, wired headphones | 128-6, 8-1 to 8-5, 135-1 to 135-3, 9, 7, 6 |
| C. Studio | MOTU, speakers, headphones, mic | 78, then 79, 128-7, 113, 135-4, 8-6, 4 |
| D. Listening | Good headphones or speakers | 82, 22 |

## Before you start

1. Build and open the app from the repository folder:

   ```bash
   ./scripts/build-app.sh && open target/Tonewood.app
   ```

2. Keep the volume low until you have heard the first sound.
3. Make a practice song with File > New Song, so that no real song is at risk. In Write, add an intro, a verse and a chorus. Press `R` and record a part or two: most tests need something to play.

To look around without touching any audio device, use `open target/Tonewood.app --args --simulated` and choose the simulated device. It makes no sound, so it can't pass a test that says "hear".

## #128 Setting up inputs and outputs

[Issue #128](https://github.com/houlette/tonewood/issues/128). Open the panel with Transport > Set Up Inputs and Outputs, or the Headphones menu at the top right.

### 128-1 The Mac's own speakers need no setup

Ticks: "The Mac's own speakers and mic are set by themselves"

1. Disconnect all headphones and interfaces. Open the Headphones menu and choose the MacBook speakers under "Play through".
2. Press Space.

Expect: the chip at the top of the menu says "Speakers on", nothing asks you what the outputs are, and you hear the song.

Result: not tried

### 128-2 Headphones are asked about once

Ticks: "Each device remembers its mic and its outputs"

1. Connect headphones that you have not used with Tonewood before. Choose them in the Headphones menu.
2. Answer "Headphones" when asked what they are.
3. Choose a mic under "Sing into", then "Nothing", then the mic again.
4. Switch to the Mac's speakers and back to the headphones.

Expect: one click sets left and right. The question does not come back in step 3 or 4, and in step 4 the mic is chosen again by itself.

Result: not tried

### 128-3 Devices show up by themselves

Ticks: "Notice devices as they come and go"

1. Open the panel with the headphones disconnected.
2. Connect them, wait three seconds, then disconnect them.

Expect: they appear in the list, then disappear, without any button to press.

Result: not tried

### 128-4 Headphones taken away while playing

Ticks: "Tried by hand: unplugging headphones while playing, and while recording" (with 128-6)

1. Choose your headphones and press Space.
2. Disconnect them, or switch them off.
3. Press Space to play on.
4. Press Space to stop, then connect the headphones again.

Expect: in step 2 the song stops, and no sound bursts out of the Mac's speakers. A bar at the top says that the headphones aren't connected and what plays meanwhile. Step 3 plays through the Mac from about where it stopped. After step 4 the headphones are used again within a few seconds, and the bar goes away.

Result: not tried

### 128-5 Starting without your headphones

Ticks: "Without the chosen device, play through the Mac and say so; go back when it returns" (with 128-4)

1. Choose your headphones, quit Tonewood and disconnect them.
2. Open Tonewood and press Space.
3. Press OK in the bar at the top. Stop, and connect the headphones.

Expect: the song plays through the Mac at once. The bar names the missing headphones and stays away after OK. The headphones are used again once they are connected.

Result: not tried

### 128-6 Headphones taken away while recording

Ticks: "Tried by hand: unplugging headphones while playing, and while recording" (with 128-4)

Use headphones with a cable and the Mac's own mic.

1. Record a take and talk for ten seconds.
2. Pull the cable while it records, and wait.

Expect: recording stops and the app says so. What you said up to then is in the song and plays back. Only after that does Tonewood switch to the Mac's speakers, and nothing squeals.

Result: not tried

### 128-7 Setting up the MOTU

Ticks: "Tried with the MOTU (#78)"

Do 78-1 first, as it finds out which output is which.

1. Choose the MOTU in the panel. Set the pair your speakers are on to Speakers, and the pair your headphones are on to Headphones.
2. Name an input "Vocal mic" and press Return. Set it to Microphone.
3. Press Split on an unused pair, set each side differently, then press Join.
4. Quit and open Tonewood again.

Expect: one choice sets each pair. Split shows two rows and Join makes them one again. After step 4 the pairs and the name are as you left them, and the name also shows in the menu beside Record.

Result: not tried

## #81 Mute, solo and level

[Issue #81](https://github.com/houlette/tonewood/issues/81). Ticks: "Tried by hand and heard" (all of 81).

### 81-1 Mute and solo

1. Go to Sculpt (`Cmd+3`) and play a song with at least two parts.
2. Point at a part's header and press Mute, then again. Do the same with Solo.

Expect: the part goes silent, then comes back, without a click. Solo leaves only that part. While either is on, its button stays visible when you point elsewhere.

Result: not tried

### 81-2 Level

1. While playing, drag a part's level down and up in one movement. Press `Cmd+Z`.

Expect: you hear it change as you drag, without crackling. One undo brings back the level from before the drag.

Result: not tried

### 81-3 From the keyboard

1. Select a part. Press `Shift+Cmd+M`, `Shift+Cmd+S`, `Option+Cmd+Up` and `Option+Cmd+Down`.

Expect: mute, solo, louder and quieter, each on the selected part.

Result: not tried

## #80 Recordings on the timeline

[Issue #80](https://github.com/houlette/tonewood/issues/80).

### 80-1 Compared with the prototype

Ticks: "Matches the prototype (#76) at 1710 x 1040 and 1280 x 720"

1. Open `daw_prototype.html` in a browser and press `Cmd+3`. Open Sculpt in the app beside it.
2. Compare them in a large window, then in a small one.

Expect: the same order, colours and round corners, and waveforms you can read. One known difference: in the small window the app fits all six parts and the prototype scrolls. Note whether you mind.

Result: not tried

## #85 Scrolling and jumping to a section

[Issue #85](https://github.com/houlette/tonewood/issues/85). Use a song longer than twelve bars, in Sculpt.

### 85-1 Scrolling

Ticks: "Scroll the timeline smoothly sideways with the trackpad, without moving the playhead" and "Following Play: it stops when you scroll away, and there is a plain way back to the playhead"

1. Press Space, then scroll sideways with two fingers, away from the playhead.
2. Press "Show playhead".

Expect: scrolling is smooth and can stop partway through a bar. The song plays on undisturbed, and the view stays where you put it. Step 2 goes back to the playhead and follows it again.

Result: not tried

### 85-2 Jumping

Ticks: "Click a section in the "Whole song" row, or a bar in the ruler, to move the playhead there and show it, also while playing" and "The "Whole song" row shows which bars are on screen"

1. While playing, click Chorus in the "Whole song" row, then a bar in the ruler.
2. Stop, and do both again.

Expect: the playhead goes there each time and playing continues from that bar without a click. The row marks the bars that are on screen.

Result: not tried

### 85-3 From the keyboard

Ticks: "Works from the keyboard and `Cmd+K`, such as "Go to Chorus""

1. Press `Cmd+K`, type "chorus" and press Return on "Go to Chorus".
2. Press `Option+Cmd+Left` and `Option+Cmd+Right`.

Expect: the playhead goes to the chorus, then to the section before and after.

Result: not tried

## #7 Sections, arrangements and words

[Issue #7](https://github.com/houlette/tonewood/issues/7).

### 7-1 Moving a section

Ticks: "Tried by hand, and heard"

1. Record something that carries on from the verse into the chorus.
2. In Write, drag the chorus before the verse. Play across the joins.
3. Open a section's menu and choose Duplicate. Undo both changes.

Expect: the recordings move with their section, and the joins have no click. After undo the song plays exactly as before.

Result: not tried

### 7-2 Two arrangements

Ticks: "Tried by hand" under Arrangement Snapshots

1. In Write, press "+" beside Arrangement and move a section in the new one.
2. While playing, switch between A and B.

Expect: each keeps its own order, and you hear the change without stopping.

Result: not tried

### 7-3 Words and chords

Ticks: "Tried by hand" under Chord Track and Lyric Lane

1. Press "Add words" under the verse and type `[G]We left the [Em7]porchlight`.
2. Set a capo, then look at the chords again.

Expect: each chord stands over its word. With a capo the chords show as you finger them.

Result: not tried

### 7-4 Reading from eight feet

Ticks: "Read from eight feet"

1. Give a section words, go to Track (`Cmd+2`) and press Space.
2. Stand eight feet away with your instrument.

Expect: you can read the words, the next phrase, and the chord of the moment without leaning in. You can tell from there whether it is recording and whether the level is good.

Result: not tried

### 7-5 Moving a section with notes from a keyboard

Ticks: "MIDI notes that cross a section's edge", with "Tried by hand, and heard"

1. Record a part on a MIDI keyboard, or on the Mac's (select Keys / Organ and press Record), from the verse into the chorus. Hold one chord across the bar line for at least two beats, and come in a little early on the chorus.
2. In Write, drag the chorus before the verse. Play both sections.
3. Drag the chorus back. Play across the join.

Expect: each section has the notes you played in it, and your early chord goes with the chorus. In step 2 the chord you held stops at the end of the verse and is struck again at the start of the chorus. After step 3 it is held through, as you played it.

Result: not tried

## #6 The cursor and the song file

[Issue #6](https://github.com/houlette/tonewood/issues/6). Use a recording in Sculpt.

### 6-1 One cursor for everything

Ticks: "Tried by hand on a Mac"

1. Drag the recording's middle, an edge, a corner, and the line through its centre.
2. Do one of them with Option held, and press `Esc` during another.
3. Put the playhead inside the recording and press `Cmd+T`.

Expect: these move, trim, fade and change the volume, in that order, and the pointer tells you which before you press. Without Option it goes from beat to beat. `Esc` leaves the recording as it was. `Cmd+T` splits it, and it still plays without a gap.

Result: not tried

### 6-2 Two microphones of one performance

Ticks: "Phase-coherence check tried with real microphones"

The check itself is not in the app yet. Record one performance with two mics, then give each its own lane as in 6-4. Close the song before you run the commands.

1. Run `cargo run --release -p daw-cli -- project phase "My Song.songproj"`.
2. If it suggests a change, apply it to the lane with the command it is paired with in the README, under "Do two microphones add up?".

Expect: what it says agrees with your ears: with the change, the two mics together sound fuller and not thinner.

Result: not tried

### 6-3 Widths of a vocal stack

Ticks: "Checked by ear: the widths and the 9 dB"

1. In Sculpt, open the lanes of Vocals with the triangle beside its name. Add a lead, two doubles and two harmonies with "+ Add a lane".
2. Right-click each recording and move it to its lane. Play the song on headphones.

Expect: doubles sit wide, harmonies a little closer, and the lead in the middle. Note any width you would change.

Result: not tried

### 6-4 Lanes under a part

Ticks: "In the app: recordings in the parts (#80), and lanes that open inline"

1. Record two takes on a part over the same bars. Click the triangle beside the part's name, then "+ Add a lane" twice.
2. Right-click the recording on the part. Move each take to a lane of its own.
3. Trim or move one of them in its lane. Point at a lane's name and change its blend while playing.
4. Open the lanes of a second part in a small window, and scroll up and down.
5. Point at a lane's name, choose Rename in the "⋯" menu, type a name and press Return.

Expect: the lanes open right under their part, in line with the bars. Each take shows in its lane, and the part shows them together. Step 3 changes only that lane, and you hear the blend as you drag. In step 4 the names and the recordings scroll together, and a sideways scroll still moves along the song. In step 5 you can type at once, and the new name stays.

Result: not tried

### 6-5 Blending two microphones

Ticks: "In the app", the last one under Vocal Stack and Multi-Source

1. Open the lanes of Acoustic Guitars. Add a neck mic and a body mic, and move a recording to each.
2. While playing, drag the slider below the lanes from one end to the other. Press `Cmd+Z`.

Expect: at each end you hear only that mic, and in the middle both as they were recorded, without crackling. One undo takes back the whole drag.

Result: not tried

## #9 Tempo and section cues

[Issue #9](https://github.com/houlette/tonewood/issues/9). Use headphones that are set to Headphones: the click and the cues are never on speakers.

### 9-1 A slowed ending

Ticks: "Heard" under variable tempo

1. In Write, open the last section's menu and have it slow down over its last 4 bars.
2. Play through the ending.

Expect: the click slows evenly, as a band would, with no sudden step. Recordings keep the speed they were played at.

Result: not tried

### 9-2 Chimes and spoken names

Ticks: "Checked by ear" under section cues

1. In the Headphones menu, set "Before a section" to Chime. Play from a few bars before the chorus.
2. Do the same with "Say its name".

Expect: the cue comes in the bar before the section. The voice counts on the beat and is done before the section starts. Both are loud enough to hear over the band, and not startling. Note the loudness and the timing in particular, as both are guesses.

Result: not tried

## #8 Recording alone

[Issue #8](https://github.com/houlette/tonewood/issues/8). The Mac's mic and wired headphones are enough for 8-1 to 8-5. Boxes that say "on hardware" are only ticked after 8-6.

### 8-1 Keep what I just played

1. Without recording, sing or play for ten seconds, then stop.
2. In Write, press "Keep what I just played".

Expect: what you just played is on the selected part, with the silence around it left out.

Result: not tried

### 8-2 Try again

1. Press `R`, play a few bars, then press `Shift+R`.

Expect: it goes back to the bar you started in, counts in and records anew. The first take is off the timeline but not deleted.

Result: not tried

### 8-3 Only some bars

Ticks: "Heard, and on hardware" under Auto-Punch (with 8-6)

1. In Sculpt, drag across two bars of the ruler, in the middle of a recording.
2. Press `R` and play along until it stops by itself.
3. Listen across both edges.

Expect: you hear the old recording up to the bars, the screen is red only during them, and only those bars change. Neither edge has a click or a dip in level.

Result: not tried

### 8-4 Over and over

1. With bars chosen, turn on "Repeat until I stop" in the menu beside Record. Record three passes, then stop.

Expect: there is no gap between passes. Each is a take of its own, and the last whole one is heard.

Result: not tried

### 8-5 Choosing between takes

Ticks: "Heard" under loop take lanes (with 8-4)

1. Drag across part of another take's lane in Sculpt, while playing and while stopped.

Expect: that take is used there and the rest stays. The joins have no click, and one undo takes it back.

Result: not tried

### 8-6 With the studio gear

Ticks: each "On hardware" box of #8

1. Do 8-1 to 8-4 through the MOTU with your real mic.
2. Press Play, Stop, Record, Loop and Rewind on the Oxygen 25.
3. Right-click a slider in the Tone strip, choose "Turn a Knob to Control This", and turn a knob.

Expect: as in 8-1 to 8-4. The buttons do what they say without any setup. The knob takes hold once it passes the slider's value, so nothing jumps.

Result: not tried

## #135 Recording notes

[Issue #135](https://github.com/houlette/tonewood/issues/135). The Mac's keyboard is enough for 135-1 to 135-3: press `Shift+Cmd+K` and play with the letters. No mic is needed.

### 135-1 Record what you play on the keys

Ticks: "Tried by hand, with the Mac's keyboard and a real one", with 135-4

1. In Sculpt, select Keys / Organ and press `Shift+Cmd+K`. Rest the pointer on Record.
2. Press Record. After the count-in, play four bars along with the click. Press Record again to stop.
3. Go back to the start and press Space.

Expect: before you press it, Record's tooltip says that it records the notes you play. You hear the notes as you play them. Afterwards they are on the timeline, and play back as you played them and in time with the click.

Result: not tried

### 135-2 Play some bars again

Ticks: "Tried by hand, with the Mac's keyboard and a real one", with 135-4

1. After 135-1, open the menu beside Record, tick "Only some bars" and choose bars 2 to 3.
2. Press Record and play something else throughout. Let it stop by itself.
3. Play it back. Then press Undo.

Expect: while you record, you don't hear your old notes in bars 2 and 3. Only those bars have changed afterwards, without a hung or cut-off note at the edges that bothers you. One Undo brings the old notes back.

Result: not tried

### 135-3 Try again

Ticks: "Tried by hand, with the Mac's keyboard and a real one", with 135-4

1. Untick "Only some bars". Record a few notes, make a mistake, and press `Shift+R` while it records.
2. Play it again, and stop.

Expect: it counts in again from the same bar. Only the second try is in the song.

Result: not tried

### 135-4 With a real keyboard

Ticks: "Tried by hand, with the Mac's keyboard and a real one", with 135-1 to 135-3

1. Connect a MIDI keyboard and do 135-1 with it. Hold some chords with the sustain pedal.

Expect: as in 135-1. The timing is as you played it, and the pedal holds the same notes as it did then.

Result: not tried

## #78 The MOTU checklist

[Issue #78](https://github.com/houlette/tonewood/issues/78). Do this before any other studio test, as it checks the muting that prevents feedback.

### 78-1 The command-line checklist

Ticks: the first two boxes of #78, and what it proves in #4

1. Turn speakers and headphones all the way down, and take the mic out of the main mix in CueMix. Software can't mute what the MOTU mixes itself.
2. Work through [`HARDWARE_TEST_P1_4.md`](HARDWARE_TEST_P1_4.md) and fill in the table at its end. It takes about half an hour.

Expect: each step says what should happen. Stop if the speakers don't go silent in the latch test.

Result: not tried

### 78-2 A song through the interface

Ticks: "Play a song in the app through the interface"

1. Set up the MOTU as in 128-7, and play a song.

Expect: you hear it on the speakers and in the headphones, and the click in the headphones only.

Result: not tried

## #79 Recording with a real mic

[Issue #79](https://github.com/houlette/tonewood/issues/79). Only after 78-1 has passed.

### 79-1 A take on the MOTU

Ticks: "Tried with a real mic, after #78"

1. Choose the vocal mic in the menu beside Record. Start with the speakers low.
2. Press `R`, and sing or clap along with the click for eight bars. Press Space.
3. Play it back, and look at where the claps fall.

Expect: "Speakers off" shows before the count-in, and the speakers stay silent until the take is over. The take plays back in time with the click. If it is always early or late, write down by how much.

Result: not tried

## #4 Monitoring in the headphones

[Issue #4](https://github.com/houlette/tonewood/issues/4). Its other hardware boxes are covered by 78-1.

### 4-1 Balance and reverb

Ticks: "On hardware, by ear"

1. In the panel, turn on "Hear it" for the vocal mic. Sing along with a song, with headphones on.
2. In the Headphones menu, drag from Band to Me and turn on "Headphone reverb".
3. Record a few bars and play them back.

Expect: the balance moves between you and the band without either getting louder than before. The reverb helps you sing, and is not in the recording. Your own voice doesn't feel late.

Result: not tried

## #113 Playing instruments live

[Issue #113](https://github.com/houlette/tonewood/issues/113). Only after 78-1 has passed.

### 113-1 A real keyboard through the MOTU

Ticks: "Tried with a real keyboard through the MOTU, by ear, after #78"

1. Select the keys part, and play chords with the sustain pedal, stopped and along with the song.
2. Press "Keep what I just played", and play it back.

Expect: notes sound at once, without crackling, and none hang. What is kept sounds like what you heard. Without a keyboard you can try the same with `Shift+Cmd+K`, but that doesn't tick the box.

Result: not tried

## #22 The stage

[Issue #22](https://github.com/houlette/tonewood/issues/22).

### 22-1 Placing the band

Ticks: "Tried by hand and heard"

1. Press `Cmd+4` and play. Drag a part left, right, and up into the room.
2. Change the room, then give the song a fade-out and play its ending.

Expect: the sound follows the drag without clicks, and a part further back sounds further away, not just quieter. Each room has a character you can tell apart. The fade ends in silence.

Result: not tried

## #82 How the effects and instruments sound

[Issue #82](https://github.com/houlette/tonewood/issues/82). These also answer the "Checked by ear" boxes of #13, #15 and #17.

There are no right answers here. Write down in plain words what sounds wrong, such as "the tape is too dull on voice". Most commands need a recording of yours: put it in the repository folder, under the name in the command. Results go to `test-renders`. Run this once first:

```bash
mkdir -p test-renders && cargo build --release -p daw-cli
alias daw=./target/release/daw-cli
```

### 82-1 Compressor, de-esser and EQ on a voice

Ticks: "EQ, compressor (all four characters) and de-esser, on a real vocal"

```bash
for c in vca fet opto glue; do
  daw compress --input vocal.wav --output test-renders/vocal-$c.wav --character $c --threshold -24 --match
done
daw de-ess --input vocal.wav --output test-renders/vocal-soft.wav --hz 5500 --threshold -8 --most 6
```

For the EQ, use the Tone strip in Sculpt on a vocal part.

Expect: four different feels at about the same loudness, without pumping. The de-esser softens "s" sounds and leaves no lisp. Each Tone slider does what its name says.

Result: not tried

### 82-2 Tape and tube

Ticks: "Tape and tube saturation"

```bash
for c in tape tube; do
  daw saturate --input vocal.wav --output test-renders/vocal-$c.wav --character $c --drive 9 --match
done
```

Expect: both are warmer and thicker than the original, and different from each other. Neither sounds broken on loud notes.

Result: not tried

### 82-3 Reverbs and delay

Ticks: "Reverbs and delay"

```bash
for k in room plate hall spring; do
  daw reverb --input vocal.wav --output test-renders/vocal-$k.wav --kind $k --decay 1.6 --predelay 20 --blend 0.2
done
daw delay --input vocal.wav --output test-renders/vocal-delay.wav --note 1/8d --bpm 96 --feedback 0.35 --duck 9 --blend 0.25
```

Expect: smooth tails without ringing or metallic flutter. The delay keeps out of the way while you sing and comes up in the gaps.

Result: not tried

### 82-4 Studio rooms and "Make Room For"

Ticks: "The three studio rooms, and "Make Room For"", and "Checked by ear" in #15

```bash
cargo run --release -p tonewood-playback --example room_listening_test
open test-renders/studio-rooms.html
```

Expect: three believable rooms, without boominess. With "Make Room For", the voice and the kick are clearer and you don't notice the others ducking.

Result: not tried

### 82-5 Organ, electric piano and synth

Ticks: round 2 of #82, and "Checked by ear" in #13

1. In Sculpt, give the keys part an organ. Press `Shift+Cmd+K` and play with the Mac's keyboard.
2. Hold a chord, pull drawbars, and switch the speaker between Chorale and Tremolo.
3. Try the electric piano with tines and with reeds, then each of the synth's starting sounds.

Expect: each is recognizable as what it is called. The speaker takes a moment to speed up and slow down, as a real one does. Playing harder sounds brighter on the electric piano, not just louder.

Result: not tried

### 82-6 Amps with a cabinet

Ticks: "Amps with a real DI recording, through a recorded cabinet"

Needs a guitar recorded straight in, and a cabinet impulse response as `cab.wav`.

```bash
daw amp --input guitar-di.wav --output amp.wav --kind crunch --gain 5 --treble -2 --match
daw cabinet --input amp.wav --ir cab.wav --output test-renders/amp-cab.wav --match
```

Expect: `amp.wav` alone is bright and buzzy, which is normal. Through the cabinet it sounds like a miked amp and cleans up where you played softly.

Result: not tried

### 82-7 Drums

Ticks: "Drum gate and transient shaper, on real drums"

```bash
daw drum-gate --input snare.wav --output test-renders/snare-gated.wav --threshold -24 --most 30 --key-low-cut 120 --key-high-cut 2000
daw transient --input snare.wav --output test-renders/snare-snap.wav --attack 9 --sustain -8 --output-gain -6
```

Expect: the gate lowers what bleeds in between hits and keeps ghost notes. The shaper gives more snap and less ring, without a click at the front.

Result: not tried

### 82-8 Convolution reverb and tremolo

Ticks: "Convolution reverb, chorus, phaser, tremolo" (with a chorus and a phaser, as the README shows)

```bash
daw convolve --input vocal.wav --ir church.wav --output test-renders/vocal-church.wav --predelay 20 --blend 0.2
for k in chorus phaser; do daw modulate --kind $k --input guitar.wav --output test-renders/guitar-$k.wav; done
daw modulate --kind tremolo --input guitar.wav --output test-renders/guitar-tremolo.wav --note 1/8 --bpm 96 --depth 0.6
```

Expect: the voice sounds placed in the recorded space. Chorus widens, phaser sweeps, and tremolo pulses in time with the song.

Result: not tried

### 82-9 Master chain

Ticks: "Limiter and master chain"

```bash
daw master --input mix.wav --output test-renders/master.wav --mono-below 120 --width 1.2 --multiband 4 --band 1:-24:3 --glue -18
```

Expect: fuller and more even than the mix, without pumping, crackle or a hollow middle.

Result: not tried

## Not ready to test

These issues need a person later, but something has to be built first or more gear set up. Each gets its tests when it is ready.

| Issue | Waits for |
| --- | --- |
| [#5](https://github.com/houlette/tonewood/issues/5) 120 Hz on a real display | A display that runs at 120 Hz, and a way to show the frame rate |
| [#14](https://github.com/houlette/tonewood/issues/14) Sampler with a real library | Choosing a library in the app |
| [#13](https://github.com/houlette/tonewood/issues/13), [#15](https://github.com/houlette/tonewood/issues/15), [#17](https://github.com/houlette/tonewood/issues/17) | Nothing more by ear: see #82 above |
| [#23](https://github.com/houlette/tonewood/issues/23) Mastering and dithers | Mastering in songs |
| [#24](https://github.com/houlette/tonewood/issues/24) TD-27 and MOTU together | Two devices at once |
| [#127](https://github.com/houlette/tonewood/issues/127) More organ and synth controls | Those controls |
