# Changelog

All changes to jQ Player that users notice, newest first. The text of each
version is also its GitHub release text.

<!--
New entries go under "Unreleased", sorted into "### Added", "### Changed",
"### Removed" and "### Fixed", one line per change, written for users (what is
different in the app, not how the code changed). The Release workflow turns
"Unreleased" into the new version's section (see scripts/changelog.mjs).
-->

## Unreleased

### Added

- Sounds can play backwards: a whole sound cue with "Play backwards" in the inspector's tab "Sound", or a single part of a sound
  cue or playlist item with "Play backwards" in the waveform dialog. The waveform of a cue played backwards stays as it is, and
  the playhead runs from right to left. In such a cue, a part that is set to play
  backwards itself plays forwards. Marks, triggers, vamps, start and end move with their material. As commands:
  `cue 1 set reversed on`, `cue 1 set parts 0 thru 16 reversed`.
- Timecode as LTC, for the lighting or video desk: a sound cue sends it from a start time of its own (01:00:00:00 if you
  leave it), and it follows the cue's own time through pauses, jumps and other speeds. In a loop or vamp it jumps back
  with the music or runs on. The cue started last sends; when it ends, the one before it goes on.
- Timecode cues send timecode without a sound: from a start time or the time of day, for a set time or until they are
  stopped.
- The show menu has the frame rate of timecode (23.976 to 30 fps, also drop frame), Settings › "Output routing" the channel of the
  audio device that LTC goes out on with its level, kept per computer and show, and a test signal. The header and the running cues show
  the timecode as it runs, and the ruler of the waveform dialog can show it in place of the cue's time. A cue tells if no
  output is set or if its timecode overlaps with that of another cue.
- Commands for timecode: `insert timecode`, `cue 1 set timecode 02:00:00:00`, `set timecode none`,
  `cue 7 set timecode time-of-day`, `set timecode-pass run-on`.
- Trigger markers: a sound cue or an item of a playlist starts other cues at exact places in its music. In the waveform
  dialog T sets one at the cursor or the playback position, and the switch "Jump / Trigger" makes one of a sound cue's mark.
  Choose the cue it starts and, in a loop, vamp or repeating playlist, on which passes: every one, or a list such as 2, 5 or
  8-10. The waveform shows each in the colour of its cue, and the inspector lists those of a sound cue. "Take back GO (oops)"
  takes back what they have started as well.
- A trigger starts a cue of the list or one of its own, which is in no list: "New cue" makes one of any type, also of files,
  library presets or the clipboard, and "Edit" opens it in a dialog with the whole inspector, preview and an undo of its own.
  Nothing of it is in the show, nor its files in the media folder, before "Done". As a fade, effect, stop or other control
  cue it can have the "triggering cue" as its target, also from within a group: the cue whose trigger starts it.
- A GO with the playhead past the last cue can reset the show: everything stops, the playhead goes to the first cue, and
  stopwatches and busses go back to their start (Settings › Flow, off by default).
- The start screen has the settings (gear at the top right, or Ctrl+,), so a computer, such as a backup, can be set up without
  opening a show. Only output and input routing need one.
- Redundancy: two computers run the same show over the network, a primary and a backup that has the show with its edits
  and media files and plays along (Settings › Redundancy). When the primary fails, the backup plays on, and "Take over", a key,
  MIDI control or `/takeOver` by OSC puts it in control. A primary that is still there becomes the backup by itself and
  follows, so that it can take over again where the show is by then. The backup can also do so by itself, if the primary reports a failure or
  connection and pilot tone are both gone; if only the connection is lost, it asks. An indicator beside the audio device says on both how
  they stand; its popover has "Take over" and the settings. MIDI and OSC messages that may not have been sent before a takeover are listed to be sent or dismissed. A pilot
  tone on a channel of its own shows the backup that sound really comes out of the primary and can switch an audio changeover
  unit. The web remote shows on which of the two computers it is. Closing the show on the backup disconnects the two.
- Saving a show asks first if its file was changed by another program or computer since it was opened or last saved, as
  can happen in a synchronised folder, and offers to save a copy beside it. Before, those changes were written over
  without a word.
- Effects: sound, live and playlist cues have a chain of up to eight in the inspector's new tab "Effects": equalizer,
  compressor, gate, reverb, delay, limiter, Lo-Fi and Stereo. They are added singly or as a preset (microphone,
  telephone, large church, echo, …), dragged into order, switched off to compare, and heard while they are changed. The equalizer is
  parametric, with bands dragged on its frequency response: bell, shelves, notch, and low and high cuts of 6 to 48 dB
  per octave. The reverb has decay, size, pre-delay, damping, low cut and high cut. The compressor has a side-chain: it
  goes by its own signal or by a bus of the show, so that music makes room for speech, and what it goes by can be cut at
  both ends, so that a rumble does not pull it down; that is not heard itself. The gate keeps back what is quieter than
  its threshold, such as the noise of a microphone nobody speaks into: by up to 79 dB or down to silence, with attack,
  hold and release, and with the same side-chain; a bus that is not there leaves it open. As an expander of 1:2, 1:3 or
  1:4 it lowers a level the more the further it is below the threshold. "Tap" sets the time of a delay in the beat of
  the music. The Lo-Fi makes a sound come
  from a telephone, a radio or an old record: drive distorts it at about the same level, bit depth and sample rate make
  it coarse as a digital line does, with a grit that goes with the sound and leaves rests silent, noise and crackle play
  for as long as the cue does, faint at 50 % and strong only towards 100 %. Stereo sets the width, from mono at 0 % to
  twice the difference of the sides at 200 %, plays only the left or only the right side on both, swaps the sides and
  inverts the polarity of each. Every effect but the limiter and Stereo has a dry and a wet level ("Mix"), which is folded
  away at first, as is the side-chain. Chains can be copied
  from cue to cue, and several cues with the same effects are edited together. A button sets an effect back to its
  default values, or to those of the library preset it came from. "FX" marks cues with effects in the cue list and on
  the soundboard, struck through while all their effects are off.
- Effects show what they do. Behind the equalizer's curve lies the spectrum of what plays: pre EQ in grey, post EQ in
  amber, each switched on or off for this computer. Compressor, gate and limiter have their transfer curve (the
  compressor's with a knee of 0 to 24 dB), on which the threshold or ceiling is dragged and a dot rides at the level
  now, the levels in and out with the gain reduction between them, and the last five seconds; the gate says whether it
  is open. A delay draws its echoes on the left and right, a reverb its decay and that of its treble, both beside the
  level that comes out, and a Lo-Fi the curve of its drive and bit depth, marked as far as the sound reaches into it.
  Stereo has a goniometer and a correlation meter of what comes out, red where the sides cancel in mono.
- A reverb or an echo rings out after the end of its cue; a stop cuts it. The running cues show it meanwhile in purple,
  with buttons to fade, pause and stop it. No tail lasts longer than 30 seconds, on a bus after the last sound on it: one
  that would go on is faded out over the last five.
- Busses have effects of their own, on everything that goes to them, such as one reverb for several cues: "FX" on the
  strip in the mixer opens the bus in the inspector, with its name and its chain. The strip lists the effects,
  each with a switch: in edit mode it is saved in the show, in show mode it only changes what is heard now, until "Reset
  all". The lists fold away. Previews play without the effects of busses.
- Effect cues fade the effects of running cues, or of a bus, to a state of their own, over a time and with a curve: the
  rain moves behind a window, the hall grows larger. A new one starts with a copy of its target's effects, edited like any
  others, and "Copy from target" takes them over again. Each effect is included or left alone. One that a target does not
  have is blended in there, so a clean voice can turn into a telephone in mid-cue; on a bus it stays, marked in the mixer,
  until the bus is reset. What is blended in leaves no gap: the signal stays until the echoes are there. They change
  nothing that is saved.
- Effect chains of your own: "Store as preset…" in the menu of the tab "Effects" keeps one in a cue library, from
  where "+ Effect" adds it to any cue or bus, in any show. The library's "Edit …" renames and removes them, and they are
  exported and installed with it.
- Effects taken from a preset of a cue library follow it: when the preset changes on this computer, or a newer version
  of its library is installed, cues and busses that have it are brought up to date, also when a show is opened later. That is
  one step to undo, with a notice, and happens only in edit mode. The show keeps all of the effects, so it plays the same
  without the library, an older library never turns them back, and effects you changed yourself stay as they are. A line
  above the effects says which preset they follow or that they were changed, with buttons to go back to the preset, to
  store the change in it, which is asked first and says how many cues and busses change with it, and to detach from it.
- Commands for effects: `cue 7 set reverb wet 40`, `cue 7 live eq off`, `bus "Main" set reverb 2 decay 4`, `cue 7 add
  effects telephone` (or a chain of your own by its name), and for effect cues `insert effects`, `cue 8 set reverb wet
  40`, `set reverb none` (left alone) and `set targets bus-effects "Main"`. Several properties of a bus can be joined
  with `and`.
- OSC addresses for effects: `/cue/{no}/reverb 0`, `/cue/{no}/reverb/wet 40 3`, `/bus/{name}/eq/toggle` and so on switch
  effects of running cues and of busses and move their values, only as they play now, also in show mode.
- Live cues play a microphone, a line input or the audio of another program: with level, pan, sends, fades and ducking
  like a sound cue, until they are stopped or for a set time. The inspector shows the input's state and level, and a
  running cue whose input has no signal says so in red. Until it is stopped it is tinted purple with a full bar, like a
  cue in a loop.
- Inputs of the show ("Inputs" in the show menu, beside the busses). Settings › "Input routing" sets each to a device,
  channels and a gain on each computer: mono, or stereo with any channel for left and right.
- On Windows (10 version 2004 or later) and on Linux with PipeWire an input can be the audio of another program, such as a
  browser or a music player: a copy, in stereo, which is picked up again when the program is restarted. On Linux the
  program can also be taken over, so that it is heard only through jQ Player.
- A program as an input that also plays directly on the audio output, and so is heard twice, is warned of: in the
  inspector, in Settings › "Input routing", and once when a live cue plays it. Other outputs it is heard on are named
  there too, as is a program that is silent because it is muted in the system's volume mixer.
- Commands for live cues: `insert live`, `cue 7 set input "Mic 1"`, `set duration forever` (until stopped),
  `settings inputs open` and `settings input-routing open`.
- A live cue saved as a preset leaves its input out: a cue made from it takes the show's input if there is only one.
- The web remote shows live cues like the program, also that one has no signal.
- The web remote's cue list shows the bar of a looping cue in purple, like the program.
- The web remote shows disarmed cues struck through, in its cue list and on its soundboard, so it can be seen that they
  are skipped.
- Sound and playlist cues can go to several busses at once, each at a level of its own ("+ Send" in the inspector).
- The preview output has a level of its own (Settings › "Output routing"): a preview that plays follows the
  slider at once, and "Apply" keeps the level, per computer; closing without it takes it back. It changes nothing in the show.
- A mixer panel with a strip for each bus: fader, level meter and mute. In edit mode a fader sets the level saved in the
  show (a double-click: 0 dB); in show mode it only changes what is heard now, as muting always does, and a
  double-click brings it back to the saved level. The panel is hidden at first; it is switched on in the
  layout menu, and a key for it can be set in the settings.
- Volume cues can fade how loud their targets go to single busses ("+ Send" in the inspector), to a level or by a step,
  together with the targets' own level or instead of it: a sound moves from the hall to the foyer, for example. A target
  that does not go to a bus is left out there, and a reset cue brings the saved levels back.
- Volume cues can fade the fader of a bus, to a level or by a step. The saved level stays as it is; a paused cue holds the
  fader, and a stopped one leaves it where it is.
- OSC addresses for the busses: `/bus/{name}/volume` (also by a step and over a time), `/bus/{name}/mute` and
  `/bus/{name}/reset`.
- OSC addresses for the next item of a playlist (`/cue/{no}/nextitem`), a jump to just before the end
  (`/cue/{no}/jumpend`), stopping the preview (`/preview/stop`), and flags: `/cue/{no}/flag 1` or `0`, `/cue/{no}/flag "note"`
  and `/cue/{no}/flag/toggle`, also in show mode.
- Commands for the busses: `bus "Main" live volume -6 over 2`, `bus "Main" mute`, `bus "Main" reset` and
  `bus "Main" set volume -3`; `cue 1 add bus "Foyer" at -6` and `remove bus` for the busses of a cue, and
  `targets bus-fader "Main"` for a volume cue that fades one.
- Commands for the busses a volume cue fades its targets' level to: `cue 5 set bus "Foyer" at -10` (`at` is the step in a
  cue that goes by one), `add bus`, `remove bus`, and `set volume none` to leave the targets' own level alone.
