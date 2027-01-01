# Tonewood UX style guide

Use this guide to design a screen and to review a pull request that changes one. Rules are numbered so that a review can cite them, for example "breaks 4.3".

Three files govern the UI. When they disagree, the first one wins, unless a rule here says that it replaces the prototype:

1. [`.antigravity/rules.md`](.antigravity/rules.md) holds the hard bans and the tooltip rule.
2. [`daw_prototype.html`](daw_prototype.html) holds the layout of each lens and how it behaves.
3. This guide holds the visual values, the interaction details and the quality bar.

Color, type and spacing values belong in [`app/UI/Theme.swift`](app/UI/Theme.swift). If a value here and a value there differ, fix one of them in the same pull request.

## What we are aiming for

The person using Tonewood has an instrument in their hands and an idea they may lose. The app should let them capture it in seconds, then reward hours of close work. When two rules pull in different directions, settle it in this order:

1. **Never lose or spoil a take.** Recording state, input level and speaker state are always true and always visible.
2. **Keep the musician playing.** The fewest steps, no surprises, readable from where they stand.
3. **Make the music the brightest thing on screen.** Waveforms, notes, words and chords come before chrome.
4. **Be a pleasure to look at.** Warmth and polish count, once the first three hold.

We borrow from four apps, and leave part of each behind:

| App | What we take | What we leave |
|---|---|---|
| Figma | Dense, aligned panels; direct manipulation on the canvas | The tool palette: we have one smart cursor |
| Linear | Instant response, one command grammar, low noise | Single-letter shortcuts: letters can be piano keys here |
| Craft | Warm surfaces, generous reading space, good typography | Decorative cards and cover images |
| DaVinci Resolve | One page per kind of work over the same live project | The number of panels and controls on each page |

## 1. Workspace and lenses

Each lens serves one frame of mind. The song, the playhead and the selected part stay the same as you move between them.

1. **One lens, one job.** Write is for the song, Track for performing, Sculpt for editing, and Stage & Master for the mix. If a control does not serve the job of its lens, move it to another lens or to `Cmd+K`.
2. **Fixed places.** The top bar has the song, lenses and transport. The center has the work. In Sculpt, part headers are on the left, and the editor and Tone Strip are docked below. There is no right-hand inspector: the editor below changes with the selected part instead.
3. **The work never jumps sideways.** Folding a panel or changing the selection may change heights below the timeline. It must not move the timeline's left edge (270 pt) or its bar positions.
4. **Quiet chrome, bright work.** Blur your eyes at a screenshot. The first thing you notice should be the music, or a warning.
5. **Remember the workspace.** Restore these for each song when it opens again: lens, selected part, playhead, scroll position, open parts, and folded panels. Never restore a solo, an armed input or an open popover without showing it clearly.
6. **Every window size works.** Design for 1710 x 1040 pt, check 1470 x 890, and keep everything reachable at the minimum of 1100 x 640. When space runs out, fold secondary panels before shrinking text or targets.

## 2. Speed, motion and state

Responsiveness is part of how the app looks. These are targets, and most have not been measured yet.

| Event | Target |
|---|---|
| Drag, scroll, playhead and meters | Every frame: 8.3 ms at 120 Hz |
| Key press or click to visible change | Under 50 ms |
| Lens switch | Under 100 ms, with no animation |
| Work that takes over 1 second | Say what is happening, in words |

1. **Edits show at once.** Mute, rename, move and trim change on screen immediately. If the engine or the disk refuses, put the old value back and say why.
2. **Recording is the exception: show only what is true.** Say "Recording" only when the engine confirms it is recording, and "Saved" only when the file is on disk. The same goes for "Speakers off". A hopeful status here can cost someone a take.
3. **Nothing shifts.** Reserve room for values, badges and hover controls. Give changing numbers a fixed width. Hide with opacity if the space must stay.
4. **A notice may push the layout, but never mid-gesture.** Hold it while the pointer is down. During a take, show only what affects that take.
5. **No spinners for what is in memory.** Waveforms may fill in from left to right as they load. Their blocks have their final size from the start.
6. **Motion explains where something went.** Use it for folding, opening and scrolling to a place. Never use it for decoration, bounces, or anything repeated many times a minute.
7. **Respect Reduce Motion.** Replace movement with an instant change. The playhead and meters still move, because they are information.
8. **Nothing flashes more than three times a second.**

