# jQ Player

A free, native cue player for theatre sound on Linux and Windows: cue list, GO/STOP ALL/FADE ALL,
sound and control cues, **sample-accurate vamping** and **portable show folders**. The app comes
in English and German.

## Features

### Operation

- **GO, STOP ALL, FADE ALL, PAUSE ALL** from the transport bar, keyboard, MIDI or OSC. GO reacts
  immediately and never waits for the UI; a GO lockout drops a second GO that comes too soon.
  Past the last cue GO does nothing, or resets the show if set so (Settings › Flow).
- **Panic (Esc):** fades everything out, a second Esc stops at once.
- **Take back GO (oops)** fades out what the last GO started, also by trigger markers, takes back what it did to other cues and busses, and puts
  the playhead back on its cue. Levels, pans, rates, sends and effects fade back to where they were, a fade-out goes up
  again, a loop that was to be left holds again while playback is still in it, and jumps, pauses and stopwatches are
  undone. A cue that was stopped or has faded out plays on where it stopped, with the level, loops and all else it had
  then. A second oops during the fade does it at once. If nothing can be taken back any more (the cue has ended by itself,
  OSC or MIDI was sent), the playhead stays and a notice says so. **Discard
  changes** in the app menu stops everything, goes back to the first cue and undoes the unsaved changes; "Reset" on
  a key, MIDI, OSC or a button leaves the show's changes alone.
- **Edit and show mode:** show mode locks editing and can itself be locked in the show.
- **Playhead** with a next-cue display; selection and playhead separate or coupled.
- **Flow:** pre-wait and a follow cue that starts the next cue at a chosen point (with the start,
  a time after the start, after the fade-in, before the fade-out or end, with the end or a time after it, on the vamp exit).
- **Trigger markers** on the waveform of a sound cue or a playlist item start other cues at exact places in the music, in a
  loop, a vamp or a repeating playlist on every pass or only on those you list (`2, 5, 8-10`): cues of the list, or cues of any type of their own, edited in
  a dialog with the whole inspector. Such a fade, effect or stop can act on the cue that triggers it.
- **Load at a time:** load or start a cue as if its GO had been some time ago, with its fades, loops and follow
  cues where they would be.
- **Soundboard:** pages of buttons that start sounds at once, beside the cue list, with hotkeys
  and MIDI triggers of their own. A button can also start a cue of the list or do something else (GO, oops, load a
  cue at a time, open a page …).
- **Triggers per cue:** hotkey (optionally re-triggering on release, e.g. "play while held"),
  MIDI trigger, and a second-trigger action while the cue runs (pause, stop, fade out, restart,
  exit loop, next item).