- In the waveform dialog, dragging across the waveform selects a section: make it a vamp (V), a part of its own or
  silence, remove it (Del), let the cue start and end there, or play it and try its loop first.
- The waveform dialog plays a whole part with "Play part", and has buttons for undo and redo and to zoom to what is
  selected.
- Ctrl+Shift+D duplicates the selected cues linked, as Ctrl+Shift+V pastes linked; also for a soundboard button's own
  cue, whose context menu has "Duplicate linked" too. The settings list both keys, Ctrl+Shift+S and
  Ctrl+Shift+Z among the reserved ones.
- The start and the end of a fade between two parts can be dragged in the waveform dialog to change its length.
- Every fade has a curve editor: choose whether it moves evenly on the fader, in dB or in amplitude, then a ready-made
  shape (linear, S-curve, ease in, ease out) or draw your own with points, handles and by pulling the line. Fade-ins and
  fade-outs of sound cues can be listened to from there.
- Level-controlled ducking (inspector, "Mode"): instead of for the cue's whole run, the others are ducked only while
  its level is above a threshold, with attack, hold, release, hysteresis and a side-chain low cut. A meter shows the
  side-chain level against the threshold while the cue runs, and changes are heard at once. In the command line:
  `others-mode level`, `others-threshold -35` and so on. Where a level-controlled and a static ducker would duck each
  other, the static one gives way.
- Cues with sound can ignore exclusive and ducking of other cues (inspector, "Other cues"; in the command line
  `ignore-others on`): an atmosphere plays on at its level whatever starts. On a group it counts for all in it. Stops,
  volume cues and FADE ALL still reach them.
- The fade-in and the fade-out of a cue each have a curve of their own.
- FADE ALL, panic, and the fade or ducking of the other cues when a cue starts have curves you can choose.
- Curves can be stored as presets in your cue libraries and shared with them. A cue keeps its curve when the preset
  changes and offers to update it.
- Commands take curves for the fade-in, the fade-out and the other cues, with a domain and a shape or the name of a
  preset: `cue 1 set fade-in-curve fader ease-out`, `cue 1 set curve "Slow burn"`.

### Changed

- Jumps forward, back and to before the end say everywhere that they move within the file, by its time and not by that of
  playback: buttons, keys, position cues, command line and web remote. What they do is as before.
- The tabs of the settings are sorted anew: cue libraries are under "Show", MIDI, OSC and the web remote under "External",
  keys and redundancy under "System". "Media files" is now "Files & memory" and has the warning about disk underruns, which
  was under "Audio device". The icons are all of the same weight.
- The preview's channels are chosen from a list of the device's pairs (1/2, 2/3, 3/4, …) in Settings › Output routing,
  instead of typing the first channel.
- Applying another audio device in the settings while cues are running offers to stop them, instead of only refusing.
- The lists of audio devices in the audio menu and the settings, and that of programs in Settings › Input routing, follow
  by themselves what is plugged in and what plays, with WASAPI on Windows and PipeWire on Linux. The buttons that search
  again stay, for the other audio systems and as a backup.
- What is switched on or off has a switch everywhere: in the show menu, the settings and the waveform editor some of it
  had a checkbox. Checkboxes are only for ticking entries of a list and what goes with it.
- The path of the show file in the show menu fills its lines instead of breaking at dashes and spaces.
- An OSC cue that sends to this jQ Player itself no longer does anything there, and a notice says so. OSC of other
  programs on the same computer is taken as before.
- On Linux, the audio runs with real-time priority where the user may use it (on most systems as a member of the group
  `audio` or `pipewire`), so small buffers hold on a busy computer.
- The web remote has the low transport also on a phone held sideways, so the cue list is seen.
- FADE ALL pressed again no longer starts the fades under way anew and makes them longer: only what started since the
  first press gets the whole time. A cue that fades out over less time than FADE ALL keeps its own end too.
- GO, FADE ALL, PAUSE ALL and STOP ALL, and the buttons that fade or stop the soundboard, act as the mouse or a finger
  presses them, no longer as it lets go, also on the web remote.
- Shows and cue libraries have a new file format. Shows of older versions are converted when they are opened: they count
  as unsaved, their file stays as it is until you save, and the first save keeps a copy of it beside the show
  (`Show.format-5.jqshow.bak`). If that copy cannot be made, nothing is saved. This is one way: 0.10 and older can open
  neither shows nor libraries saved by this version, only the kept copy, once its name no longer ends in `.bak`.
- A show has busses instead of outputs (show menu › "Busses"), up to 64, in an order you choose. Each output of an existing
  show becomes a bus at 0 dB.
- **Set the output channels of your shows again:** which channels an output played on is not taken over from older
  versions. Every bus plays on channels 1/2 until you set it in Settings › "Output routing", once for each show and
  computer.
- Which channels of the audio device a bus plays on is set in a matrix (Settings › "Output routing")
  instead of one channel pair: the left and the right of each bus go to any channels, each at a level of its own, also as mono on one
  channel. As before, it is kept per computer and show. Below it, each channel has a
  fader and a meter of what it plays, and there is an overall fader for the whole matrix. They are added to the
  levels in the matrix. Crosspoints and faders are heard as you change them; "Apply" keeps them, closing without it takes
  them back.
- Ducking is now set on each cue only. The show has "Exclusive mode" (show menu) in place of its choice of what other
  running cues do when a cue starts: a show that faded them out has it on, one whose default was ducking opens with it
  off.
- A ducking cue now lowers the others for as long as it runs, also those that start later: they begin at the lowered
  level. Only what the same GO starts is left alone. Of two cues that would duck each other only one gives way: the one
  that started first.
- "All running cues of a bus" as a cue's target, and "same bus" for what a starting cue does to the others, take the
  place of the same choices by output. They reach every cue that shares any bus.
- In the command line `output` is now `bus` (`cue 1 set bus "Main"`, `targets bus "Main"`, `others-scope bus`), and
  `settings outputs open` is `settings busses open`; `settings output-routing open` opens the matrix. Lines noted down
  with the old words no longer work.
- The curves `s` and `db-s` of the command line are now typed as `s-curve` and `db s-curve`.
- A cue on channels the audio device does not have no longer fails: it plays on silently, and a warning names it. The same
  warning comes for a cue whose busses are all muted or silent.
- A cue on a bus that the show does not have plays on the main bus, no longer on channels 1/2.
- "Reset" also brings all busses back to their saved levels and effects and unmutes them.
- The fade curve "slow at the bottom" is gone. Fades that have it get the ease in or ease out that sounds the same; only
  a volume cue with it that fades up to a level comes up a little differently.
- Fading out a single running cue takes the time of FADE ALL, no longer the cue's own fade-out time. The trigger option
  "Fade out (own fade-out time)" still uses that.
- The settings are no longer kept for other versions of jQ Player: after an older or newer version has saved them, what
  this one cannot read is back at its default. That goes for the exclusive mode offered for new shows too.
- **Choose your MIDI input again** (Settings › "MIDI"): it is not taken over from older versions. The step of the volume keys
  and the level of the signal that keeps the audio output awake are back at their defaults as well.
- The soundboard has a toolbar of its own in edit mode: add, copy, cut, paste, duplicate and delete for the selected
  button. The cue list's toolbar acts only on the cue list, and selecting a button takes the selection from the list; the
  clipboard is shared.
- The default layout for editing no longer shows the running cues, so the inspector is as high as the cue list. Switched on
  (Ctrl+L), they come beside the transport. A layout you have changed stays as it is; the layout menu brings back the
  default.
- The main window can't be made smaller than 1170 × 690, where the default layouts fit, or than the screen if that is
  smaller.