| Motion | Duration | Curve |
|---|---|---|
| Hover, press, lens switch | 0 ms | None |
| Popover or palette opening | 100 ms | Ease out |
| Fold, unfold, scroll to a place | 150 ms, the ceiling | Ease in and out |
| Anything closing | Under 100 ms | Ease in |

## 3. Keyboard and commands

Every main task can be done from the keyboard, and a new user can find out how.

1. **One name for each action.** The button, menu item, `Cmd+K` command, tooltip and undo label use the same verb and noun. Only the capitals differ: macOS menus use title case ("New Song…") and the rest of the app uses sentence case ("New song…").
2. **Everything is in `Cmd+K`.** A feature is not finished until its command is there, along with the other words a musician might type for it.
3. **Show the shortcut** in tooltips, menus and the palette, in the macOS order: `⌃⌥⇧⌘`.
4. **Single keys are reserved.** `Space` plays or stops, `R` records, and `⇧R` tries again, whatever has the focus except a text field. Do not add others: the Mac's letter keys can play notes, so new shortcuts need `⌘`.
5. **Visible focus.** Use a 3 pt ring in `focus` color with a 2 pt gap. Never remove a system ring without drawing this one. Focus must look different from selection, since an item can have both.
6. **The same keys everywhere.** `Tab` moves between controls, arrows move within one or change its value, `Return` confirms, and `Esc` backs out.
7. **`Esc` retreats one layer at a time:** the palette or popover, then text being edited, then a drag in progress, then the chosen bars, then playing notes with the Mac's keyboard. `Esc` never stops a recording and never leaves a lens.
8. **Focus comes back.** When a popover or the palette closes, return focus to what opened it.

## 4. Color

The palette is dark and warm, like a wooden room at night. Neutrals have a slight orange cast. A pure gray or the default macOS gray looks like a mistake beside them.

| Token | Value | Use |
|---|---|---|
| `track` | `#0D0B09` | Background of Track only |
| `deep` | `#14110F` | Window, wells, meters, text on a light fill |
| `base` | `#1C1917` | Top bar, strips within a panel |
| `surface` | `#24201E` | Panels |
| `elevated` | `#302A27` | Buttons, popovers, palette |
| `hover` | `#3E3732` | Any control under the pointer |
| `borderSubtle` | `#34302D` | Dividers inside a panel |
| `border` | `#453F3A` | Edges of panels and controls |
| `borderStrong` | `#675C51` | Hovered edges, slider tracks |
| `text` | `#F1EEE9` | Names, values, main text |
| `secondary` | `#CAC2B9` | Labels |
| `faint` | `#B3A89E` | Hints, units, metadata |
| `selected` | `#E79F41` | Edge of what is selected |
| `selectedText` | `#F7D08D` | Text of what is selected |
| `focus` | `#FFE2A6` | Focus ring |
| `amber` | `#F7BD27` | Warnings |
| `recording` | `#C4170C` | Recording |
| `chord` | `#F4DCA6` | Chord names |
| `lit` | `#E4DACD` | Meters, drawbars |

`track`, `hover`, `borderSubtle`, `borderStrong`, `focus` and `chord` come from the prototype or from values written directly in views. TODO: add them to `Theme.swift`.