- **Other running cues** on start: leave alone, fade out (exclusive) or duck, set per cue. The show's **Exclusive
  mode** makes fading them out the default. A ducker is static (for the cue's whole run) or level-controlled
  (side-chain) with threshold, attack, hold, release, hysteresis and side-chain low cut; the inspector shows the side-chain
  level against the threshold while the cue runs. A cue (or a group with all in it) can ignore this: others then neither
  fade it out nor duck it, while stops, volume cues and FADE ALL still reach it.
- **Configurable keys:** up to two keys and a MIDI command per action (transport, playhead,
  selected cues, jumps, level/pan/rate steps); keys also for panels and views.
- **Running cues** panel with elapsed/remaining time, level, loops and fades; rehearsal jumps
  back, forward and to just before the end, within the file.
- **Command line** panel (Ctrl+K) that plays cues and edits the show by typing, with suggestions and a preview
  of what a command does (see [Command line](#command-line)).
- **Stopwatches and countdowns** of the show in the header and in a panel of their own, controlled
  by click, cue or OSC.
- **Mixer** panel with a strip for each bus: fader, level meter and mute. In edit mode a fader sets the level saved in the
  show, in show mode it only changes what is heard now, and a double-click brings it back to the saved level. The effects
  of each bus are listed below it and switched there in the same way.
- **Effects** on sound, live and playlist cues and on busses: parametric equalizer (with low and high cuts of 6 to 48 dB
  per octave), compressor, gate (which mutes a live microphone, or only lowers it, while nobody speaks, also as an expander
  that lowers a level the more the further it is below the threshold), reverb (with
  size, pre-delay, damping, low cut and high cut), delay, limiter, Lo-Fi (drive, bit depth, sample rate, noise and
  crackle, for the sound of telephones, radios and old records; noise and crackle are faint at 50 % and strong only
  towards 100 %) and Stereo (width, only one side, swapped sides, polarity), all but the limiter and Stereo with a dry
  and a wet level ("Mix"), up to eight in a chain, added singly or as a preset (microphone, telephone, large church, …).
  The time of a delay can be tapped. Compressor and gate
  have a side-chain: they can go by a bus of the show. They are set in the inspector and heard while they are changed;
  "FX" on a mixer strip opens those of a bus. They show what they do with what plays: the equalizer the spectrum pre and
  post EQ, compressor, limiter and gate their transfer curve, levels, gain reduction and the last seconds, the gate also
  whether it is open, the delay its echoes, the reverb its decay, the Lo-Fi the curve of its drive and bit depth and
  Stereo a goniometer and a correlation meter. A reverb or an echo rings out after the end of its cue, and the running
  cues show it until it is over; stopping the cue cuts it, while the tail on a bus is only cut by STOP ALL. Any tail is
  over after 30 seconds at the latest, faded out over the last five; on a bus they count from the last sound on it.
  Effect cues fade the effects of running cues or of a bus to a stored state and add ones that are not there; commands
  and OSC move values by hand.
  - **Stereo** works in this order: which sides are heard (both, or one of them on both sides), swap, polarity, width. A width of
    0 % is mono, half the sum of both sides on each: what is the same on both keeps its level, what is on one side only is
    6 dB quieter. 100 % changes nothing; above, only the difference of the sides grows, up to twice at 200 %, so the
    mono sum stays the same while a side can get louder. A mono file or an input of one channel has no difference, so
    width does nothing to it. The effects of a cue come before its pan, so a cue made mono can be panned as a whole.
- **Panels** can be moved and resized, placed in their own window or as an overlay, with separate
  layouts for edit and show mode.
- Keep-alive (no sleep or screen saver while a show is open), focus warning, autosave with crash
  recovery, single instance, `.jqshow` and `.jqlibrary` file associations.
- **Updates** from the About dialog (installer, MSI, AppImage and deb; refused while the show mode
  is locked or cues run). A **portable** Windows program file keeps its settings next to itself.

### Editing

- Drag and drop, multi-selection, copy/cut/paste, duplicate, undo/redo, renumber; new cues get
  fitting numbers. Scene markers structure the list; groups open in it and nest up to three levels deep.
- **Disarm** cues to skip them, **flag** them with a note to come back to (also in show mode), and **find** them
  by number, title, notes, script reference or flag note.
- **Inspector** for one or several cues (common properties are edited together).
- **Linked cues** share their settings (e.g. the same jingle in several places).
- **Waveform** in the inspector and a large waveform editor with its own undo: drag start, end,
  fades, vamps, marks and triggers, select a section to make it a vamp or a part, trim to where the sound starts or ends,
  audition on the preview output (also just a section, a part or around a vamp's loop point).
- **Parts** of a sound cue or playlist item, arranged in the waveform editor without touching the file: split, remove,
  duplicate, reorder, repeat and trim them, put silence between them, give each its own level and a crossfade or level
  fade whose ends can be dragged and which can be shifted around the join, and play a join to check it. Start, end, marks, triggers and vamps move with their
  material. A playlist item opens its waveform from its row in the inspector.
- Audio files dragged from the file manager onto the cue list become sound cues.

### Cue libraries

- **"From library…"** in every add menu inserts ready-made cues (search, recently used, favorites),
  with parameters such as a channel or level filled in first. Bundled: **Behringer X32 / Midas M32**
  (mutes, faders, sends, DCAs, mute groups, scenes, snippets over OSC) and **ChamSys MagicQ**
  (playbacks, executes, black out over OSC; GO/STOP/RESUME over MSC).
- An inserted cue holds all its data, so the show plays without the library. The inspector shows
  what differs from the preset, resets it, changes the parameters and offers updates from a newer
  revision. An OSC preset adds the network device it needs to the show.
- **Own libraries:** "Save as preset…" on any cue, with parameters taken from its values (OSC
  address parts and arguments, MIDI numbers, durations, levels); the settings create, edit, copy,
  install (`.jqlibrary`, also by double-click) and export libraries.
- **Fade curves:** every fade has a curve editor: even on the fader, in dB or in amplitude, linear, S-curve, ease in, ease
  out, or drawn by hand with points and handles. Curves can be stored as presets in your own libraries; a cue keeps the
  curve itself and offers an update when its preset has changed.
- **Effect chains** are stored in your own libraries as well ("Store as preset…" in the inspector's tab "Effects") and
  added to any cue or bus from "+ Effect". The show keeps all of the effects, and they follow their preset: in edit mode
  a newer version is taken as one step to undo. Effects changed by hand no longer follow until they are set back to the
  preset; the tab says so and has buttons to go back, to store the change in the preset and to detach. The presets that
  come with the program (microphone, telephone, large church, …) are only starting points and are not followed.

### Cue types

| Type | Function |
|---|---|
| **Sound** | One file, or parts of it in any order, repeated or reversed, with silence between and each at its own level: level, pan, range, fades with a curve each, loop (with a pause or overlap between passes), vamps, marks and triggers, rate 50–150 % with preserved or following pitch, transposition. While the pitch is preserved at another rate, or transposed, jumps and an exit "at once" are heard about 0.15 s late. |
| **Playlist** | Several files in a row (in order or shuffled) with gap, fades, repeat and per-item overrides; each item can play parts of its file and have triggers, like a sound cue. |
| **Live** | An input of the show, such as a microphone, a line input or another program, until it is stopped or for a set time: level, pan, sends, fades with a curve each and ducking as for a sound. Pausing mutes it. It has no file, so no position, rate or loops. |
| **Timecode** | Sends timecode without a sound, from a start time or the time of day, for a set time or until it is stopped. |
| **Group** | Nested cues (up to three levels), all at once or one after another. |
| **Start/Stop, Pause** | Start, stop, pause or resume target cues. |
| **Volume, Pan, Rate, Reset** | Change level, pan or rate of running cues over a time, to a value or by a step, or bring them back. A volume cue can also fade how loud its targets go to single busses, with their own level or instead of it, or the fader of a bus: only as it plays now, what is saved stays. Paused, it holds the fade; stopped, it leaves things where they are. |
| **Effects** | Fade the effects of running cues, or of a bus, to the state stored in the cue, which starts as a copy of its target's chain: only as they play now. Each effect is included or left alone, and one that a target lacks is blended in there. |
| **Position** | Jump within the file of running cues: to a time, by a time, or to a mark. Times are those of the file, whatever the rate; loops and triggers jumped over are left out. |
| **Exit loop** | Release the vamp or loop of a running cue: at the loop end, the next mark or at once. A counted loop ("loop ×5") ends after the pass it is on. |
| **GoTo** | Move the playhead to another cue, optionally starting it. |
| **Wait** | A timed pause in a chain. |
| **Stopwatch** | Start, stop, reset or restart a stopwatch. |
| **OSC** | Send OSC messages to a network device of the show. |
| **MIDI** | Program change, control change, notes and MIDI Show Control. |
| **Scene** | A heading in the cue list; playback passes over it. |

### Audio

- Linux: PipeWire (or PulseAudio where there is none), JACK, ALSA; Windows: WASAPI and optionally ASIO. Host, device, channel count
  and buffer size can be changed from the header; on Windows "Default device" follows the system
  default.
- Files: WAV (also RF64/BW64 and Wave64 above 4 GB, and WAV holding MP3/MP2), AIFF, CAF, FLAC,
  MP3, MP2, AAC/M4A, Ogg Vorbis, Opus (also 5.1), and the sound of MP4/MOV videos. Unsupported
  formats are refused when added, naming the format.
- **Busses** of the show (up to 64, stereo), such as hall, monitor and foyer, each with a fader. A sound, live or playlist cue
  goes to one or several of them, each at a level of its own, which a volume cue can fade while it plays: from the hall
  to the foyer, for example. It never brings a cue to a bus it does not go to.
- **Inputs** of the show for live cues, set up in the show menu as the busses are. What each is patched to (device, one
  channel or any two as left and right) and its gain are set in Settings › "Input routing" and kept per computer. Inputs
  that cues of the show use stay open, so that GO starts them at once. If one is missing or has no signal, its cues run
  on silently, with a warning.
- An input can also be **the audio of another program**, such as a browser or a music player (Windows 10 version 2004 or
  later, Linux with PipeWire). It is a copy: the program is still heard on its own output, and its own volume and mute
  apply. A program is offered once it has opened an audio output, and picked up again whenever it is restarted. If it runs
  several times, Windows gives the instance that has run the longest, Linux all of them together.
- jQ Player warns if a captured program also plays directly on the audio output and so is **heard twice**, and names any
  other output it is heard on. What helps is to give the program an output of its own in the system and to mute that
  output; muting the program silences the input as well. jQ Player does not change these settings itself. With ASIO it
  cannot tell whether an output is the same hardware, and only names it.
- On Linux a program can also be **taken over** (Settings › "Input routing"): while the input is open, the program is heard
  only through jQ Player. Afterwards it plays on its own output again; should jQ Player crash, on the system's default
  output. This applies to all inputs of the program.
- **Routing matrix**, kept per computer and show: the left and the right of each bus go to any channels of the audio
  device, each at a level. Each channel has a fader and a meter, and an overall fader is for the whole matrix. A cue that
  reaches no channel the device has plays on silently, with a warning.
- **Timecode** (LTC) for lighting and video: a sound cue can send it from a start time of its own, following the cue's own time
  through pauses, jumps and other speeds; on each pass of a loop or vamp it jumps back with the music or runs on. Timecode
  cues send it without a sound. There is one timecode at a time: that of the cue started last, and when it ends, that of
  the one before. The frame rate (23.976, 24, 24.975, 25, 29.97 and 30 fps, the last two also drop frame) is the show's, set
  in the show menu; LTC does not tell it, so set the receiver to the same one. The channel of the audio device, which then has nothing else on
  it, and the level are set in Settings › "Output routing" and kept per computer and show; a test signal is there as well.
- A **preview output** on its own channels or device, past the busses, with a level of its own.
- Normalisation to a target loudness (EBU R128, true peak) and per-show level limits; the files
  stay unchanged.
- Long files are streamed and upcoming cues preloaded. If the device fails, cues keep running
  silently and the device is reopened.
- "Keep audio output awake" plays an inaudible signal so speakers that switch off in silence don't cut
  off the start of a cue.

### Shows and media

A show is a folder (`<name>.jqshow` plus `media/`) with relative paths and can be copied to another
computer. Imported files are copied into the media folder (or linked). Missing files and changes
on disk are detected; "Relink", "Save as" (copy or link media) and "Clean up media folder" help keep
it tidy. Machine-specific settings (audio device, output routing, input routing, keys, MIDI/OSC, language) live
in the app's config folder (`~/.config/jq-player/`, `%APPDATA%\jq-player\`), not in
the show.

Shows from version 0.10 and older are converted when they are opened. Their file stays as it is until you save; the
first save keeps a copy of it beside the show (`Show.format-5.jqshow.bak`), as older versions cannot open the new
format. Remove the `.bak` to open the copy in an older version.

### Two computers

Two computers with jQ Player run the same show, a **primary** and a **backup**, connected by the network. The show is
operated on the primary; the backup has its show, edits included, and its media files, and plays the same at the same
time through its own audio device. If the primary fails, the backup plays on without a gap and is operated from then on.

- **Setting up** (Settings › Redundancy, also from the start screen without a show): switch it on on both computers. One is
  given the role Primary and shows a pairing code, the other the role Backup; it searches for the primary or gets its
  address, and the code. Then it asks whether the show's media files are on it already, in which folder, and copies what is
  missing. Output and input routing are set on each computer.
- **Network:** wired, best one of its own. Let port 47650 in through the firewall of both computers, as they may change places: TCP
  for the connection, UDP for the search (which only finds computers in the same subnet). Set another port on both if it is taken.
- An **indicator** left of the audio device, also on the start screen, says on both how it stands. A click on it shows more:
  the connection with its latency, on the primary whether the backup is ready, on the backup what it lacks and how far the two are apart, questions that
  wait, and "Take over".
- **Taking over** is done there, with a key or MIDI control of your choice, or with `/takeOver` by OSC. When the primary fails or
  cannot be reached, the backup does nothing by itself, asks, or takes over by itself, as set. Automatically it takes over only
  if the primary reports a failure (it hangs, or its audio output is gone or stands still), or if connection and pilot tone
  are both gone. A lost connection alone does not tell whether the primary still plays, so then it asks (while the pilot
  tone is still heard it only says so).
- **After a takeover** the two change roles as soon as they are connected: the former primary becomes the backup by itself, with
  its controls locked, and follows whatever is done and edited on the other one. "Take over" there goes on from
  where the show is by then, and changes the roles back. If the show was edited there in a way the other one never got, that
  one asks which version counts.
- **Disconnecting:** switch redundancy off in the settings, or close the show on the backup. The two stay paired.
- **MIDI and OSC** are sent by the computer that is in control. Messages the other one may not have sent before it failed are
  listed under the indicator after the takeover, to be sent or dismissed.
- **Controls** go to both: send OSC to both computers, give each its MIDI input, and let tablets in on both. The one that is not
  in control ignores them all but a takeover; a tablet connected to it shows the show, and operates it after a takeover.
- **Pilot tone:** the computer in control can send a tone (2563 Hz) on a channel of its output that is used for nothing else,
  and the backup listens for it on an input. So it is noticed that no sound comes out although the program runs, and an audio
  changeover unit can switch by it: set the unit to this frequency and to the level set here. The backup sends none, so the
  unit goes over with the takeover, not before. Set output and input on both computers, as they may change places.
- What brings the sound of the two together (a changeover unit, or two inputs of the desk) is up to you. Only one of them may be
  heard at a time: they are up to some milliseconds apart. Both need the same version of the program.

### Command line

A line in the "Command line" panel says who, what is done, which property, the value and how:
`cue 1 thru 5 live volume by -3 and pan -10 over 2`. While typing it suggests what can come next (Tab takes a
suggestion, ↑/↓ mark one, cues are found by title too), shows what a property is now, and says what Enter would do. For a
wrong line it offers what was probably meant; Enter puts that into the field and never does it at once. ↑ in the empty
field brings earlier lines back. `help` lists topics, `help volume` the commands with a word.

**Who**

| Typed | Means |
|---|---|
| `cue 12`, `cue 1 + 3`, `cue 1 thru 5 - 3`, `cue 2*` | Cues by number; `cue` is typed once, before the first number |
| `selected`, `running`, `playhead` | Those cues, without `cue`; also together: `running - cue 3 + 4 stop` |
| nothing | The selected cues, for what edits cues, `live`, the clipboard and dialogs about a cue |
| `cue 8 item 3`, `item 2 thru 4` | Items of a playlist |

What plays cues always names them: `stop` by itself does nothing. A range goes by the order of the list and leaves
scenes out; both ends are in the main list or in one group; where no cue has one of the numbers it goes as far as
there are cues between them (`cue 1 thru 99`). Commands are for the cue list, not for the soundboard's own
cues.

**Playing**

| Command | Effect |
|---|---|
| `go`, `cue 12 go` | GO, or playhead to the cue, then GO |
| `cue 1 start`, `stop`, `fade`, `pause`, `resume`, `toggle-pause`, `restart`, `exit-loop`, `preview` | Play or stop a cue |
| `cue 1 fade over 3`, `cue 1 start at 1:30`, `cue 1 load at 1:30` | Over a time; from a time in the cue |
| `cue 1 jump to 1:30`, `by -5`, `to mark 2`, `to mark next`, `to end`, `to next-item` | Jump within the file (times are those of the file, not of playback), or to the next item of a playlist |
| `cue 1 cancel fade`, `cancel follow` | Keep it playing; start nothing after it |
| `cue 1 live volume -6 over 3`, `cue 1 reset over 3` | Change only how it plays now (`volume`, `pan`, `rate`, `transpose`); back to its own |
| `stop-all`, `fade-all over 3`, `pause-all`, `resume-all`, `toggle-pause-all`, `panic`, `oops` | The whole show |
| `goto next`, `previous`, `next-scene`, `previous-scene`, `running`, `cue 12` | Move the playhead |
| `bus "Main" live volume -6 over 2`, `live volume by -3`, `bus "Main" mute`, `mute off`, `mute toggle`, `bus "Main" reset` | Move a bus's fader and mute it, only as it plays now; back to its saved level and effects and not muted |
| `cue 1 live reverb off`, `cue 1 live eq band 2 gain -3 over 2`, `bus "Main" live reverb toggle` | Switch effects and move their values, only as they play now |
| `stopwatch "Act 1" start`, `board fade`, `board stop`, `page 2 open`, `page next open`, `preview stop` | Stopwatches, soundboard, preview |

**Editing** (in edit mode; each line is one step to undo)

| Command | Effect |
|---|---|
| `cue 1 set volume -6`, `set volume by -3`, `cue 1 set title "Heavy rain" and color #336699` | Set properties; `and` joins several, all or nothing |
| `cue 1 flag`, `flag "check level"`, `flag off`, `flag toggle` | Flag a cue, also with a note, or take the flag away (also in show mode) |
| `cue 1 thru 3 armed off`, `armed`, `armed toggle` | Disarm cues, so the show passes over them, and arm them again |
| `cue 1 add marks 12.5`, `cue 4 remove targets cue 6` | Add to or take out of `marks`, `vamps`, `bus`, `effects`, `targets`, `messages` |
| `cue 1 set bus "Main"`, `cue 1 add bus "Foyer" at -6`, `cue 1 remove bus "Foyer"` | Send cues to a bus instead of those they are on, to one more at a level, or no longer to one (a cue stays on at least one) |
| `cue 5 set bus "Foyer" at -10`, `add bus "Main" at -inf`, `remove bus "Main"`, `set volume none` | Of a volume cue: the busses it fades its targets' level to; `volume none` leaves the targets' own level alone (it has to fade something) |
| `bus "Main" set volume -3` | The saved level of a bus |
| `cue 1 set effects eq + reverb`, `cue 1 add effects telephone`, `remove effects reverb 2`, `set effects none`, `bus "Main" add effects "My hall"` | The effects of cues or of a bus: single ones, presets, or a chain of a cue library by its name |
| `cue 1 set reverb wet 40`, `set reverb 2 decay by 1`, `set eq band 2 freq 2.5k and eq band 2 gain -3`, `bus "Main" set reverb off` | A value of an effect, or whether it is on |
| `cue 6 set reverb wet 40 and eq off`, `set reverb none`, `add effects telephone`, `set targets bus-effects "Main"` | Of an effect cue: the state it fades to, an effect it leaves alone (`none`), more effects, and those of a bus as its target |
| `cue 1 delete`, `duplicate`, `duplicate linked after cue 5`, `move before cue 5` | Cues in the list and its groups; `after` or `before` alone: the selected cue |
| `cue 7 set input "Mic 1"`, `set duration 90`, `set duration forever` | What a live cue plays, and for how long: `forever` is until it is stopped |
| `cue 1 set timecode 02:00:00:00`, `set timecode none`, `set timecode-pass run-on`, `cue 7 set timecode time-of-day` | The timecode a sound cue sends, whether it runs on through loops, and what a timecode cue starts at |
| `insert wait after cue 5`, `insert sound`, `insert live`, `insert timecode`, `insert effects`, `insert library` | New cues |
| `cue 1 copy`, `cut`, `replace`, `swap`, `paste`, `paste linked after cue 1` | Clipboard |
| `cue 1 thru 3 group`, `ungroup`, `link to cue 5`, `unlink`, `restore preset`, `detach preset`, `choose file` | Groups, links, library presets, files |
| `cue 8 item 3 set volume -3`, `set parts 0 thru 30 + 45 thru 60`, `delete`, `move before item 1`, `choose file`, `cue 8 insert item after item 3` | Playlist items |
| `undo`, `undo 3`, `redo`, `show renumber` | History and numbers |

**The program**

| Command | Effect |
|---|---|
| `cue 1 thru 5 select`, `cue * select`, `deselect`, `select targets`, `open waveform`, `find` | Selection and cue list |
| `show save`, `save-as`, `new`, `open`, `close`, `reset`, `revert` | The show |
| `show set mode show`, `mode edit`, `mode toggle`, `locked on` | Show mode and its lock |
| `panel inspector open`, `close`, `toggle`, `groups open`, `fullscreen toggle`, `settings open`, `settings busses open`, `settings output-routing open`, `settings inputs open`, `settings input-routing open` | Panels and dialogs |
| `clear` | Empty the list of commands done, and what ↑ brings back |

- `set` writes the show and never only plays, so only in edit mode. `live` never changes the show and works in both
  modes.
- `by` makes it a step: `volume -3` is −3 dB, `volume by -3` is 3 dB quieter. `over` goes for all of the line and comes
  last.
- Text and names are in quotes, double or single, also a single word. `none` empties a property. Units may be left out:
  `-6`, `-6dB`, `-6 dB`; `2`, `2 s`, `20ms`, `1:30`. Upper and lower case and hyphens don't matter.
- Every switch takes `toggle`; for several cues it is off if all are on, otherwise on.
- Of several cues each takes the properties it has; the line says which are left out of which. With a sound or playlist
  cue among them, `bus` is only for these, not for the volume cues; so are effects, not for the effect cues.
- The properties (where a cue has them):
  - every cue: `title`, `number`, `notes`, `script`, `color #336699`, `pre-wait`,
    `follow start|end|start by 2.5|end by -3|fade-in|fade-out|loop-exit|on|off`, `repeat`, `midi "note 1 60"` (also `cc`,
    `program`), `hotkey none`
  - sounds, playlists and groups: `volume`, `pan` (-100 to 100, `left`, `center`, `right`), `rate`, `transpose`,
    `preserve-pitch`, `reversed` (sound cues, as a whole), `normalized`, `bus "Main" + "Foyer" at -6`, `start-point`, `end-point`, `fade-in`, `fade-out`, `end-fade`,
    `fade-in-curve`, `fade-out-curve`, `curve` (both; also of volume, pan and rate cues): `fader|db|amplitude` and
    `linear|s-curve|ease-in|ease-out` (also `slow-top`, but not for `curve`), or a stored curve `"Slow burn"`,
    `loop 3|forever|off`, `loop-gap`, `vamps 10 thru 20 + 1:00 thru 1:15`, `marks 4 + 8.5`,
    `parts 0 thru 16 + 24 thru 40 reversed x2 + silence 1.5` (sound cues and playlist items; replaces the parts, at full level and with automatic fades;
    marks, vamps, start and end move with their material as in the waveform; `none` plays the file as it is, from
    where the cue began to where it ended), `gap`, `shuffle`, `second-trigger`, `release-trigger`, `keep-loaded`,
    `others`, `others-fade`, `others-curve`, `others-reduction`, `others-scope`, and for ducking `others-mode
    static|level`, `others-threshold`, `others-attack`, `others-hold`, `others-release`, `others-hysteresis`,
    `others-low-cut` (setting one of these makes a duck level-controlled); `ignore-others on` keeps a cue from being
    faded out or ducked by others
  - effects, of cues that sound and of busses: `effects` (several with `+`: `eq`, `delay`, `reverb`, `compressor`,
    `gate`, `limiter`, `lofi`, `stereo`, the presets `microphone`, `telephone`, `old-telephone`, `old-radio`, `next-room`,
    `large-church`, `echo`, a stored chain `"My hall"`); each effect by its name, a second one of its kind as `reverb
    2`: `on|off|toggle`, or one of its values: delay `time`, `feedback`, `high-cut`, `ping-pong`; reverb `decay`,
    `size`, `pre-delay`, `damping`, `low-cut`, `high-cut`; compressor `threshold`, `ratio`, `knee`, `attack`, `release`,
    `gain`, and of its side-chain (what it goes by, not what is heard) `low-cut`, `high-cut` and `side-chain "Speech"`,
    a bus in place of its own signal (`none`: that again); gate `mode gate|exp2|exp3|exp4` (expanders
    of 1:2, 1:3 and 1:4), `threshold`, `range` (how far it lowers, an expander at most, in dB; −80 or `-inf` is silence), `attack`, `hold`, `release`, and `low-cut`, `high-cut` and `side-chain` as the compressor;
    limiter `ceiling`, `release`; lofi `drive`, `bit-depth` (3 to 16 bits, 16 is off), `sample-rate` (1 to 40 kHz, 40 is
    off), `noise`, `crackle`; stereo `width` (0 to 200, 100 changes nothing), `source both|left|right`, `swap`,
    `invert-left`, `invert-right`; `eq band 2` with `freq`, `gain`, `q`, `shape
    low-cut|low-shelf|bell|notch|high-shelf|high-cut`, `slope 6|12|18|24|36|48` (of a cut, dB per octave) or `on|off`.
    Every effect but limiter and stereo has `dry` and `wet`, the levels of the signal without and with it. These,
    `feedback`, `size`, `damping`, `drive`, `noise`, `crackle` and `width` are in percent, frequencies in Hz or `2.5k`;
    `low-cut` is off at 20 Hz, `high-cut` at 20 kHz. `live` has the switch of an effect and its values, but not
    `ping-pong`, `mode`, `side-chain`, `source`, `swap`, `invert-left`, `invert-right`, `shape`, `slope` or the switch of a
    band. Of an effect cue they are the state it fades to; naming an effect includes it, `reverb none` leaves it alone
  - live cues: `input "Mic 1"` (`none`: none), `duration 90|forever`, and of the above levels, `bus`, fades and their curves,
    triggers, `others` and `ignore-others`
  - timecode: `timecode 01:00:00:00` of sound cues (`none`: they send none) and timecode cues (or `time-of-day`),
    `timecode-pass jump-back|run-on` of sound cues, `duration 90|forever` of timecode cues
  - control cues: `type`, `targets previous|all|bus "Main"|bus-fader "Main"|bus-effects "Main"|cue 5 + 6` (`bus`: the cues on
    it; `bus-fader`: its fader, only for volume cues that `fade-to` or `fade-by`; `bus-effects`: its effects, only for effect
    cues), `action` (volume:
    `fade-out|fade-to|fade-by`; pan and rate: `set|step`, then `by` gives the step: `pan by -10`), `bus "Foyer" at -10`
    (volume cues that `fade-to` or `fade-by`; for `fade-by`, `at` is the step), `duration`, `jump to 1:30`,
    `crossfade`, `exit`, `exit-level`, `exit-stop`, `stopwatch "Act 1"`; a start cue: `start-point` (where it starts its
    targets), `start-fade here|file` (they fade in there, or as their file has it), `start-fade-time` (`none`: their own)
  - others: `group-mode all|sequence`, `device "Desk"`, `messages "/light/go 1" + "/haze 0.5"`, for MIDI
    `messages "note 1 60 127" + "msc go 12"`
- A line that begins with `/` is an OSC message as plain text (`/cue/12/volume -6`).
- In show mode, Space in the empty field still GOes, as long as it is a GO key.

### Remote control

- **MIDI in:** learnable commands per action and triggers per cue, plus MSC (GO, STOP, RESUME,
  ALL_OFF, RESET; LOAD puts the playhead on a cue, STANDBY+/- moves it by a cue, SEQUENCE+/- by a
  scene). A device that was unplugged is connected again by itself. GO takes cues of the main list, the others also those inside groups; an unknown number is reported.
  Handled in the backend, so it works even if the UI hangs.
- **OSC in** (UDP, port adjustable; what the program's own OSC cues send to it is not taken):

  | Address | Effect |
  |---|---|
  | `/go`, `/stop` (also `/hardStop`), `/panic`, `/fade`, `/pause`, `/resume`, `/pausetoggle` (also `/togglePause`) | Global transport |
  | `/fade/{s}`, `/cue/{no}/fade/{s}` | FADE ALL, or fade out one cue, over that many seconds |
  | `/oops` | Take back the last GO: fade out what it started, fade back what it changed, playhead back to its cue (again: at once) |
  | `/reset`, `/reset/edits` | Stop everything, playhead to the first cue, stopwatches reset, busses back to their saved levels and effects and not muted; `edits` also undoes the changes since the show was last saved (one undo step) |
  | `/takeOver` | On the backup of two computers with the same show: take over from the primary |
  | `/go/{no}`, `/cue/{no}/go` (or `/go` with `{no}` as a string) | Playhead to the cue, then GO |
  | `/playhead/next`, `/playhead/previous`, `/playhead/{no}` (also `/select/…`, `/playbackPosition/…`) | Move or set the playhead; for a cue inside a group to the group |
  | `/playhead/nextscene`, `/playhead/previousscene` | Playhead to the next scene, or to the start of this one |
  | `/playhead/running` | Playhead to the first cue that runs or is paused |
  | `/cue/{no}/start`, `restart` | Start a cue of the main list; with `selected` also cues inside groups and the one of a selected soundboard button |
  | `/cue/{no}/playhead` | Put the playhead on the cue, for one inside a group on the group |
  | `/cue/{no}/stop`, `fade`, `pause`, `resume`, `pausetoggle`, `exitloop`, `keep`, `cancelfollow`, `hardStop`, `togglePause` | Act on one cue, also inside a group; `pausetoggle` with several cues pauses them if any of them plays, otherwise resumes them all |
  | `/cue/{no}/nextitem` | Go on to the next item of a running playlist |
  | `/cue/{no}/jumpend` | Jump within the file to just before the end of a running cue, by the time set in the settings for the key that does the same (10 s at first) |
  | `/cue/{no}/preview` | Preview a sound cue, or stop its preview |
  | `/preview/stop` | Stop the preview, whichever cue it plays |
  | `/cue/{no}/armed 1` or `0`, `/cue/{no}/armed/toggle` | Arm or disarm a cue, also inside a group (not in show mode, as it edits the show); `toggle` with several cues disarms them if all are armed, otherwise arms them all, as the D key does |
  | `/cue/{no}/flag 1` or `0`, `/cue/{no}/flag "note"`, `/cue/{no}/flag/toggle` (also `flagged`) | Flag a cue, also with a note, or take its flag away, also inside a group and in show mode; `1` keeps the note it has, `toggle` with several cues takes the flags away if all have one, otherwise flags them all |
  | `/cue/{no}/volume dB [s]`, `pan -1…1 [s]`, `rate percent [s]`, `transpose semitones [s]` (also `pitch`), `reset [s]` | Change a running cue, also inside a group; `-inf` as the volume is silence |
  | `/cue/{no}/position s`, `/cue/{no}/mark n` | Jump within the file of a cue; seconds are those of the file, also in `position/+ step` |
  | `/cue/{no}/volume/+ step`, `/cue/{no}/volume/- step`, `/cue/{no}/volume/+/{step}` | Change by a step: volume, pan, rate, transpose, position (`…/relative step` is the same as `…/+ step`) |
  | `/cue/{no}/{effect} 1` or `0` `[s]`, `/cue/{no}/{effect}/toggle` | Switch an effect of a running cue on or off, only as it plays now, also blended over that many seconds; `{effect}` is `eq`, `delay`, `reverb`, `compressor`, `gate`, `limiter`, `lofi` or `stereo`, the second of its kind `reverb/2` (`/cue/7/reverb/2/toggle`). `toggle` with several cues switches them off if all are on, otherwise on |
  | `/cue/{no}/{effect}/{value} n [s]`, `/cue/{no}/{effect}/{value}/+ step [s]` | Change a value of an effect of a running cue: `dry`, `wet` of any but a limiter or Stereo; `time`, `feedback`, `high-cut` of a delay; `decay`, `size`, `pre-delay`, `damping`, `low-cut`, `high-cut` of a reverb; `threshold`, `ratio`, `knee`, `attack`, `release`, `gain` and, for its side-chain only, `low-cut`, `high-cut` of a compressor; `threshold`, `range` (dB, −80 or the text `-inf`: silence), `attack`, `hold`, `release` and `low-cut`, `high-cut` as there of a gate; `ceiling`, `release` of a limiter; `drive`, `bit-depth` (bits), `sample-rate` (Hz), `noise`, `crackle` of a Lo-Fi; `width` of a Stereo; `band/{n}/freq`, `gain`, `q` of an equalizer (`/cue/7/eq/band/3/gain -6 2`). Dry, wet, feedback, size, damping, drive, noise, crackle and width are in percent, times in seconds |
  | `/cue/{no}/loadAt s`, `/cue/{no}/startAt s`, `/loadAt s`, `/startAt s` | Load a cue of the main list (without a number: the one at the playhead) as if its GO had been that many seconds ago, held paused until its next GO, or start it so at once |
  | `/stopwatch/{name}/start`, `stop`, `reset`, `restart` | Control a stopwatch |
  | `/bus/{name}/volume dB [s]`, `/bus/{name}/volume/+ step [s]`, `/bus/{name}/volume/- step [s]` | Move a bus's fader, only as it plays now, also over that many seconds; `-inf` is silence |
  | `/bus/{name}/mute 1` or `0`, `/bus/{name}/mute/toggle` | Mute a bus or open it again |
  | `/bus/{name}/{effect} 1` or `0` `[s]`, `/bus/{name}/{effect}/toggle`, `/bus/{name}/{effect}/{value} n [s]` | The same with the effects of a bus as with those of a cue, until the bus is reset |
  | `/bus/{name}/reset` | Bring a bus back to its saved level and effects, not muted |
  | `/board/press/{page}/{cell}` (1 presses, 0 releases) | Press a soundboard button; cells count from 1, row by row |
  | `/board/fade`, `/board/stop` | Fade or stop what the soundboard plays |
  | `/board/page/next`, `/board/page/previous`, `/board/page/{page}` | Turn the program's soundboard page |

  A page is given by its number (from 1) or its name. A 0 argument (button release) is ignored for
  addresses without a value, except that it releases a soundboard button. Upper and lower case do not count
  in an address.

  A number means the cue of the main list with it, or else one inside a group; scenes have no numbers. Instead of a
  number, `{no}` can be
  - `selected`, `playhead` or `running`: the selected cues, the cue at the playhead, all running cues
    (`/cue/running/fade`);
  - a pattern: `*` stands for any characters, `?` for one, `[1-3]` for one of these (`/cue/2*/stop`).
    `/cue/*/…` means every cue, also those without a number.

  `/cue_id/{id}/…` takes a cue's ID instead, which stays when the cue is renumbered ("Copy OSC ID" in
  the cue list's context menu). What starts cues acts on all of them, what only one cue can do
  (go, playhead, loadAt, startAt, preview) on the first.

  Messages made for QLab work where they mean the same: `/workspace/{id}/` before an address is
  skipped, `level` and `sliderLevel` set the volume by the main level (`/cue/{no}/level 0 0 dB`), and
  `/live` at the end changes nothing, as every change is live. The rate differs: it is in percent here
  (100 is normal speed).

  Tools that send only text can do so to a second port (off by default; QLab's is 53535): one message a line, the
  address and then the arguments with spaces between them (`/cue/12/volume -6 2`). A text with spaces, or a
  number meant as text, goes in double quotes (`/go "12"`), where `\"` is a quote and `\\` a backslash. Numbers may
  have a comma or an exponent (`0,5`, `1e3`). The arguments of OSC cues are typed the same way.

  By default OSC is taken from any device on the network. Settings › OSC can limit both ports to a list of IPv4
  addresses and ranges (`10.0.0.0/24`); this computer itself (127.0.0.1) may always send. OSC has no passwords and a
  sender's address can be forged, so this keeps out stray devices, not an attacker.

- **Web remote** (Settings › Web remote, off by default): tablets, phones and other computers on
  the show network open `http://<address>:<port>/` in a browser (shown with a QR code) and see
  the next cue, the running cues, the cue list, the notes and the stopwatches; devices that operate
  also get the soundboard. Nothing to install,
  and nothing can be edited remotely.
  - A new device asks to join by name. On the jQ Player computer it is let in to **watch** or to
    **operate** (GO, stops, playhead, stopping cues, stopwatches, soundboard); the role can be changed or the
    device removed at any time, also in a locked show mode.
  - The page says clearly when the connection is lost and freezes its controls. It has a lock
    against operating by accident, and takes the global keys of a connected keyboard (or keys
    of its own, set on the device). Esc always panics.
  - Devices allowed to can **preview** a sound cue on themselves (headphones on the tablet). It sounds as the
    preview on the jQ Player computer (range, level, speed, transposition, fade-in and end fade) and by
    default only while no cue runs.
  - **Network:** the connection is plain HTTP, not encrypted; use it only on a trusted show network.
    A device keeps its access by a cookie for the address, so give the jQ Player computer a fixed IP
    address (or a DHCP reservation). On Windows, allow jQ Player for private networks when the
    firewall asks, and set the show network to "Private". Over HTTP the page cannot keep the
    device's screen on: raise the display timeout on the device instead.

### Default keys

Space GO · Esc panic (fixed) · F FADE ALL · Pause toggle pause all · K pause selected cues · P preview ·
↑/↓/Home/End selection (Ctrl+↑/↓ by scene, Shift selects several) · Del delete (edit) / stop (show) ·
Ctrl+F find cue · Ctrl+G go to cue · Ctrl+K command line · Ctrl+J jump to the cue's target · Ctrl+→/← expand/collapse all groups ·
Ctrl+D duplicate (Ctrl+Shift+D linked) · D arm/disarm · Ctrl+M flag (twice: with a note) · Ctrl+E edit/show mode · F11 full screen ·
Ctrl+, settings · Ctrl+I inspector, Ctrl+L running cues, Ctrl+B soundboard on/off ·
Ctrl+Shift+V paste linked · Ctrl+C/X/V/A, Ctrl+Z/Y, Ctrl+S/Shift+S, Ctrl+N/O/W as usual. Everything except the fixed keys can be
changed in the settings. In the waveform dialog I and O set the start and the end to the position, M sets
a mark and T a trigger; in edit mode S splits the part at the position, V makes a vamp of the selected section or part, Del removes
what is selected (section, part, vamp, mark or trigger), Ctrl+D duplicates the selected part and Alt+←/→ move it.

## Code structure

| Crate | Contents |
|---|---|
| `crates/jq-engine` | Real-time mixer of voices (no cue logic): ramps, loops/vamps, varispeed and pitch shift, busses with faders, meters and the routing matrix, LTC, lock-free control. Sample-accurately tested. |
| `crates/jq-timecode` | Frame rates and addresses of timecode, as plain arithmetic. |
| `crates/jq-stretch` | Wrapper around Signalsmith Stretch (C++) for time stretch and pitch shift. |
| `crates/jq-media` | Decoding (symphonia, Opus via libopus), resampling, streaming readers, waveform peaks, loudness. |
| `crates/jq-show` | Show model, show folders, media handling, editing with undo/redo. |
| `crates/jq-library` | Cue libraries (`.jqlibrary`): format, presets with parameters, inserting, resetting and updating cues, authoring. |
| `crates/jq-core` | Show controller (`Runner`) with all cue logic, preload cache, OSC, MIDI mappings, command line, peak cache, file watching, machine settings. |
| `crates/jq-audio` | Device output via cpal with device-loss recovery; captures of input devices and programs for live cues. |
| `crates/jq-midi` | MIDI in/out via midir. |
| `crates/jq-i18n` | Backend texts (`t!`) and language setting. |
| `crates/jq-backend` | The show thread, independent of the frontend: session (open show, devices, settings), request queue, background writes and jobs, cue libraries (bundled ones in `libraries`), web remote server (`src/remote`). A frontend receives its events through `EventSink`. |
| `crates/jq-app` | The program (GPUI): runs the show thread in its own process and draws the windows; its self-update (`src/update`) and the installers' sources (`packaging/`). |
| `xtask` | The packaging (`cargo xtask bundle`): installers, the portable program file, signed updater files. |
| `remote/` | The web remote's page (Svelte 5), which the remote server serves to browsers on other devices. What it exchanges with the server is [remote/src/lib/api.ts](remote/src/lib/api.ts). |
| `vendor/` | Patched copies of cpal and GPUI crates ([vendor/README.md](vendor/README.md)). |

## Building

Prerequisites: Rust ([rustup](https://rustup.rs)) and Node.js. On Linux additionally:

```sh
sudo apt install libasound2-dev libjack-jackd2-dev libpipewire-0.3-dev clang cmake pkg-config libxkbcommon-x11-dev libfontconfig-dev libwayland-dev
```

Rust 1.100 or later. On Windows: Rust with MSVC, LLVM and [CMake](https://cmake.org) on the `PATH` (it builds
libopus); for ASIO also the [ASIO SDK](https://www.steinberg.net/asiosdk) in `CPAL_ASIO_DIR` and the feature `asio`
(`cargo build --release -p jq-app --features asio`).

```sh
cargo test --workspace         # Rust tests
cargo run -p jq-app -- <show file>   # the program
cd remote && npm install
npm run build                  # the web remote's page (served from remote/dist)
npm run dev                    # or live: a development build of the program takes the page from here
```

A release build embeds the built page, and the installers come from `cargo xtask bundle`: on Windows the NSIS
installer, the MSIs and the portable program file (`--features asio` for ASIO), on Linux the deb package (needs
`dpkg-dev`) and the AppImage, in `target/release/bundle/`. The tools (NSIS, WiX, linuxdeploy, appimagetool) are
downloaded at pinned versions. With the release key in `TAURI_SIGNING_PRIVATE_KEY` it also signs the updater files.

Checks of the remote page (in `remote/`): `npm run lint`, `npm run format`, `npm run check`, `npm test`.

## Licence

jQ Player is free software under the **GNU General Public License, version 3 or later**
([LICENSE](LICENSE)). Bundled libraries are listed in [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md)
and in the About dialog; both are generated by `node scripts/licenses.mjs`.

The ASIO build requires the ASIO SDK 2.3.4, which Steinberg offers under the GPLv3 (2.3.5 does not build with `asio-sys` 0.4.0 yet).
"ASIO" is a trademark of Steinberg Media Technologies GmbH.