- Every panel has a least size in which its content fits, also in a window of its own. In a narrow cue list the buttons
  that add cues show only their icons, and the soundboard's "Fade board" and "Stop board" say only "Fade" and "Stop"
  before their row would wrap. In a window too small for all panels the transport keeps its height and the others share
  the rest.
- Enter and Space hold the focused soundboard button as the mouse does: it starts as the key goes down and, with a release
  trigger, is released as it goes up.
- The commands `delete`, `cut` and `ungroup` leave the same cue selected as the keys do.
- The cue list's context menu is tidied up: copy, cut, paste, duplicate and delete are a row of buttons at its top, and
  below it shows only what the selected cues can do. Replacing or swapping with the clipboard is in the toolbar.
- "Duplicate linked" is in the cue list's context menu for every cue that can be linked.
- "Paste linked" has moved from the toolbar's link menu to its paste menu.
- A right click beside the cues (below them or on the header) opens a menu of the list's own in edit mode: add, paste,
  select all, renumber.
- The soundboard's context menus are shorter: an empty cell's has "Add" and "Action" as submenus, a button's has the
  same row of buttons at its top and leaves out what the button can't do.
- The waveform dialog is tidied up: what changes the whole cue is always at the bottom left, what changes only the
  selected part, vamp, mark or section beside it. Cue, parts, vamps and marks each have a labelled lane of their own.
- The waveform dialog hides the source file above the timeline until the first split; "Show source file" shows it.
- The tooltips of the waveform dialog are much shorter.
- A click on the waveform sets the cursor; parts are selected and moved by their blocks in the "Parts" lane.
- The inspector of cues that act on others shows what the cue does first and what it acts on below, as the action decides
  which targets there are.
- Cues copied, cut or duplicated together act on each other's copies instead of the originals. What was not copied stays
  their target, and linked copies share the targets of their originals.
- A playlist item keeps its normalization when it gets another file, as sound cues do while automatic normalization is off.
- Long texts in the status column of the cue list go onto two lines instead of over the column's edge, also on the web
  remote.
- The choice "after a time (post-wait)" for when the next cue follows is now called "after the start".
- The web remote's soundboard names an untitled cue by its full type and shows only the time of a running one, like the
  program.
- The German texts use the terms of mixing desks and plugins: "Preset" (was "Vorlage"), "Vorhören" everywhere (was
  partly "Preview"), "Fade" and "ausfaden" (were "Blende" and "ausblenden"), "Send-Pegel" (was "Pegel zu Bus"),
  "Trigger" (was "Auslöser", "Auslösen"), "Dropouts" (was "Aussetzer"). The settings are still found by the old words.
- Text fields also copy with Ctrl+Insert, paste with Shift+Insert and cut with Shift+Delete, and redo with Ctrl+Shift+Z.

### Fixed

- A scroll that goes on by itself, as after a swipe on a touchpad or with a free-spinning mouse wheel, no longer goes over
  to another area when the pointer is moved there: it stays with the area it began on and ends when the pointer leaves that.
- On Windows, a finger laid on the touchpad stops a scroll that glides on, as in other programs. A tap that does so is no
  click.
- The progress bar goes to the new place at once and stays there when jumping in a cue that keeps its pitch at another rate.
  Before, it went back to the old place for a moment, and elapsed and remaining time were up to 0.2 s off after the jump.
- Leaving a vamp or loop, or jumping, in its last moments before the end of the cue no longer clicks: the blend takes its
  full time, with the start of the loop going on under it.
- Items added to a playlist, taken out or moved while it plays no longer make it go on at the wrong place: the item after
  the one that plays comes next, also when a repeating playlist is on its second pass or later or is shuffled, and
  triggers set to certain passes come on those.
- Leaving a loop during its delay right after a jump, or jumping from that delay to just before the loop's end, no longer
  clicks: what still fades out there does so to its end.
- A cue that a "Stop all" cue has just stopped, or a volume cue has just faded out, can be started again right after
  that. Before, it could count as still running, so nothing was started.
- A cue loaded or started at a time within its fade-in shows the level it has there while it is paused, not its full level.
- On Linux, a menu opened by a right click has the keyboard: the arrows move in it, and Esc closes it if set so, where it
  was a panic with the menu left open.
- Toggle groups, tabs and sliders outside dialogs, as in the inspector, take the arrows, Home and End once Tab has reached
  them. Before, these keys still moved the selection in the cue list or opened and closed groups.
- Round buttons, such as layout and settings in the header, show the focus ring when Tab reaches them.
- "Take back GO (oops)" takes back what every kind of cue has done, not only what it started. Levels, pans, rates, sends,
  effects and busses fade back to where they were, and are there at once with a second oops; a fade-out goes up again; a
  loop that was to be left holds again while playback is still in it; jumps, pauses and stopwatches are undone. A cue that
  was stopped or has faded out plays on where it stopped, with the level, loops and all else it had then, and one that was
  started again goes on where it was before. Before, a faded value stayed where it was, and a stop could not be taken back.
- An oops that comes too late, as the cue has ended by itself or has only sent OSC or MIDI, leaves the playhead where it is
  and says so.
- On a cue that repeats, an oops takes back the last GO on it, such as a pause, not the one that started it.
- Starting a show at a time at which a cue is just fading out: if the cue keeps its pitch at another rate, it is heard to
  the end of its fade. Before, it was missing.
- An audio driver that hangs while the output is opened no longer holds the program up for good: after 10 seconds it goes
  on without sound and says so.
- The box of a cue made from a preset names every field that differs in words, no longer some as in the show file.
- A compressor or limiter of a bus lets go over its release when the sound ends, not all at once, so the next sound does
  not begin louder than it should.
- Effects no longer take many times more processing power while a very quiet tail fades away.
- A cue deleted while it waited to start no longer keeps the show running unseen.
- OSC to a device by its name goes on when the name cannot be looked up for a while, and messages held up by that for more
  than 5 s are not sent late.
- `undo 5` says how many steps were taken back when one of them could not be.
- Saving keeps the permissions of the show file on Linux and macOS.
- Files copied into a show at the same time whose names differ only in capitals no longer end up as one file on Windows
  and macOS.
- Web remote: old requests of devices that are gone no longer keep new ones from joining, and a device is told when an
  action was not carried out because the network held it up.
- Waveform dialog: keys that change something wait while a part is dragged.
- Opus files begin with their sound. Before, they had 6.5 ms of silence at the start, which a loop over the whole file
  repeated. Marks, loops and times set in an Opus file now lie 6.5 ms later in its sound; set them again where that
  matters.
- Ogg Vorbis files with surround sound no longer play distorted.
- A MIDI device that is unplugged, or goes for another reason, is noticed, told and connected again by itself once it is
  back, also while cues play. Cues that a held note keeps playing are let go. Before, it stayed dead until another port was
  chosen in the settings.
- On Linux, a JACK server that does not answer can no longer hold up the program. Before, it was asked whenever the audio
  devices were listed, and with an audio system or a JACK device chosen in the settings also whenever the output was
  opened, even if the audio system was another one, and waited for without a limit.
- When two cues end at the very same moment and the end of one fades or stops the others while that of the other starts a
  cue, the cue started first now always comes first. Before, it was up to what had played earlier whether the new cue
  was heard.
- The memory a starting sound needs for playing is there beforehand. Before, some of it was only asked for while the audio
  was due, which with hardly any memory left on the computer could have led to a dropout.
- The fades at both ends of a part can no longer overlap: dragged or typed, one ends where the other begins. A fade can now
  also take more than half of its part, and is heard as long as the waveform dialog shows it.
- On Linux with PipeWire, a buffer size chosen in the settings takes effect also while other programs are playing on the
  device. Before, a device in the "Pro Audio" profile kept the size of the program that had come first.
- On Linux with PipeWire, virtual devices that name only the positions of their channels have all of them, not just 2.
- On Linux with ALSA, a buffer size the audio device cannot do no longer leaves the show without its output: the nearest
  one it can do is used.
- A volume cue changed to "Fade to level" starts at 0 dB instead of without a level, which was silence.
- In show mode, a right click beside the cues (below them or on the header) no longer opens the menu of the selected
  cue.
- A value outside its allowed range in a settings file edited by hand no longer makes the program refuse every change of
  the settings: it is brought into its range or set to its default.
- A damaged entry in the files of the web remote's devices, the shows opened last or the library settings costs only
  itself, not all the others.
- A pause cue for a bus no longer holds playlists whose pre-wait still runs, as it never held other cues in theirs.
- Stopwatches and soundboard pages with a space before or after their name are found by OSC and commands, as busses are.
- `add marks` and `remove marks` on the command line round marks to the millisecond and drop doubles, as the waveform
  dialog does.
- Show files and cue libraries whose extension is in capitals (`Show.JQSHOW`) are opened from the file manager and found
  in the libraries folder too.
- A slider pressed with the mouse no longer takes the keyboard: the keys go on doing what they do in the window. Tab still
  brings you to it.
- Upper and lower case no longer count in any OSC address (`/Go`, `/playhead/nextScene`), as already in those of cues.
- The fields for the fade of the other running cues, in the inspector and the show's settings, and those for the level limits
  stop at what a show may have. Before, more was refused with an error.
- In the waveform dialog, setting the fade-in to the cursor behind the cue's end makes it last until the end, as dragging it
  does. Before, it became longer than the cue.
- The web remote's soundboard shows a playlist as running also in the gap between two items, as the program does.
- The web remote names a cue without a number by its title in quotes, or as untitled, as the program does. Before, a
  line such as "after …" could name nothing.
- The About dialog's list of libraries has its headings and notes in the chosen language; in English they were German.
- A level, pan or position changed in the moment a cue is being paused no longer clicks.
- A loop over the whole file no longer clicks where it wraps: the sound was cut to silence there and faded in again.
- Leaving a vamp at once or at a marker, or jumping, to the very end of a cue no longer clicks, nor does leaving one in
  the last moment of the cue.
- A jump within a long cue to a part that is not loaded yet no longer leaves a short hole with a click: the old place plays
  on until the new one is there.