1. **Saturated color always means something.** It marks selection, warning, recording, a chord, or which part something belongs to. Chrome has none.
2. **Red means recording and nothing else.** Deleting, clipping and errors are never red. Use red as a fill with white text (6.0:1) or as a frame. Red text on our dark surfaces is only about 2.7:1, which is too low to read.
3. **Amber is a warning, and always has a symbol and words.** Selection orange and warning amber are close: 1.3:1 in contrast and 8 degrees apart in hue. So their shapes must differ. Selection is an outline with a soft fill. A warning is `▲` or `⚠` with text, and never a plain outlined pill.
4. **Orange marks where you are.** Use it for the current lens, part, section or item. For settings that are merely on, such as Mute, Solo or the organ's Chorale, use a light fill with dark text. A panel with six orange outlines has no focal point. The prototype still uses orange for both, and this rule replaces that.
5. **Part colors belong to parts.** Use them for dots, waveforms, notes and stage markers. Never use one for a button or a state.
6. **Color is never the only signal.** With red-green color blindness, Acoustic Guitars and Drums look almost the same, as do Keys / Organ and Drums. Always show the part's name on or beside its color.
7. **Contrast.** Text is at least 4.5:1 on its own background. The part of a control that shows its state, such as a slider's thumb, is at least 3:1. `text`, `secondary` and `faint` all pass on every surface above. Check again if you add opacity.
8. **Dark only, for now.** Recording rooms are often dim, and one theme done well beats two. Support Increase Contrast by using `borderStrong` for `border` and `secondary` for `faint`. A light theme would need a second set of part colors, so do not add one without asking Ryan.

## 5. Type and numbers

Size and weight carry the hierarchy. Use the system font, San Francisco, for everything except the song's own words.

| Role | Size and weight | Use |
|---|---|---|
| Label | 12 regular | Labels, hints, units, metadata |
| Row | 13 regular | Buttons, lists, menus, messages |
| Name | 13 semibold | Parts, panel titles, selected items |
| Reading | 15 regular | Explanations, text fields, palette |
| Heading | 15 semibold | Section names in the song sheet |
| Title | 20 semibold | Empty states, dialogs |
| Song title | 28 bold | The song sheet only |
| Lyrics | 18 regular, New York | Words in the song sheet |

1. **Nothing is smaller than 12 pt.** If it does not fit, cut words before you cut size.
2. **At most four sizes in a lens,** not counting Track.
3. **Lyrics look like writing.** In Write, set words in New York (`design: .serif`) with chords in semibold San Francisco above. This is the one place the app should feel like paper.
4. **Track is read from 8 feet.** Words and chords read while playing are at least 106 pt, and everything else is at least 56 pt. This includes messages. All of Track is in San Francisco.
5. **Numbers do not dance.** Use `.monospacedDigit()` for every value that changes, align it right, and give it a fixed width. Keep the full monospaced font for the bar counter and typed chord charts.
6. **Write values one way.** Use a true minus and one decimal for levels (`−3.5 dB`, `+4.0 dB`, `0.0 dB`), no decimals for percentages (`35%`), and a space before every unit except `%`.
7. **Do not cut names off silently.** Shorten them with "…" and give the full name in the tooltip.

## 6. Space, shape and density

Chrome is tight and reading surfaces are roomy. Alignment does most of the work that boxes do in other apps.

1. **Use the spacing scale:** 2, 4, 6, 8, 12, 16, 24 pt. Track also uses 48. Other numbers need a reason in a comment.
2. **Close means related.** Use 4 to 6 pt inside a group, 12 between groups, and 24 around content that is read.
3. **Three radii.** 4 pt for small things such as tags and Mute, 6 for controls, and 8 for panels and popovers. An inner corner is never rounder than the one around it.
4. **Earn every border.** Try a surface step first, then a 1 pt line, then a box. Do not put a bordered box inside a bordered box unless the inner one can be dragged or edited.
5. **Shadows only float.** Popovers, the palette and dragged items have one. Panels do not.
6. **Standard heights.** Top bar 48, panel header 44, button 30, small button 24, lane row 30.
7. **Targets are at least 24 x 24 pt,** even if the visible shape is smaller. In a part header, where two lines share the row, 20 pt high is enough.
8. **Lines of reading text are 60 to 75 characters.** The song sheet is a centered column of at most 900 pt.

## 7. Direct manipulation and sound

This is where an audio app earns trust. The hand, the eye and the ear should agree.

