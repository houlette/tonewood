# P1.4 hardware test (MOTU UltraLite-mk3 Hybrid)

Nothing below has been run on real hardware yet. It takes about half an hour.

**You need:** a Mac with Rust installed, the MOTU on USB, speakers on its main
outputs, headphones, one 1/4" line cable, a microphone, and your MIDI gear.

"Proves" names the issue #4 boxes a step gives evidence for:

- **IO** CoreAudio input and output at 44.1/48/88.2/96 kHz with saved channel names
- **MON** CueMix / software monitoring, 5 ms or less at 48 kHz / 64
- **LATCH** speakers muted while a mic is armed
- **CUE** headphone "More Me / More Band" and Comfort Reverb
- **MIDI** several MIDI ports at once
- **RT** no allocation or blocking in the audio callback

## Before you start

1. **Turn the speakers and headphones all the way down.** Raise them slowly only
   when a step asks you to listen.
2. In CueMix FX (or on the front panel), remove the microphone from the **main
   outputs** mix, and remove the loopback input of step 6 from every mix.
   CueMix mixes inside the MOTU, so the software cannot mute it.

## Steps

3. Build, from the repository folder:

   ```bash
   cargo build --release -p daw-cli
   alias daw=./target/release/daw-cli
   ```

4. Find the MOTU: `daw devices`. Copy its UID. If macOS asks for microphone
   access for your terminal, allow it, then quit and reopen the terminal. If
   the MOTU is the only device with both inputs and outputs, you can skip
   `--device`; otherwise add `--device "<UID>"` to every command below.
   Note the reported latency. (Proves: **IO**, in part.)

5. Name and identify the channels:

   ```bash
   daw io-label --motu-template
   daw tone --output 9      # which speaker or jack sounds? repeat for 1..14
   ```

   The template's channel order is a guess. Write down what you actually hear
   in the table below, then label what you found, using your own numbers:

   ```bash
   daw io-label --output 9  --name "Speaker L" --role mains
   daw io-label --output 10 --name "Speaker R" --role mains
   daw io-label --output 11 --name "Phones L"  --role headphones
   daw io-label --output 12 --name "Phones R"  --role headphones
   daw io-label --output 3  --name "Loop send" --role other
   daw io-label --input 1   --name "Vocal mic" --kind mic
   daw io-label --input 3   --name "Loop return" --kind line
   daw io-label
   ```

   The last command should show your names again. (Proves: **IO** names.)

6. Latency. With speakers and headphones down, plug the line cable from a spare
   line output (3 here) into a line input (3 here):

   ```bash
   daw latency --output 3 --input 3 --rate 48000 --buffer 64
   ```

   It sends 10 short clicks and prints the median round trip, the spread and
   whether it is within 5.0 ms. "no ping found" means the cable or channel
   numbers are wrong. (Proves: **MON** latency figure.)

7. Repeat step 6 with `--rate 44100`, `88200` and `96000`. (Proves: **IO**
   rates.) Then unplug the loopback cable.

8. Latch test. Plug in the mic with low gain, check step 2 again, then turn the
   speakers up a little:

   ```bash
   daw latch-test --input 1
   ```

   Answer the three questions. You should hear a quiet tone, then silence when
   the mic is armed, then the tone again. (Proves: **LATCH**.)

9. Record a take, with headphones on (turned low):

   ```bash
   daw record --input 1 --output-file take.wav --secs 15 --monitor
   ```

   Speak or sing. You should hear yourself in the headphones only, and nothing
   from the speakers. The command prints the length, peak level and overload
   count, with a warning if it is above 0 (the take keeps recording, but may
   have a dropout). Turn the speakers down, then listen with `afplay take.wav`.
   (Proves: **IO** capture, **MON** software monitoring, **LATCH**, **RT** if
   there are no overloads or clicks.)

10. MIDI. Connect the Oxygen 25 by USB, the P-60 to the MOTU's MIDI In, and the
    TD-27KV by USB if you like:

    ```bash
    daw midi-monitor
    ```

    Play each instrument, together too. Each should show under its own port,
    with sensible notes, pedal and knob messages. Hold a key and unplug that
    controller: it should report the disconnect and "all notes off". Plug it
    back in and play again. Stop with Ctrl-C. (Proves: **MIDI**.)

11. Unplug while running. Turn speakers and headphones down, run

    ```bash
    daw record --input 1 --output-file unplug.wav --secs 60
    ```

    and after about 10 seconds pull the MOTU's USB cable. The command should
    stop by itself, say why, make no loud noise, and leave a playable
    `unplug.wav`. Reconnect and run `daw devices` again. Optionally repeat
    while changing the sample rate in Audio MIDI Setup, and while putting the
    Mac to sleep. (Proves: **IO** safe failure.)

Not covered by this checklist: switching to CueMix hardware-direct monitoring
from Tonewood, and the headphone tilt and reverb (**CUE**), which have no
hardware command yet and are only tested offline.

## Without the MOTU

A MacBook's own mic and speakers can stand in for steps 6, 8 and 9. This does not
replace the MOTU results. Add these to each command:

```bash
MAC=(--device BuiltInSpeakerDevice --mic BuiltInMicrophoneDevice)
daw latency "${MAC[@]}" --output 1 --input 1    # no cable: the mic hears the clicks
daw latch-test "${MAC[@]}" --input 1
daw record "${MAC[@]}" --input 1 --output-file take.wav --secs 15
```

For `latency`, compare the median with the figure the device reports: a take is
placed by the reported one. The 5 ms target is for the MOTU, not for a MacBook's
speakers and mic. For headphones, take their UID from `daw devices`.

## Results

| Item | Result |
| --- | --- |
| Date, Mac model, macOS version | |
| MOTU driver / firmware version | |
| Real input order (1 to 10) | |
| Real output order (1 to 14) | |
| Reported latency (step 4) | |
| 44.1 kHz / 64: median, spread, overloads | |
| 48 kHz / 64: median, spread, overloads | |
| 88.2 kHz / 64: median, spread, overloads | |
| 96 kHz / 64: median, spread, overloads | |
| Latch test: three answers | |
| Take: length, peak, clean? speakers silent? | |
| MIDI: ports seen, hot-unplug behaviour | |
| Unplug: message shown, noise?, file playable? | |
| Anything odd | |