- A jump or the wrap of a loop while an earlier jump still crossfades no longer cuts off what was fading out.
- A fade-in longer than a loop goes on through its passes. Before, the level jumped to full with the first repeat.
- A loop of a wait, volume or other cue with a duration and a go-to or start cue that starts it again (follow at its
  end) goes on. Before, it broke off after the first time, as the cue counted as still running.
- Starting a group anew (second trigger "Restart") no longer crashes the program while a cue outside it is still to
  start a cue that was moved into the group meanwhile.
- A playlist that loses its last items or its repeat while it plays starts the cue that follows it once it is over.
  Before, nothing followed.
- A chain that stops a cue and starts it again (a stop cue followed at once by a start or go-to cue) plays it from its
  start. Before, the cue only stopped, with the notice that it was already running.
- Deleting the only running cue of a group, or moving it out of the group, no longer starts the cue that follows the
  group.
- Moving, adding or removing items of a playlist while it plays no longer gives the item that plays the gain, pan and
  speed of another one.
- A paused cue whose pan or speed was being moved goes on with that move when it is resumed, also if another cue was
  loaded or started at a time meanwhile. Before, it stayed part-way.
- Start cues whose targets lead back to them in more than one way without taking any time no longer freeze the program.
- Loading or starting a cue at a time counts right behind a cue that is shorter than the time before its end at which
  the next one starts: that one starts with it, as after a GO. Before, it started at its end.
- A fade, pan, rate or effect cue passed while starting at a time is listed once among the running cues, not twice, if it
  moves both a cue that ran already and one that the start brings.
- Loading or starting a cue at a time goes on right behind a group that is empty or whose cues take no time. Before,
  what follows such a group began only at the time loaded, or at the next event before that.
- Starting a cue at a time says so if its file can no longer be read. Before, nothing played and nothing was said.
- While a group with only a wait cue in it runs and its next cue is still to come, settings that open the audio device
  again are refused, as while other cues run. Before, the next cue was never started.
- Loading or starting a cue at a time makes the jumps on its way that go by some seconds or to the next mark from where
  the cue is then. Before, such a jump set off by the end of another cue could go by an earlier position.
- The command line no longer suggests `selected`, `playhead` and `running` after `cue` in a choice such as
  `playhead + cue`, where they were then refused.
- A long text pasted into the command line by mistake no longer freezes the window.
- A number of more than 38 digits on the command line is refused. Before, a step by it was announced and nothing came of it.
- A sound file that changes while its loudness is being measured, such as one that is still being exported, is measured
  again. Before, normalizing could go by the unfinished file.
- On Linux, media files that went missing because a folder above the media folder was renamed are found again by themselves
  once it is back.
- A flood of OSC that never ends, for example cues that set each other off through this computer's own port, no
  longer takes up more and more memory and time.
- A show opened through a link (symlink) is saved in the file the link leads to. Before, saving put a new file in the
  link's place and the file itself stayed as it was.
- RF64, BW64 and Wave64 files are always read as what they are. Before, about one in ten was refused, or taken for an
  MP3 with noise in it, depending on its samples; so were a few files of formats that cannot be read.
- The sound of a video, or of an M4A file with chapters or a cover as a picture track, is also there behind the end of
  the picture or the last chapter when a cue starts there, jumps or loops. Before, it was silent from there on, unless
  the file was played straight through.
- M4A and MP4 files with AAC sound at 88.2 or 96 kHz play at their own speed and pitch. Before, they played at half
  speed, an octave too low, and were cut off.
- AAC files (.aac) are played to their end and show their real length. It was guessed from the beginning of the file, so
  one that begins with a loud passage was cut off, by up to half.
- MP4 and M4A files in fragments (as recorded from streams) no longer count as 0 seconds long, by which every time set
  in their cues was reported as lying behind the end of the file.
- On Linux with PipeWire, connecting, losing or changing the preview device no longer makes the main output drop out for
  a moment.
- The playhead, GO and the running cues no longer rarely show what was a moment ago until something else changes,
  after an edit at the same moment as an action (by OSC or MIDI, for example).
- On Linux, opening another show or switching off "Keep awake" no longer fails with an internal error if the desktop
  was restarted meanwhile, and a desktop that does not answer can no longer hold up the show.
- Cleaning up the media folder no longer offers a file for deletion that cues play through a link (symlink), be it to
  the file or to a folder above it.
- With "Normalize on import", a cue that is undone or deleted before its file is measured has its offset when it comes
  back, and an edit made in the moment its file is measured no longer takes the offset away.
- A GO on a cue whose file is not loaded yet no longer holds the program up, STOP ALL included, when the file's drive
  or network folder does not answer: after 2 seconds the cue is reported as failed, and it can be started again once
  the folder is back.
- On Linux with X11, two keys released at the same moment no longer leave the first one counted as held. Before, its
  next press did nothing (Ctrl+S, for example, or GO), and a cue that a key holds could play on.
- Loading or starting a cue at a time no longer holds the program up without end while the length of a file is still
  being read from a drive or network folder that does not answer; it goes on after 2 seconds.
- Web remote: a GO tapped while the network stood still is no longer carried out once it is back. Before, it could come up
  to 20 seconds later, although the page had long said that the connection was lost. And a GO or stop no longer waits
  behind previews whose files do not answer.
- Web remote with a keyboard: holding Space or Enter after GO was clicked gives one GO, no longer a second one as Space
  is let go of or one after the other for as long as Enter is held.
- Web remote: a device that had to ask to join again after the program was restarted no longer goes on showing the cue list
  from before.
- Web remote: in long shows the page of a tablet keeps up while cues run. Before, every row of the cue list was worked out
  anew some 20 times a second, so that with 2000 cues even STOP ALL came late.
- Web remote: devices show a change up to 40 ms earlier.
- Web remote: a preview on a device plays on after a pause of more than two minutes.
- Web remote: Enter, or "Go" on a phone's keyboard, sends the request to join. Before, it only left the field.
- Dragging the start of a part that ends within the first 10 ms of its file no longer closes the program.
- A slider in the inspector that is still held when another cue is selected (by GO, for example) keeps its new value.
  Before, the cue went on playing with it while the show and the inspector had the old one. Switching to show mode
  meanwhile takes the value back, in what plays too.
- The note in the audio device menu that show mode is locked wraps instead of running out of the menu.

## 0.10.0 – 2026-12-22

### Added

- Sound cues can play parts of their file in any order, repeated, with silence between them and each at its own level,
  without changing the file. The waveform dialog arranges them: split (S), remove (Del), duplicate (Ctrl+D), move
  (Alt+←/→ or by dragging the part's header), trim their edges, insert a stretch of the file, and "Play the join".
- Each join of two parts has a crossfade or, where the music runs on at another level, a level fade, whose length and
  place around the split can be set; a yellow line sets a part's level. "Vamp this part" puts a vamp over a part.
- Start, end, marks and vamps move with their material when parts are split, moved, repeated or removed. The waveform
  dialog lists position cues that jump to a time or mark of the cue that has moved.
- The inspector shows how many parts a cue plays and the range of their levels; its waveform shows the arranged sound.
- `set parts 0 thru 16 + 24 thru 40 x2 + silence 1.5` on the command line sets the parts of a sound cue, `set parts
  none` plays the file as it is again.
- Playlist items have a waveform too: the waveform button in an item's row in the inspector opens the waveform dialog
  on it, to set its start, end and fades by ear and arrange the parts of its file it plays, as for a sound cue
  (`cue 8 item 3 set parts …` on the command line).
- "Reset parts" in the waveform dialog removes all parts of a sound cue or playlist item, as `set parts none` does on
  the command line: the file plays as it is again, from where the cue began to where it ended.
- Each vamp in the waveform dialog has a button to hear its loop point: 2 s up to the vamp's end, the jump back as the
  show makes it, and 2 s from its start.
- A start cue that starts its targets later in their file can fade them in there over a time of its own, or let them
  fade in as their file has it (`start-fade`, `start-fade-time` on the command line).

### Changed

- In a zoomed-in waveform, dragging the start, end, a fade, vamp or mark, or the cursor, to a side of the view
  scrolls it along, so a handle can be moved anywhere in one go.
- A number field's up and down arrows step on press and keep stepping while held, all in one undo step.
- A cue's fade-in and end fade now sound as if they were part of its file: a cue loaded or started at a time inside
  one, or moved into it by a jump or position cue, is heard at the level the fade has there, and a jump out of it at
  full level. Fades of fade cues come on top and no longer end the end fade. A start cue that starts its target later
  in the file still fades it in from there, as before.
- The preview plays a cue's fade-in and end fade as the show does: in the inspector, the waveform dialog and on remote
  devices.
- Enter in the inspector's number, title, script and flag note fields leaves the field, so the keys work the cue list
  again (the details field still starts a new paragraph).
- Enter in the settings search leaves the field and keeps what it found instead of clearing it; Esc clears the search
  and leaves the field too.
- The settings search has a clear button while something is typed in it.

### Fixed

- A long MP3 file could click once, about 1.4 s in, when its beginning had to be read from disk again while it was
  open.
- The progress bar of a running cue lines up with the volume and pan bars under it, also on the web remote.
- In the waveform dialog, a mark's handle sits above the scrollbar, so grabbing it no longer scrolls the waveform
  instead.
- Ctrl+F in the settings dialog finds the search field again after a click somewhere in the dialog or after Enter
  left the field, and the arrow keys in the library dialog still pick presets after such a click.

## 0.9.1 – 2026-12-20

### Changed

- Keys and MIDI controls for the selected cue act on all selected cues, as OSC and the command line did: pause, stop,
  fade, jumps, volume, pan and rate steps and so on. Preview and "Playhead to selected cue" take the first one.
- Several cues can be selected in show mode too: Ctrl- and Shift-click, Shift with the arrow keys, Ctrl+A. The context
  menu then flags all of them.
- `/cue/selected/start` and `restart` also start selected cues inside groups and that of a selected soundboard button, as
  the key does; so do `selected start` and `selected restart` on the command line for cues inside groups.
- Toggling the pause of several cues (key, MIDI, OSC, command line) pauses them all if any of them plays, otherwise it
  resumes them all.
- "Duplicate" copies all selected cues, not just one.
- A group selected together with cues inside it counts as the group, e.g. when arming, flagging, grouping or pasting.
- With selection and playhead linked, the Down key goes past the last cue to the end of the list, as "Playhead forward"
  does.
- "Reset show" in the app menu is now called "Discard changes", as only this reset undoes unsaved changes.
- OSC, MSC LOAD and the command line can put the playhead on a cue inside a group: it goes to the group, as with "Go to".
- MSC STOP, RESUME and RESET also find cues inside groups.
- `/go "12"` (the number as a string) takes patterns, `selected`, `playhead` and `running`, as `/go/12` does.
- Cue numbers in "Go to", OSC and MSC never mean a scene. If a cue of the main list and one inside a group have the same
  number, the one of the main list is meant.
- A soundboard button whose cue or page was deleted says so when it is pressed, whether by click, key, MIDI, OSC or on a
  remote device.
- OSC arguments are read alike in the inspector and on the text port: `0,5` and `1e3` are numbers, and `\"` in quotes is a
  quote.
- The warning that a hotkey is reserved goes by the keyboard layout in use.

### Fixed

- Jump back, forward and to the end did nothing on a group; they now jump in the cues inside it.
- A MIDI control assigned to several soundboard pages opened the last of them; it now opens the first, as a hotkey does.
- A cue that plays while held stops when the MIDI control or OSC button is released, even if its trigger or settings were
  changed meanwhile.
- The key for "Load at a time" opened the dialog for cues that can't be loaded (those inside groups or on the
  soundboard); it now does nothing there, like the menu entry.
