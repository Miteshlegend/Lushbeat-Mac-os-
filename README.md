# Lushbeat

A fast desktop music player for Windows 10 and 11, written in Rust on GPUI, for your local library and YouTube Music.

GPUI owns the window, the input and the DirectX 11 presentation; Lushbeat's own renderer draws the glass interface that GPUI puts on screen.

## Features
- **Your own playlists**: “New playlist” in the sidebar, then the + at the end of any song (library or search) or the + in the full-screen player adds it. Playlists can mix library and online songs and are kept in `%APPDATA%\Lushbeat\playlists.tsv`.
- **Search while typing**: suggestions appear under the search box on every keystroke and the results follow a moment after you stop typing; no Enter needed (Settings → Display preferences)
- **Glowing lyrics**: the line being sung glows in the song's colour, and the glow grows with the words (Settings → Display preferences)
- **Word-synced lyrics**: the line being sung fills from left to right, word by word. Sources without word timing spread each line's words across its duration; lyrics without any timing scroll with the song.
- **Lyrics in English letters**: the “English letters” button under the volume in the full-screen player writes Hindi, Urdu, Punjabi, Bengali, Tamil, Korean, Japanese, Russian and other lyrics the way they sound (तुम ही हो → Tum hi ho). Nothing is translated. The lines are worked out on the computer at once and then replaced by Google Translate's romanisation when it answers (the lines in another script are sent to it only while the switch is on); the word-by-word fill keeps following the song. Try it with `lushbeat --romantest "<text>"`.
- **Lyrics providers** — credit to [lrc.red](https://lrc.red), BiniLyrics, [BetterLyrics](https://betterlyrics.org), LyricsPlus, SimpMusic, Unison, Megalobiz, KuGou, [LRCLIB](https://lrclib.net) and Genius. Every timed source is asked at once; a word-timed answer wins, then the first line-timed one. Genius (words only) is asked last.
- **Media overlay** (Windows 10/11): the keyboard's media keys show the song, artist and cover on screen; switch it in Settings → Display preferences
- **Start-up animation**: a beat opens into sound ribbons that gather into the Lushbeat name (click or press a key to skip)
- **Home** with your YouTube Music playlists, recently streamed songs and your library
- **Sign in**: Settings → Sign in with Google (opens a Chrome/Edge window on Google's own login page; the session is saved locally). Your playlists and Liked songs then appear on Home. Sign out deletes the file.
- **Equalizer**: 10 bands + preamp, presets, live response curve
- **Automix**: equal-power crossfade between songs (1–12 s) and autoplay of similar songs when a YouTube queue ends; skipping or picking a song fades over briefly too
- **Queue**: the list button in the player bar and the full-screen player shows what plays next; click a song to jump to it
- **Shuffle**: every song of the list plays once in a random order, and Previous goes back through it
- **Playlists have their own page**: opening a playlist from your account no longer replaces the search results, and Search always shows your search
- **Extras row** under the volume in the full-screen player: Queue, Add to playlist, Lyrics and English letters are round icons that open into a named pill under the mouse; Lyrics is off by default: the player then sits in the middle of the window, and moves to the left to make room when Lyrics is switched on (the Queue button shows what plays next) and both switches are remembered
- A song is always the whole song: a helper download that failed or ran out of time is thrown away instead of being played as if it were complete, a link that keeps breaking is replaced by a full download, and the sound output is opened again if its device drops out
- A song never skips by itself: an online song whose connection drops is reconnected and continues where it stopped (after repeated failures it pauses, and play tries again), and a damaged spot in a file is passed over instead of ending the song
- **Addons**: lossless/FLAC toggle, cubic high-quality resampling, quality badges (FLAC / Hi-Res / bit depth / sample rate)
- Streaming needs `yt-dlp` (one-click install on the YouTube Music page)

Settings live in `%APPDATA%\Lushbeat\config.txt` (migrated from the old `Laya` folder).
Treat `yt-cookies.txt` like a password: it gives access to your Google account session.

## Build
On Windows (Rust stable, Visual Studio Build Tools with the Windows SDK): `cargo build --release` → `target/release/lushbeat.exe`. On GitHub: push, then Actions → "Build Windows" → download artifact `lushbeat-windows`.

Cross-building from Linux (`--target x86_64-pc-windows-gnu`) needs GPUI's compiled shaders: `GPUI_SHADERS_DIR=$PWD/gpui-shaders cargo build --release --target x86_64-pc-windows-gnu`. The `.cso` files in `gpui-shaders/` were compiled from gpui 0.3.0's `shaders.hlsl` with Microsoft's `d3dcompiler_47`; rebuild them when GPUI is updated.

The icon (`assets/lushbeat.ico`) is put into `lushbeat.exe` by `build.rs`; cross-builds need `x86_64-w64-mingw32-windres` on the PATH and mingw's `libpthread.a` on the linker's search path. `assets/logo.png` is the same logo for the sidebar.

Installer: `makensis installer/lushbeat.nsi` after copying `lushbeat.exe` next to the script → `Lushbeat-Setup.exe` (per-user install, no administrator rights, Lushbeat icon and artwork from `installer/side.bmp` and `installer/header.bmp`).

Drawing speed: the shapes drawn every frame (rounded rectangles, covers, shadows, glows, the glass panels) are rasterised by `src/fast.rs` and `src/glass.rs` in integer loops across cores, and the page behind the opening or closing player is drawn and frosted once and then only copied. Measure with `lushbeat --bench [--size 1920x1080] [--np] [--trans --frames]`.

Needs Windows 10 version 1903 or later, or Windows 11.

Dev helpers: `lushbeat --screenshot out.png [--size WxH] [--page stream|library|search|settings] [--np] [--signed] [--playlist] [--playlists --modal name|pick] [--suggest] [--hindi [--roman]]`, `lushbeat --bench`, `lushbeat --suggesttest <text>`, `lushbeat --yttest <video id> [file]` (decodes a whole online song and reports where it ends, or saves it).