1. **Hear it as it moves.** A control changes the sound during the drag, not after it.
2. **No sudden loudness.** Smooth every jump in level. Picking an instrument, room or setting to try must not make the result much louder than what came before.
3. **One gesture, one undo.** A whole drag is a single step, named after what changed: "Undo: Bass level".
4. **Every slider works the same way.** Drag to set, hold `Shift` for fine steps, double-click to return to the default, and use the arrows when it has focus. Mark the default if it is not at an end.
5. **The pointer says what will happen.** The cursor changes, the handle lights up, and a short hint names the action before the first click.
6. **Snap, and let go.** Edits snap to the beat and show where they will land. `Option` moves freely.
7. **Set aside, do not destroy.** Removing a take keeps its recording. Prefer undo to "Are you sure?" and ask only when something cannot be undone.
8. **No 3D knobs, no fake hardware.** Use sliders, curves and drawbars drawn flat. An instrument's own layout is fine where players know it by heart, as with organ drawbars.
9. **Curves and meters explain.** Label the axes in plain words ("Low", "High"), and say what the picture does not show.

## 8. Recording

These rules outrank everything in sections 1 to 7.

1. **Recording is unmistakable.** In Track, a solid red band and a red frame are visible from across the room. In other lenses, the record button is solid red and shows that a take is running.
2. **Level before the take.** Show it in words as well as bars: "Level good", "Too loud", "Too quiet" or "No signal". Checking a level must never look like recording.
3. **Say when the speakers are off, and why:** "Speakers off, mic is live".
4. **Nothing covers the essentials.** No message, popover or tooltip may cover recording state, level, speaker state, or the words being sung.
5. **Hands are busy.** Starting, stopping and trying again each take one press, from a key, a pedal or a controller.
6. **Save non-urgent news for the end.** During a take, interrupt only for what would spoil it.
7. **After a take, keep is the default.** Playing it, trying again and undoing are one step away.

## 9. Components

Build from these before you make something new. If you need a new one, add it here in the same pull request.

**Buttons.** An ordinary button has an `elevated` fill and a `border` edge. A quiet button, for use in rows, has neither until hovered. A primary button is filled with `selected`, has dark text, and appears at most once in a view. Each has five states: normal, hover, pressed, focused and disabled. Disabled is 45% opacity, with a tooltip that says why.

**Choices.** For two to five options, show them side by side as one joined control. For more, use a menu. Menus use our warm surfaces, not the default gray.

**Icons.** Use SF Symbols at the weight of the text beside them, not typed characters such as `▾` or `↺`, which vary in size and sit off the baseline. An icon without a word needs to be one people already know (play, stop, undo), and still needs a tooltip and an accessibility label.

**Part headers.** Show the dot and name at all times. Show Mute, Solo and level on hover, focus or selection, and for as long as the part is muted or soloed.

**Tooltips.** Follow section 4 of `.antigravity/rules.md`. They add to what is on screen. They never hold a warning.

**Popovers.** One at a time, attached to what opened it. Clicking away or pressing `Esc` closes it. Changes apply at once, so there is no "Apply" button.

**Notices.** A bar under the top bar is for a problem that lasts, with one button that fixes it. It stays until the problem is gone or dismissed.

**Messages.** A brief line confirms something that just happened. It has its own place that covers no control, lasts about 6 seconds, and is announced to VoiceOver. If undo makes sense, it offers it. Do not confirm what the person can already see.

**Empty states.** Say what belongs here and offer one action: "No takes of Bass yet. Press R to record one." When a search finds nothing, offer to clear it.

**Dialogs.** Use one only when work cannot go on without an answer. Name the buttons after what they do ("Quit Anyway"), never "Yes" and "No".

## 10. Words

Write the way a good engineer talks to a musician in the room: short, calm and specific.

1. **Use musicians' words.** The UI never says bus, aux, send, sidechain, insert, region, buffer or snapshot.
2. **One word for one thing.** The table below settles the common ones.
3. **Sentence case, with no exclamation marks and no blame.** "Tonewood isn't connected to your audio interface", not "Error: device not found!"
4. **An error says what happened, what it means for the song, and what to do next,** in that order. Leave out the part that is obvious.
5. **Name the thing.** "Silence Bass" is better than "Mute track".

| Say | Not |
|---|---|
| Part, lane | Track, channel, stem |
| Take | Clip, region, file |
| Try again | Redo, retake, punch again |
| Level | Gain, volume, fader |
| Left 28, Centre, Right 34 | L28, pan −28, Middle, 80% left |
| Make room for Vocals | Sidechain, duck |
| Room, closer, further back | Reverb send, wet, dry |
| Fold, unfold | Collapse, minimize, hide |