- Start, stop and pause cues no longer offer scenes as targets.
- "Duplicate" in the dialog of a soundboard button's group now selects the copy, as everywhere else.
- Tooltips close when the pointer moves onto another window, also one that lies over the control (Windows).
- Menus and popovers (the show, audio and stopwatch popovers, for example) close when you click outside the window, in
  another program or another window of jQ Player.

## 0.9.0 – 2026-12-20

### Added

- Command line, as on light desks: type `cue 12 go`, `cue 1 thru 5 set volume -6` or `running fade over 3`. Open it with
  Ctrl+K or from the layout menu.
  - It shows what Enter would do, suggests what can come next (Tab accepts), offers corrections for a wrong line and
    lists what was done. `help` explains the commands.
  - `set` changes any setting of a cue in the show, `live` only how it plays now (`cue 1 live volume -6 over 3`). `and`
    joins several changes; each line is one undo step.
  - Cues can be given as ranges and lists (`cue 1 thru 5 + 8 - 3`) or as `selected`, `running` and `playhead`.
  - It also inserts, deletes, moves, copies, groups and links cues, edits playlists, marks, vamps, targets and messages,
    moves the playhead, finds cues, opens panels, and opens and saves shows.
- "Take back GO (oops)" fades out what the last GO started, including its follow cues, and puts the playhead back on its
  cue. Pressed again during the fade, it stops at once.
- "Load at a time…" in the cue list's menu loads or starts a cue as if its GO had been that long ago, with fades, loops,
  follow cues and level changes where they would be. MIDI and OSC cues on the way send nothing. A loaded cue waits
  paused until its next GO. It can be given a key in the settings.
- "Reset show" in the app menu stops everything, puts the playhead on the first cue, resets the stopwatches and undoes
  all unsaved changes; Undo brings them back. "Reset (stop, playhead to the top)" leaves the show's changes alone.
- Volume, pan and rate cues can change by a step from the target's current value, e.g. 3 dB louder or 5 % slower. On a
  soundboard button this makes a "louder" or "quieter" button.
- Cues can be disarmed in edit mode (context menu, inspector or D): they stay in the list but are skipped.
- Cues can be flagged with a note, also in show mode (context menu, inspector or Ctrl+M; press it twice to write the note
  at once).
- Ctrl+F searches the cue list: numbers, titles, notes, script references and flag notes, also inside groups.
- Groups can hold groups, up to three levels deep.
- The cue list has a context menu in show mode too.
- In edit mode, the volume, pan and rate keys change the selected cue itself, so you can set levels by ear while it
  plays. In show mode they still change only what is playing.
- More actions for keys and MIDI controls: take back GO, reset, playhead to the next or previous scene, the running
  cue or the selected cue, "Keep cue" and "Halt follow cues". The shortcuts on the selected cue (preview,
  pause, stop, fade, jumps, level steps …) can now be put on MIDI controls too.
- More shortcuts, which can be changed in the settings: edit or show mode (Ctrl+E), full screen (F11), jump to the cue's
  target (Ctrl+J), inspector (Ctrl+I), running cues (Ctrl+L) and soundboard (Ctrl+B). The other panels can be given a key
  too. Shortcuts you already use on these keys, D or Ctrl+M are kept, but a cue's or button's hotkey on one of them no
  longer works, and the cue says so.
- New fixed keys: Ctrl+W closes the show, Ctrl+D duplicates, Ctrl+Right and Ctrl+Left open and close all groups, Ctrl+,
  opens the settings.
- In the waveform dialog, I and O set the start and end, and M sets a mark.
- Soundboard buttons can take back a GO, reset the show, load or start a cue at a time, and move the playhead by scenes or
  to the running cue.
- Web remote: "GO from here" on a picked cue. A device's keys can also take back a GO, reset, and move the playhead by
  scenes or to the running cue.
