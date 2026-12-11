# Shinki Lucifen

Install the standalone core ZIP in Manager and select `shinki.emu.lucifen` for
an imported game directory. Point Manager at the root containing `SCRIPT.LPK`,
the companion `.LPK` archives, and the matching Japanese game executable. The
core reads a launcher identifier or matches the application's PE version
description against `LL_APP.INF`. Scanning checks the `SCRIPT.LPK` header and
index range. Opening checks the encrypted index and startup modules.

Enable **Skip Windows launcher validation** (`skip_launcher_validation`) to
use the original startup script's identifier when its launcher is unavailable.
The option defaults to off and applies to the launcher identity check. The
archive and save checks still apply.

**Skip legacy system controls** (`skip_legacy_system_ui`) defaults to off.
With the controls enabled, AfterStory initializes its script bindings and
uses the game’s UI sound clips through the SDK mixer. Right-click during an
AfterStory scene to open the portable system menu. In Prelude, press the
configured Cancel key while a dialogue is waiting to open it. The menu
provides Save, Load, Return to Title, and Quit.

During the story, Manager's game menu also exposes these four actions. On a
touch screen, tap the game view to reveal the menu button in the top-right
corner. Tap an action, then select a slot or answer the confirmation in the
game view. The Manager actions also work with **Skip legacy system controls**
enabled. Prelude's opening theatre has no script resume point. Saving becomes
available once the story reaches a resumable scene.

Prelude's Save and Load controls use the game’s slot banks and write
`shinkiemu-slot-*.sav` records. The skip option bypasses the dialogs invoked by
Prelude's script; quick saves remain available. AfterStory’s portable
TOB saves use `shinkiemu-tob-slot-*.sav` records and restore the saved
dialogue or choice by replaying the scene up to its recorded position. The
script-owned load screen can also list these slots.

Keep the default `cp932` setting for original Japanese archives. `gbk` is for
translated text already repacked into the matching `.LPK` archives. Changing the
encoding does not make the core load loose `SCRIPT_CHS` files or Windows patch
DLLs. Games and translation data are not distributed with the core.

To translate story dialogue at runtime, enable a translation profile or text
extension in Manager. Lucifen submits displayed dialogue and speaker names
through the asynchronous host text extension. It keeps the script's dialogue
pauses and voice resource names. Fast-forward, cancellation, and provider
failure display the text from the installed game.

For editions that request original installation media, set the advanced
`media_root` option to the root of the mounted disc or media directory.
Lucifen resolves the game's marker and setup paths inside that directory.

Use a private writable game copy when testing. Save and load from the game's
own menu, not a Manager save-state command. The save directory comes from
`LL_APP.SYS`; for save mode 2 the core writes to `.shinki/lucifen/saves` beneath
the imported root. Slot previews use the scene selected by the game, without
the save menu overlay. Keep the same imported root when starting a new
session to load a slot. To verify native playback and shutdown, use the default
audio device, leave through the game's own Quit control, and confirm that audio
stops and Manager can reopen the game.

Source builds use the two Noto Sans TrueType fonts included in `Assets/Fonts`.
Movie decoding uses ShinkiEMU's shared FFmpeg dependency. Audio goes through
the same mixer and device as game audio. The extended preferences page applies
the display, pointer, frame-skipping, and movie options available to the
portable runtime.

Manager can request an internal render size while Lucifen keeps the game's
logical coordinates. The core fits the original aspect ratio inside the
requested raster. Enable **Hardware compositing** on supported targets to
draw the game layers through the ShinkiEMU GPU scene service or the SDK's
native offscreen GPU backend. Native pixel effects and the game's bitmap
operations still use the CPU. OpenHarmony provides the adjustable CPU output.

The ARM64 OpenHarmony HAP includes Lucifen as a separate dynamic core. It uses
the same CPU frames and OFL Noto Sans fonts and plays the native 48 kHz stereo
mix through OHAudio. The diagnostic null device remains a non-OpenHarmony option.
Sound position and natural completion follow presented PCM. Normal game exit
drains the submitted tail; cancellation wakes a blocked write or drain and
does not wait for playback. Pausing stops the game and new submissions while
queued PCM plays out. The current audio session ends on a renderer error,
presentation-clock reset, or stalled device.

The standalone package includes the [MPL-2.0 source links](../../../docs/licenses/shinki-emu-lucifen/SOURCE.md),
AWS-LC attributions, dependency licenses, and a `source-commit.txt` stamp.