## 11. Accessibility

Accessibility is part of the quality bar. Most of it also helps someone who is standing up, across the room, or holding a guitar.

1. **VoiceOver reaches everything.** Each control has a label that names its part ("Bass level"), a value in words, and its state. What is drawn on the canvas has an equivalent outside it.
2. **Every drag has another way.** Arrow keys, a menu item or a `Cmd+K` command gives the same result.
3. **Follow the system settings:** Reduce Motion, Increase Contrast, Differentiate Without Color and Full Keyboard Access.
4. **Meters are not read out all the time.** Announce a change that matters, such as "Too loud", once.

## 12. Before you ship

Check the screen in the running app, at 1710 x 1040 and at 1100 x 640. The [UI tests](app/Tests/UITests/ShellPictures.swift) save pictures of every view when `TONEWOOD_PICTURES` is set, so put before and after pictures in the pull request.

| Area | It passes if |
|---|---|
| Truth | Recording, level, speaker and saved state are correct and never covered |
| Speed | Main actions feel instant, and nothing shifts on hover or change |
| Focus | One thing stands out, and it is the right thing |
| Quietness | No border, divider, icon or word can go without losing meaning |
| Keyboard | The main task works from start to finish without a mouse, with focus always visible |
| Color | Every saturated color has a meaning from section 4, and the screen still works in grayscale |
| Type | Text is 12 pt or more (56 in Track), at 4.5:1 or better, and numbers hold still |
| Words | The button, menu, `Cmd+K` and tooltip agree, and every control has a tooltip |
| States | Empty, loading, disabled, error, very long name and eight parts all look intended |
| Memory | Quitting and reopening brings back the same workspace |
| Tokens | No new color, size, radius or spacing outside this guide |

## Known gaps

These were found on 1 January 2027 by reading the code and the saved pictures of each view, not by using the app. They are in a suggested order for fixing. Delete each one when it is fixed.

1. **Messages cover the work.** In Track, a 13 pt message covers the speaker state. In Sculpt, one covers the Tone sliders (8.4, 5.4). `app/UI/RootView.swift`
2. **No hover state.** `ShellButtonStyle` and `MixButtonStyle` change only when pressed (section 9). `app/UI/Theme.swift`, `app/UI/Lenses.swift`
3. **Typed characters stand in for icons** throughout, and the lane arrows are hard to see (section 9).
4. **The workspace is not restored.** The app always opens in Write, with folds and open parts reset (1.5). `app/Shell/AppModel.swift`
5. **Too much orange.** The organ editor shows six orange outlines at once (4.4). `app/UI/InstrumentEditor.swift`
6. **The "Simulated" warning looks like a selected tab** (4.3). `Chip` in `app/UI/Theme.swift`
7. **The song sheet is not yet a page.** Its words are 17 pt San Francisco, against the left edge of a wide panel (5.3, 6.8). `app/UI/Write.swift`
8. **Gray system menus** sit beside warm custom buttons (section 9). `app/UI/Audio.swift`, `app/UI/Stage.swift`
9. **Text off the scale.** The input level under the bar counter is 10 pt. Other text is 11, 14 or 16 pt. Track's words can shrink to 102 pt (5.1, 5.4).
10. **Small targets.** Mute and Solo are 19 pt high, and the lane arrow 17 (6.7). `app/UI/Lenses.swift`
11. **Two ways to say the same place.** Lanes say "Middle" and "80% left", while Stage says "Centre" and "Left 28" (section 10). `app/Shell/Lanes.swift`, `app/Shell/Stage.swift`
12. **Focus and selection look the same** on stage markers (3.5). `app/UI/Stage.swift`
13. **Reduce Motion is not checked** where the timeline scrolls to an opened part (2.7). `app/UI/Lenses.swift`
14. **No double-click to reset** was found on any slider (7.4).
15. **Colors outside the theme** in `app/UI/Teleprompter.swift`, `app/UI/TimelineRenderer.swift` and `app/Shell/Timeline.swift`