- OSC:
  - New actions: `/oops`, `/reset`, `/reset/edits`, `/go/{no}`, `/playhead/nextscene`, `/playhead/previousscene`,
    `/playhead/running`, and for a cue `loadAt`, `startAt`, `armed`, `keep`, `cancelfollow` and `preview`.
  - `/fade/{s}` and `/cue/{no}/fade/{s}` fade out over the given seconds.
  - Volume, pan, rate, transposition and position take steps (`/cue/{no}/volume/+ 3`).
  - Messages can address `selected`, `playhead` or `running` cues, several by a pattern (`/cue/2*/stop`), or one by an ID
    that stays when it is renumbered (`/cue_id/{id}/…`; "Copy OSC ID" in the cue list's menu).
  - More of QLab's addresses work, such as `/hardStop`, `/playbackPosition/…`, `togglePause` and `sliderLevel`.
  - Settings › OSC can limit the senders to certain IP addresses and receive plain-text OSC on a port of its own. Both are
    off by default.
- MSC: LOAD, STANDBY+, STANDBY-, SEQUENCE+, SEQUENCE- and RESET are understood.
- The taskbar button blinks while jQ Player needs you but another program has the keyboard (on Linux depending on the
  desktop, not under Wayland).

### Changed

- OSC: `/cue/{no}/go` now puts the playhead on the cue and GOes, as in QLab. To start a cue without moving the playhead,
  use `/cue/{no}/start`.
- Starting a paused cue again (GO, hotkey, MIDI or OSC) now resumes it and the cues its GO started, whatever its second
  trigger. Before, the default ("ignore") left it paused.
- Groups open in the cue list itself instead of a dialog, and their cues are edited and dragged like any other. Right and
  Left open and close the selected group. The group dialog of a soundboard button works the same way.
- The "Go to" field always moves the playhead; the selection goes along only if it follows or is linked.
- Shortcuts you had put on a key that is now fixed are removed: Right, Left, Ctrl+Up, Ctrl+Down and the new ones above.
- Holding a key down also repeats moving the playhead, turning soundboard pages, undo and redo.
- OSC commands for running cues also find cues inside groups, and upper and lower case no longer matter in cue numbers for
  OSC, MSC and "Go to".
- A panel switched off and on again comes back where it was and at its size.
- Notices show how long they will stay, and wait while the pointer is over them. Plain information is no longer shown as a
  warning, and a request for web remote access stays until you deal with it.
- The actions of a soundboard button are listed in groups.
- Shorter explanations in the settings, tooltips and messages. Empty fields say what they stand for, such as "off" or "end
  of file".
- The buffer size is given in samples instead of frames, and "Keep device awake" is now "Keep audio output awake".

### Fixed

- Settings saved by a newer version no longer reset all settings to their defaults: only what this version cannot read is
  left out, and it stays in the settings file.
- What you do by key, click, MIDI, OSC or web remote shows at once instead of up to 50 ms later, and holding Up or Down
  with linked selection and playhead no longer stalls and then jumps several cues.
- With "Selection follows playhead", the arrow keys, Home, End and the mouse wheel no longer move the playhead.
- An MSC GO refused by the GO lockout no longer moves the playhead.
- A pan or rate step on a playlist no longer overrides the next items' own pan and rate.
- Holding Delete in show mode stops only one cue.
- Number and time fields take only valid characters, and empty ones step from the value they show instead of 0.
- A start or end time past the end of the file is set to the file's length.
- Follow arrows are drawn correctly while a scene marker is dragged.
- The edge of an overlay stays visible at any opacity, and on Windows the red keyboard warning fits its corners.
- Linux: an open dialog no longer darkens the desktop around the window.

## 0.8.0 – 2026-12-15

### Added

- Soundboard: a panel of buttons that start sounds at once, whatever the cue list is doing. It is hidden at first;
  the layout menu shows it. It belongs to the show and has as many pages as needed, each with its own name, color and grid.
  - A button has a sound (or another cue) of its own or starts a cue of the list. Pressed again while it plays, a
    sound starts over; the inspector changes that and everything else, as for any cue.
  - In edit mode, audio files are dropped onto the cells, and buttons are dragged to another cell or page. "Put on the
    soundboard" in the cue list's menu adds buttons that start the selected cues, and so do cues dragged by their
    handles onto a cell; with Ctrl held they become copies of their own.
  - Buttons and pages can have a hotkey and a MIDI trigger, which work whichever page is open and with the panel
    hidden. "Next soundboard page" and "Previous soundboard page" can be given keys and MIDI controls in the settings.
  - "Fade board" fades out what the soundboard plays and "Stop board" stops it at once; both leave the cue list alone.
    In the running cues, also on the web remote, its cues have the soundboard's icon where others have their number.
  - On a touchscreen (Windows), several fingers press and hold several buttons at once, and swiping scrolls the grid.
  - Instead of starting a cue a button can do something else: GO, FADE ALL, PAUSE ALL, STOP ALL, move the playhead, fade
    or stop the board, or open a page.
  - Web remote: devices that may operate the show get the soundboard too. Several fingers press and hold several buttons
    at once, and a held sound ends when its finger lifts or the connection is lost. Each device turns its own pages or
    follows the program's, and "Arrange" moves the buttons on that device only, until they are reset.
  - "Other running cues" can be limited to the soundboard (inspector), so one jingle fades out another while the cue
    list plays on.
  - OSC presses and releases buttons (`/board/press/{page}/{cell}`), fades or stops the board (`/board/fade`,
    `/board/stop`) and turns the pages (`/board/page/next`, `/board/page/previous`, `/board/page/{page}`).
  - Shows with a soundboard cannot be opened by earlier versions.
- Cues with a hotkey or MIDI trigger are loaded ahead wherever they are in the list, so they start at once. How much
  memory this may take is set under "Media files" in the settings; "Keep loaded" (inspector, "Trigger") gives a
  cue priority or keeps one ready that is started by OSC.

### Changed

- Starting a cue that is not loaded yet no longer waits until its file is decoded.

### Fixed

- A cue list narrower than its columns scrolls diagonally with a touchpad or a finger, not only in one direction at a
  time.
- The buttons in the title row of a panel in its own window react to every click on Windows.
- Drop-down lists and menus no longer grow across the window with a very long cue name; it is cut off instead.
- On Linux, memory of sounds no longer loaded is given back to the system: before, the program went on taking as
  much as it had ever needed, also after the memory for loading ahead was lowered.

## 0.7.0 – 2026-12-10

### Added

- A new show is set up in a dialog: its name and folder, whether it gets a subfolder of its own, a new or an
  existing media folder, and under "More settings" those of the show menu (effect on other cues, cue numbers,
  level limits, normalization). The next new show starts from the same choices.
- In the waveform dialog, pinching with two fingers on a touchpad or touchscreen zooms the waveform.
- The shows opened last are listed on the start screen and in the app menu ("Recently opened"). Single shows can be
  taken off the list on the start screen, and the whole list can be cleared.
- "Close show" in the app menu closes the show and goes back to the start screen, which the next start shows as well.
- The next cue can start some time after the end of a cue ("after the end", in seconds). What was called "after the end"
  is now "with the end" and works as before.
- Presets can be taken off "Recently used" in the cue library one by one, and the list can be cleared.
- A cue that fades out to a stop (by a volume cue, its fade button, FADE ALL, panic or an exclusive cue) says "Fading
  out" in the running cues and in the cue list, also on the web remote, and its remaining time counts down to the end of
  the fade. A playlist fading to its next item says "Next item".
- While a cue fades out to a stop, its fade button in the running cues becomes "Keep": it breaks the fade-out off,
  whatever started it, and the cue comes back to its level and plays on. A cue that would have followed it is not
  started any more; a playlist goes on with its items. The web remote has the button as well.
- The cue list, also on the web remote, marks cues that are about to start by themselves with a clock and shows when a
  cue follows ("Follows in 4.0 s").

### Changed

- Cleaning up the media folder warns if other shows may use its files: when the folder is outside the show's folder, or
  another show is next to this one.
- A show that uses something older versions do not know is now refused by them as too new, instead of being opened
  and losing it when saved there. So far that is the delay between loop passes, cues and network devices from a
  library, cue numbers read as parts, and a next cue some time after the end: such a show opens only in this version and
  later ones (0.6 refuses it too). All other shows still open in every version.
- A show saved with "Save as" has settings of its own on this computer for its output channels and OSC addresses: it
  starts with those of the original, and changing them no longer changes the original's.
- "Save as" asks for everything in one dialog: the name and folder, whether the copy gets a subfolder of its
  own (it can now also go directly into the chosen folder) and whether the media are copied or linked.
- Duplicating or pasting a group numbers the cues in the copy after its new number (3.1, 3.2, … in group 3) instead of
  keeping those of the original. Cues without a number stay without one.
- Progress bars move smoothly instead of in small steps.
- Numbers in the notes in the cue list's last column and in the badges of the running cues are in the monospaced font, so
  the text stays calmer while they count. The same on the web remote.
- The web remote keeps a limited number of connections open and closes those of devices that are gone, so nothing on the
  network can use up what the show needs. A phone that was locked or lost its Wi-Fi reconnects at once when it is
  used again.
- Devices on the web remote only get what their page shows of a show: no file names or folders, no names of audio and
  MIDI devices, no network addresses and no other settings of this computer. Errors name a file without its folder.
- The web remote uses the same fonts as the program, so symbols in cue titles look the same on both.
- Closing a panel's own window closes the panel instead of putting it back into the main window. The layout menu shows
  it again; the window's menu still has "Back to the main window".
- On the arrows between cues, "before the end" now reads "End −2 s" instead of only "−2 s".
- Several quick steps in a number field (arrow keys or arrow buttons) are undone together.
- A running volume, pan, rate or reset cue ends as soon as nothing it changes is left to it, because a newer cue (such
  as a reset) took over or the sounds have ended. What follows it still starts at the planned time.
- The target "previous entry in the list" of control cues is now called "previous cue with sound", which is what it
  always meant: the nearest sound, playlist or group with one before the cue, not just any entry.
- On the web remote, the preview button is switched off while previews are not possible because a cue runs.
- Stopping a running volume, pan, rate or reset cue ends it and holds the level, balance or speed where it is;
  before, the change went on to its end. A fade-out stopped this way leaves the sound playing at the level reached.
- Stopping or fading out the only cue still running in a group no longer starts the cue after the group. A stop or
  fade cue inside the group itself still lets the group go on.

### Fixed

- In the note on linked cues, the icon no longer overlaps the "Unlink" button and the full stop no longer stands alone on
  a line.
- In the cue list's "Duration / status" column, what a control cue does stays vertically centred when the name of its
  target takes two lines.
- The web remote says why it refuses a device's own keys, instead of "[object Object]".
- On a Windows touchscreen, a finger can drag sliders, the handles and the scrollbar of the waveform, scrollbars, the
  dividers between panels, panels by their titles, cues by their handles, the colour picker and the grip that resizes
  a text field. Before, it scrolled or did nothing there.
- Linux (X11): dropping many files onto the cue list at once adds all of them.
- Linux (X11): files dragged quickly across the window no longer stay attached to the pointer, to be added with the next
  click on the cue list.
- Linux (X11): holding down the GO key, a cue's hotkey or another key that acts once per press no longer triggers it
  again and again.
- MP3 files with a variable bitrate that do not state their length (stream recordings, files cut by simple tools) are
  no longer cut short: they show and play their whole length. The stored waveforms are made anew once for this.
- A slow or hanging drive no longer holds up GO while a show is saved or its media files are looked up after an edit.
  "Save as" is refused if a cue is started before the new show is written.
- A search for missing files that ends during show mode no longer changes the show; its result is taken over once show
  mode ends.
- Media on a drive or network share that was missing when the show was opened are found by themselves once it is back.
- If an autosave, the list of the web remote's devices or the settings of the cue libraries cannot be read (damaged, or
  from a newer version), a copy ending in ".bak" is kept before the file is written again.
- Level limits outside the allowed range in a show file edited by hand are corrected when the show opens, with a
  notice, so a cue can no longer play far louder than intended.
- Cues that are over as soon as they fire (MIDI, OSC, jumps, …), and rate cues, no longer show an empty choice for when
  the next cue starts after "start following cue" is switched on, and rate cues offer their end for it.
- The cue list no longer sometimes scrolls slowly instead of jumping when the playhead moves by a single row.
- Scrolling with a mouse wheel over the zoomed-in waveform in the waveform dialog no longer crashes the program.
- A damaged or malicious OSC message from the network can no longer crash the program.
- A long chain of cues that all start at once (several hundred, or fewer in an endless loop of "go to" cues) no
  longer crashes the program, and start cues that start each other in a loop no longer freeze it.
- Damaged sound files can no longer crash or hang the program, or keep other files from being loaded ahead of their
  GO or from getting their length. A damaged spot (in AAC, Apple Lossless and others) is skipped instead of making the
  whole file unplayable, and a damaged sample no longer silences its cue, and cues after it, at another rate or pitch.
- A library with broken placeholders is refused instead of crashing the program.
- Dropping files just as the pointer leaves the cue list can no longer end the program (Linux with Wayland).
- After installing an update, the old version no longer crashes on its way out (seen on Linux with NVIDIA
  graphics; the update itself was not affected).
- Quitting no longer hangs if the part of the program that runs the show has stopped responding.
- The program also starts when a file or folder whose name is not valid Unicode is opened with it, and starting it
  twice at the same moment after a crash no longer runs it twice (Linux).
- Changing the port of the web remote or of OSC, or switching one off, no longer holds up the show for a moment, and a
  remote device that sends huge or very many requests no longer slows the program down.
- The file of the next cue is loaded first, not in a random order with those of the cues after it.
- A cue that loops a set number of times at another rate or pitch no longer drops out for a moment where its
  last pass begins, or plays that pass silently if it fades out at the end; a cue that follows shortly before its
  end no longer starts a pass too early.
- A long cue set to loop no longer stops at the end of its first pass with some files.
- Jumping within a long cue that is still loading no longer leaves it silent for up to two seconds.
- A long file on a network or removable drive plays on once the drive is back after a short interruption.
- A rate or pitch changed on a paused cue that keeps its pitch or is transposed now takes effect at once: the new
  value is shown during the pause, and the cue no longer starts again with a moment of the old speed or pitch.
- "Volume +" (also relative volume over OSC) brings back a cue that was faded to silence, and is heard at the first
  step after "Volume −" went below the show's minimum level.
- Grouping cues keeps what a second trigger of the first cue does (stop, fade out, exit loop, …, also on releasing the
  key): the group does it now, and ungrouping gives it back to the cue. "Next item" stays with its playlist.
- Pausing a rate cue right after its start now also holds the rate when the cue it changes has to switch to
  keeping its pitch first.
- A group no longer goes on to its next cue while a cue inside it still waits for its time after the one before,
  or when the group is deleted while it runs, or when an exclusive cue or a stop or fade cue for an output or
  for all cues ended it.
- Stopping or fading out a wait cue, or a group with one inside, ends the wait at once.
- A GO or hotkey on a cue that fades out because of an exclusive cue starts it again, as it does during other
  fades to a stop.
- Pre-waits and follow times that run out at the same moment start their cues in the right order.
- The times in a long chain of waits, pre-waits and follow times no longer add up to a delay.
- Pausing a volume, pan or rate cue no longer also holds a newer fade or move of the same sound.
- GO on a cue whose file could not be loaded (a lost network drive, say) reports it at once instead of trying again
  first, which could hold up the show for seconds. The file is read again in the background, so a repaired one plays
  at the next GO.
- A MIDI output that hangs no longer holds up GO, stops and fades. A MIDI cue that cannot be sent is reported a moment
  later, and one that waited more than 5 seconds for a hanging output is not sent any more.
- A playlist that finds no free voice for its next item goes on to the cue after it.
- A start cue with a position reports the sound as failed, instead of an internal error, if the sound's start lies
  behind the end of its file.
- A "go to" cue still works after its target is grouped, if that is the first cue of the group.
- Deleting or replacing a media folder while its show is open no longer brings a false warning about the system's file
  watcher, and changes in the new folder are noticed (Windows).
- Tidying the media folder no longer lists files as unused that a cue names by their full path in another
  spelling, or by a path with "..".
- Restoring the automatically saved version after the media folder was changed looks for the files in that folder
  instead of the one before.
- Opening another show while a dialog of the old one is open (settings, outputs, devices, stopwatches, waveform, group)
  closes the dialog, so applying it can no longer write the old show's values into the new one.
- A show with an extremely large number as an OSC argument can be opened again after saving.
- A show file edited by hand also opens if the editor saved it with a byte order mark, and cues copied in it
  together with their ids can be edited and deleted separately.
- A folder spelled differently in a cue than on disk (upper and lower case) is reported like a file is: such a
  cue plays on Windows, but not on Linux.
- Files still being copied into the media folder when show mode starts are protected against changes too (Windows).
- Audio devices whose samples have 24 bits (some ASIO drivers and PulseAudio outputs) can be opened.
- The MIDI port chosen in the settings is the one opened, also if another port's name contains its name.
- Starting show mode or closing the settings ends waiting for a MIDI control to learn, so the next press of a pedal or
  pad is no longer lost.
- OSC finds stopwatches whose names have umlauts or accents regardless of upper and lower case.
- Previews on remote devices no longer have gaps when a long file with changed speed and kept pitch loads slowly.
- A number or time still being typed when "Apply", "Done" or "Insert" is clicked, or a dialog is closed, is no longer
  lost (settings, stopwatches, waveform dialog, libraries and saving a preset). Undo takes back a text still being
  typed, instead of the change before it.
- A field that is left without typing in it no longer puts its old value back if the value changed meanwhile.
- Removing an OSC or MIDI message, a vamp or a mark while another one's field is being typed in no longer puts the
  text into the wrong one, loses another one or brings the removed one back.
- Two changes made in quick succession are both kept, in the inspector with several cues selected and in the
  settings; so is a favorite set while the libraries are read from disk.
- In the waveform dialog, a time still being typed no longer undoes what a button does (setting the start or end at
  the cursor, adding or removing a vamp).
- "Like the playlist" in a playlist item's own settings also takes back a value still being typed.
- The group dialog no longer deletes or duplicates a cue that an undo has taken out of the group.
- Switching between edit and show mode during a drag ends it: a slider or a point on the waveform changes nothing
  more, and a panel no longer ends up in the other mode's layout.
- Clicking from one key field into another one that then records no longer lets the next key press trigger GO or
  another action.
- A group made from a library preset no longer always counts as changed, and cues that act on the cues inside
  it still do after it is reset to the preset or its values are changed. A group saved as a preset no longer
  keeps the numbers of the cues inside.
- A level below -60 dB or above 12 dB can be made a parameter of a library preset.
- When exporting a library, the file dialog offers library files and adds their extension (on Windows it then also
  asks before replacing one).
- An update that could not be started no longer leaves its installer in the temporary folder, and a resize of the
  panels just before an update is kept.
- The waveform in the waveform dialog no longer flickers while it scrolls, and is sharper on scaled displays.
- Scrolling sideways on a touchpad or touchscreen no longer scrolls lists, panels and dialogs up or down.
- The mouse wheel scrolls the cue list also before a playhead is set, and always as far as its end after the
  window or the list changed its size.
- Panels, the inspector, the transport panel and the waveform dialog are drawn for their new size at once after a
  resize; a zoomed-in waveform stays at the same time.
- The transport panel no longer scrolls by a pixel at some display scales (such as 175 %).
- A mark or vamp dragged to the right edge of the inspector's waveform no longer ends up just past the file's end.
- The time labels above the waveform of a file several hours long no longer overlap.
- The colour picker's handles are in their place as soon as it opens, and leaving its text field unchanged no longer
  adds a step to undo.
- Clicking the notice about a missing file of a playlist shows its items, and the one of a group no longer keeps the
  program busy drawing.
- Moving through the list of presets with the arrow keys, Home and End scrolls it along.
- A dialog that closes while a question is open over it no longer takes the keyboard focus from the question.
- Screen readers name the Edit/Show switch in the header again.
- Screen readers read a cue's number along with its title in the cue list.
- Enter in the "Go to" field while it is empty no longer marks it as an error.
- The playhead panel shows the next cue from its top, also when the text of the one before was scrolled down.
- In the waveform dialog, the scrollbar stays visible, and its keys work, while it has the keyboard focus, also when the
  pointer leaves the waveform.
- The number of channels of the audio device can no longer be set to 1, which was refused when applied; the field says
  why at least 2 are needed.
- After changing the language, the hints in empty fields and the names that screen readers read for fields already shown
  change too.
- Starting jQ Player (or opening a show file) while another copy is running that does not answer now says so in a
  message, instead of doing nothing.
- Installing an update from the deb package no longer cuts off a cue started while the password was asked for: the program
  then keeps running, and the new version starts with the next start (Linux).

## 0.6.0 – 2026-12-09

### Added

- The show menu sets how cue numbers read: as decimals, as before (1.10 is 1.1; between 2 and 3 a new cue
  gets 2.5), or as parts, each counted on its own (1.10 comes after 1.9; between 2 and 3 a new cue gets 2.1,
  between 1.9 and 1.10 it gets 1.9.1).
- The Menu key and Shift+F10 open the cue list's context menu at the selected cue (in edit mode).
- Text fields have a menu with Cut, Copy, Paste and Select all in jQ Player's language.
- The About dialog's link to the source code opens it in the browser.
- The group dialog takes audio files dropped onto it and has a back button to the group around it.
- While files are dragged over the cue list, a placeholder row shows where they will go.
- A stop cue can also stop all running cues, or all cues on one output.
- Settings › Web remote has a copy button next to each address.
- In the inspector, a slider switched to its number field stays a number field for the next cues (for each
  field on its own: volume, pan, rate, …).

### Changed

- jQ Player is now a native program instead of a web page in a built-in browser. It looks and works as before,
  starts faster and needs far less memory and processor time, also while cues run. On Linux it no longer needs
  WebKitGTK and GTK, and the AppImage is about a quarter of its former size.
- Ctrl+F (the settings' search), the Menu key and Shift+F10 can no longer be bound to actions or cues.
- The colour field has a colour picker of its own instead of the system's colour dialog.
- In the cue library dialog, the preset list is one stop for Tab: Up, Down, Home and End pick a preset, Enter
  inserts it.
- A question that comes up while another one is open waits until that one is answered instead of replacing it.
- Messages from a panel in its own window appear in the main window.
- Dates follow the language set in jQ Player rather than the system's.
- An update found at start is shown as a message that stays until you close it, with a link to the About
  dialog.
- The main window opens at its default size and place once after updating; from then on it keeps them again.

### Removed

- Settings › Web remote can no longer switch a device back from its own keys to the jQ Player computer's keys;
  the device itself still can.

### Fixed

- A missing MIDI, OSC or audio device no longer brings its message back each time the settings change, such
  as on switching between edit and show mode; it is told again only when it fails for another reason.

## 0.5.0 – 2026-12-02

### Added

- Web remote (Settings › Web remote): tablets, phones and other computers on the show network open the
  show in a browser, without installing anything, and see the next cue, the running cues with their
  times, the cue list, the notes and the stopwatches. A new device asks to join by name; on the jQ
  Player computer it is let in to watch or to operate (GO, stops, playhead, stopping
  cues, stopwatches), and can be changed or removed at any time. Nothing can be edited remotely. The
  page adapts to phones and tablets, says clearly when the connection is lost, has a lock against
  operating by accident and takes the global keys of a connected keyboard, or keys of its own set
  on the device (kept on the jQ Player computer, which can reset them). Devices the jQ Player
  computer allows to can preview a sound cue on themselves, sounding as the preview there (by
  default only while no cue runs). Off by default; the address is shown with a QR code. The
  connection is not encrypted: use it only on a trusted network. The settings say what to do when
  the firewall blocks it.
- Cue libraries: "From library…" in every add menu opens ready-made cues to pick from, with a search,
  recently used presets and favorites. Parameters (such as the channel or the level) are filled in
  before inserting. Two libraries come with jQ Player: Behringer X32 / Midas M32 (mutes, faders,
  sends, DCAs, mute groups, scenes and snippets over OSC) and ChamSys MagicQ (playbacks, executes and
  black out over OSC, GO/STOP/RESUME over MIDI Show Control).
- A cue inserted from a library keeps everything in the show, so the show plays the same on a computer
  without that library. The inspector shows which fields differ from the preset, resets them one by one
  or all at once, changes the parameters and offers an update when a newer revision of the library is
  installed.
- An OSC cue from a library adds the network device it needs to the show (without an address, which
  you then set) or uses the one added before.
- Libraries made by others (`.jqlibrary` files) open with a double-click: jQ Player shows what the
  library holds and installs it. The new "Cue libraries" settings list the installed libraries, switch
  them on and off, remove them and install more from a file.
- Your own cue libraries: right-click a cue › "Save as preset…" saves it to a library of your own (one is
  made the first time), with a title, description and search words in any languages and a category. Values
  of the cue (parts of an OSC address, OSC arguments, MIDI numbers, durations, levels) can become
  parameters that are filled in when the preset is inserted. The cue stays linked to its new preset; a
  preset can be replaced by saving another cue over it.
- The "Cue libraries" settings make new libraries, edit your own (name, author, categories, network
  devices, the order, texts and parameter ranges of the presets) and copy any other library to edit it.
  Cues made from a changed preset offer the update. "Export…" saves a library as a .jqlibrary file to share.

### Changed

- In a narrow Transport panel, Fade all, Pause all and Stop all sit side by side under GO instead of each
  taking a row of its own, so the panel takes less height.
- The OSC and MIDI settings show whether they receive (and on which port or device) in a box at the
  top, like the audio device; the OSC settings say what they are for.

### Fixed

- In a narrow Stopwatches panel the time no longer runs into the buttons; they move below it.
- When the OSC port could not be opened, the OSC settings showed no readable reason.
- The German installer showed an English message when it was not allowed to close a running jQ Player.

## 0.4.0 – 2026-11-23

### Added

- Sound cues that loop have a delay between passes: a pause of silence after each pass, or, negative,
  the next pass starts that much earlier and plays over the end of the one before (by at most half
  the range). The cue's duration and remaining time include it. During the pause, the running
  cue shows it ("Pause before pass 3" with the time left) and its bar fills with the pause instead of
  standing at the end.

### Changed

- Pressing Enter in a field now also leaves it, so the keys work for the cue list again right away.
- The "Go to" field no longer shows its tooltip when focused with its shortcut, only when there is no
  cue with the number entered.
- A warning or error that is already shown is no longer stacked again: the new one takes its place
  (and a warning starts its time again). A newer message about the same device or file replaces the
  older one, e.g. "reconnected" replaces "interrupted". This also goes for an action that is refused
  again and again. Messages already shown switch with the language.

### Fixed

- Switching to an audio device with fewer channels (e.g. from a 32-channel ASIO interface to a
  stereo device) is no longer refused: outputs and a preview on channels the device lacks stay
  silent, with a warning, and the rest keeps playing. A channel count set for the previous device
  is reset to the default.
- After a host change in the header's audio menu was refused, the menu showed the old host with the
  new host's devices, so the device appeared as "not found".
- Clicking a notification, or closing it, while a dialog or the audio menu is open no longer closes
  the dialog or asks to discard its changes.

## 0.3.1 – 2026-11-20

### Fixed

- The cue list no longer shows the not-allowed cursor outside edit mode, e.g. over its scrollbar.

## 0.3.0 – 2026-11-17

### Added

- "Keep device awake" (Settings › Device) plays an inaudible signal with an adjustable level, so
  notebook speakers and other devices that switch off in silence no longer cut off the start of a cue.
- Clicking the audio device in the header opens a menu to change the host, device, channel count and
  buffer size directly; each change takes effect at once. In a locked show mode it only shows the
  device; it can then be changed only in the settings.
- Audio files dragged from Explorer or a file manager onto the cue list become sound cues where they
  are dropped (in edit mode), as if picked with "+ Sound".
- WAV files that hold MP3 or MP2 audio (as broadcast software and some audio editors write them) play
  like any other file instead of being refused as an unsupported format.
- "Add audio" also offers MP2, CAF and Ogg FLAC (.oga) files and the sound of MP4 and MOV videos.
- WAV files larger than 4 GB (RF64/BW64, as field recorders and broadcast software write them) and
  Wave64 files (.w64) play instead of being refused.
- Opus files (.opus, and .ogg files holding Opus) play, also in 5.1.
- A button next to the audio device list (Settings › Device and the header's audio menu) searches
  for devices again.

### Changed

- A file in a format that cannot be played (WMA, AC-3, DTS, HE-AAC or surround AAC, WavPack and
  others) is refused when it is added, naming the format, instead of failing only when the cue loads;
  MIDI files are explained.
- Disabled buttons, fields and menu entries show a "not allowed" mouse pointer.
- The opacity of an overlay panel now fades its text and controls too, not only its background. It
  goes down to 5 % in 1 % steps, and the panel turns solid while the mouse is over it or over a menu it opened.

### Fixed

- An audio or preview device that is unplugged shows in the device list by its name instead of a
  cryptic id like "wasapi:{0.0.0.00000000}.{…}" (once it has been used since this update).
- Clicking a disabled input field no longer puts a blinking text cursor in it.
- Windows: an audio device plugged in while the program runs is listed without restarting the program.
- Windows: with "Default device", the output moves to the new system default device as soon as it
  changes, and the header names the new device. If the device in use is disconnected, it is reported
  as lost and the output moves on about a second later. Before, opening the default device could
  fail with "the thread mode cannot be changed after it is set" until the program was restarted.
- An audio device that is disconnected or stops working is reported in one message, not also with a
  technical error such as "Failed to get current padding".
- The chain line drawn through a scene marker no longer stays on screen while the marker sticks at the
  top of the cue list after the chain has scrolled away.

## 0.2.1 – 2026-11-15

### Added

- Copies installed from the deb or MSI package update themselves like the AppImage and the setup
  ("Install update" in the About dialog; for the deb it asks for the password).

### Changed

- Updates can be installed in show mode as long as no cue is running; only a locked show mode
  prevents them.

### Fixed

- The update found at start was not announced when the program started in show mode, and the About
  dialog did not know about it either. The notice now also comes in show mode, and the About dialog
  offers the update right away.

## 0.2.0 – 2026-11-15

### Added

- Portable Windows version (`-portable.exe`): one program file that keeps its settings and caches in a
  "jQ Player Data" folder next to itself. It does not update itself; replace the file instead.
- "Trim start" and "Trim end" in the waveform dialog set the start or end to where the sound becomes
  audible or falls silent.
- Volume, pan, rate and transposition in the inspector can switch from the slider to a number field
  for exact values.
- The waveform editor has its own undo and redo (Ctrl+Z / Ctrl+Y) for the changes made in it.
- A shortcut that jumps to the "Go to" field (Ctrl+G by default, under "Cue list" in the shortcut
  settings).

### Changed

- "Exit loop" on a cue with a counted loop now ends the loop early: the current pass plays to its end
  and the cue ends normally. A later jump back resumes the loop with the passes it had left.
- MIDI program numbers are shown as 0–127 everywhere (triggers, outgoing messages, cue list).
- Learned MIDI controls are shown in a short form ("C4 · Ch 1"), the full text in a tooltip.
- The warning about files not loaded in time (silence or a late start from a slow disk) is now a
  setting under Settings → Audio device and off by default; then it is only reported when a cue
  started by GO starts late. With it on, cues started by hotkey or OSC are reported too. Dropouts of
  the audio device are always reported.
- The Esc setting (Settings → Operation) now applies to all menus, lists and popovers, not only to
  dialogs. When Esc closes a question, it answers it with its "Cancel".
- "Save as" is not available in show mode.
- The "Go to" field sits in the same place in edit and show mode.

### Fixed

- Playback
  - Streamed MP3, AAC and Ogg Vorbis files no longer click about 2.5 s into the cue or after a jump,
    and Ogg Vorbis files no longer play slightly late after a jump.
  - A position cue jumping far into a streamed file no longer lands on a part not yet loaded and plays
    silence.
  - A chain of cues that loops back on itself with no delay (follow plus GoTo or Start) no longer
    freezes the show.
  - A fade to a level on a cue that was edited to silence is no longer too loud later.
  - A playlist whose last item cannot be played still goes on to the cue that follows it.
  - The time left is right for cues started from a position.
  - Stopwatches and other running state survive reopening the audio device.
  - Cues with a changed rate or transposition: a seek back after their end, seeks while paused and
    stopping while a pause fades out work correctly.
  - A jump on the last pass of a counted loop keeps that pass.
  - Mono audio devices work, and the output recovers after a stall.
  - On Windows a streamed file that is not playing is closed, so it can be replaced or deleted.
- Editing
  - Shortcuts no longer act on the cue list behind an open dialog or menu; Delete in the group dialog
    removes the cue selected there, and undo/redo in other dialogs no longer change the show behind
    them.
  - Text being typed is kept when saving (Ctrl+S, without the focus flickering), when the selection
    moves to another cue, when closing the program or a panel window and when opening or creating
    another show; the question about unsaved changes counts it.
  - Number fields: an unreadable entry ("1-2") is reset instead of staying, it no longer clears an
    optional field, and fields that take no negative values ignore the minus key.
  - Numbers are formatted for the chosen language (decimal comma in German), and times never show as
    "1:60".
  - New marks and vamps stay inside the file; "+ Vamp" is disabled when there is no room left.
  - Learning a MIDI trigger is cancelled when another cue is selected.
  - The preview button's tooltip shows the key actually assigned.
  - Normalizing a newly added file no longer adds an undo step of its own or clears redo, and levels
    no longer change during a performance.
  - Cleaning up the media folder keeps files that undo could still bring back.
  - Problem checks pick the cue that "previous" refers to the same way playback does.
- Operation
  - In show mode, GO and panic work while the waveform dialog is open.
  - The pan slider is locked in show mode like the other controls.
  - The cue list no longer scrolls back to the playhead on every change while you look elsewhere.
  - Buttons reached with Tab take Space, also in the waveform dialog; tooltips no longer take buttons
    out of the Tab order.
  - Drags of panels and list items no longer get stuck when the window loses focus (Alt+Tab).
  - The media menu closes after opening or choosing a media folder.
  - Settings can be changed while cues run after the audio device was lost.
  - Long settings tab names no longer push the tab markers out of view.
  - Several texts that stayed English in the German interface are translated.
- Files and system
  - Settings and autosaves are written in the background, so saving no longer holds up the program;
    a failed write is reported.
  - A settings file that cannot be read is backed up before it is replaced.
  - A show that cannot be opened at startup is reported instead of only showing the start screen.
  - On Windows, folders and files are stored with plain paths (no `\\?\` prefix).
  - "Save as" and installing an update check again that the show is not in use before they go
    ahead.

## 0.1.0 – 2026-11-11

First release.
