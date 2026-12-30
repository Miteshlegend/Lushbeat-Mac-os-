//! Keyboard media keys, and the Windows "media overlay" (title, artist, cover and buttons on screen).
//!
//! With the overlay on, the app registers with Windows' System Media Transport Controls: Windows draws the
//! flyout and sends the keys through it. With it off (or if that fails) the keys are claimed as global hotkeys.
//! Only one of the two is ever active, so one key press never counts twice.
use std::sync::mpsc::{self, Receiver, Sender};

pub const NEXT: u32 = 0xB0;
pub const PREV: u32 = 0xB1;
pub const STOP: u32 = 0xB2;
pub const PLAY_PAUSE: u32 = 0xB3;
pub const PLAY: u32 = 0x1_0000;
pub const PAUSE: u32 = 0x1_0001;

/// What the overlay should show.
#[derive(Clone, PartialEq, Default)]
pub struct Info {
    pub title: String,
    pub artist: String,
    pub album: String,
    /// web address of the cover, empty if there is none
    pub art_url: String,
    pub secs: u32,
    pub playing: bool,
}

pub struct Media {
    rx: Receiver<u32>,
    #[cfg_attr(not(windows), allow(dead_code))]
    tx: Sender<u32>,
    #[cfg(windows)]
    win: win::Win,
    #[cfg(target_os = "macos")]
    mac: mac::Mac,
}

impl Media {
    pub fn new() -> Media {
        let (tx, rx) = mpsc::channel();
        Media {
            #[cfg(windows)]
            win: win::Win::new(tx.clone()),
            #[cfg(target_os = "macos")]
            mac: mac::Mac::new(tx.clone()),
            tx,
            rx,
        }
    }

    pub fn try_recv(&self) -> Option<u32> {
        self.rx.try_recv().ok()
    }

    /// Call often; does nothing unless the switch or the song changed.
    #[allow(unused_variables)]
    pub fn sync(&mut self, overlay: bool, hwnd: Option<isize>, info: Option<Info>) {
        #[cfg(windows)]
        self.win.sync(&self.tx, overlay, hwnd, info);
        #[cfg(target_os = "macos")]
        self.mac.sync(info);
    }
}

#[cfg(windows)]
mod win {
    use super::*;
    use souvlaki::{MediaControlEvent as Ev, MediaControls, MediaMetadata, MediaPlayback, PlatformConfig};
    use std::time::Duration;

    #[repr(C)]
    struct Msg {
        hwnd: *mut core::ffi::c_void,
        message: u32,
        wparam: usize,
        lparam: isize,
        time: u32,
        pt: [i32; 2],
    }
    #[link(name = "user32")]
    extern "system" {
        fn RegisterHotKey(hwnd: *mut core::ffi::c_void, id: i32, modifiers: u32, vk: u32) -> i32;
        fn UnregisterHotKey(hwnd: *mut core::ffi::c_void, id: i32) -> i32;
        fn GetMessageW(msg: *mut Msg, hwnd: *mut core::ffi::c_void, min: u32, max: u32) -> i32;
        fn PostThreadMessageW(thread: u32, msg: u32, wparam: usize, lparam: isize) -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentThreadId() -> u32;
    }
    const WM_HOTKEY: u32 = 0x0312;
    const WM_SET_HOTKEYS: u32 = 0x8001; // WM_APP + 1
    const MOD_NOREPEAT: u32 = 0x4000;
    const KEYS: [u32; 4] = [NEXT, PREV, STOP, PLAY_PAUSE];

    fn register(on: bool) {
        for vk in KEYS {
            unsafe {
                if !on {
                    UnregisterHotKey(std::ptr::null_mut(), vk as i32);
                } else if RegisterHotKey(std::ptr::null_mut(), vk as i32, MOD_NOREPEAT, vk) == 0 {
                    crate::yt::log(&format!("media key {vk:#x} is taken by another app"));
                }
            }
        }
    }

    pub struct Win {
        thread: u32,
        hotkeys: bool,
        controls: Option<MediaControls>,
        failed: bool,
        shown: Option<Option<Info>>,
    }

    impl Win {
        pub fn new(tx: Sender<u32>) -> Win {
            let (id_tx, id_rx) = mpsc::channel();
            // hotkeys belong to the thread that registered them, so it needs its own message loop
            std::thread::spawn(move || {
                register(true); // also creates this thread's message queue
                let _ = id_tx.send(unsafe { GetCurrentThreadId() });
                let mut msg: Msg = unsafe { std::mem::zeroed() };
                while unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) } > 0 {
                    match msg.message {
                        WM_HOTKEY => {
                            if tx.send(msg.wparam as u32).is_err() {
                                break;
                            }
                        }
                        WM_SET_HOTKEYS => {
                            register(false);
                            if msg.wparam != 0 {
                                register(true);
                            }
                        }
                        _ => {}
                    }
                }
            });
            Win { thread: id_rx.recv().unwrap_or(0), hotkeys: true, controls: None, failed: false, shown: None }
        }

        fn set_hotkeys(&mut self, on: bool) {
            if self.hotkeys != on {
                self.hotkeys = on;
                unsafe {
                    PostThreadMessageW(self.thread, WM_SET_HOTKEYS, on as usize, 0);
                }
            }
        }

        fn open(tx: &Sender<u32>, hwnd: isize) -> Result<MediaControls, souvlaki::Error> {
            let mut c = MediaControls::new(PlatformConfig { dbus_name: "lushbeat", display_name: "Lushbeat", hwnd: Some(hwnd as *mut _) })?;
            let tx = tx.clone();
            c.attach(move |e| {
                let key = match e {
                    Ev::Play => PLAY,
                    Ev::Pause => PAUSE,
                    Ev::Toggle => PLAY_PAUSE,
                    Ev::Next => NEXT,
                    Ev::Previous => PREV,
                    Ev::Stop => STOP,
                    _ => return,
                };
                let _ = tx.send(key);
            })?;
            Ok(c)
        }

        pub fn sync(&mut self, tx: &Sender<u32>, overlay: bool, hwnd: Option<isize>, info: Option<Info>) {
            if !overlay {
                if let Some(mut c) = self.controls.take() {
                    let _ = c.detach();
                }
                self.failed = false;
                self.shown = None;
                self.set_hotkeys(true);
                return;
            }
            if self.controls.is_none() && !self.failed {
                let Some(hwnd) = hwnd else { return };
                match Self::open(tx, hwnd) {
                    Ok(c) => {
                        self.controls = Some(c);
                        self.set_hotkeys(false);
                    }
                    Err(e) => {
                        self.failed = true;
                        crate::yt::log(&format!("media overlay unavailable: {e}"));
                    }
                }
            }
            let Some(c) = self.controls.as_mut() else { return };
            if self.shown.as_ref() == Some(&info) {
                return;
            }
            let r = match &info {
                None => c.set_playback(MediaPlayback::Stopped),
                Some(i) => {
                    let art = (!i.art_url.is_empty()).then_some(i.art_url.as_str());
                    let meta = MediaMetadata {
                        title: Some(&i.title),
                        artist: Some(&i.artist),
                        album: Some(&i.album),
                        cover_url: art,
                        duration: Some(Duration::from_secs(i.secs as u64)),
                    };
                    let state = if i.playing { MediaPlayback::Playing { progress: None } } else { MediaPlayback::Paused { progress: None } };
                    c.set_metadata(meta).and_then(|_| c.set_playback(state))
                }
            };
            if let Err(e) = r {
                crate::yt::log(&format!("media overlay update failed: {e}"));
            }
            self.shown = Some(info);
        }
    }
}

/// Now Playing and remote commands: earbuds (AirPods / TWS), media keys, Control Centre, lock screen.
#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use souvlaki::{MediaControlEvent as Ev, MediaControls, MediaMetadata, MediaPlayback, PlatformConfig};

    pub struct Mac { controls: Option<MediaControls>, shown: Option<Info> }

    impl Mac {
        pub fn new(tx: Sender<u32>) -> Mac {
            let mut controls = MediaControls::new(PlatformConfig { dbus_name: "lushbeat", display_name: "Lushbeat", hwnd: None }).ok();
            if let Some(c) = controls.as_mut() {
                let _ = c.attach(move |e| {
                    let key = match e {
                        Ev::Play => PLAY,
                        Ev::Pause => PAUSE,
                        Ev::Toggle => PLAY_PAUSE,
                        Ev::Next => NEXT,
                        Ev::Previous => PREV,
                        Ev::Stop => STOP,
                        _ => return,
                    };
                    let _ = tx.send(key);
                });
            }
            Mac { controls, shown: None }
        }

        pub fn sync(&mut self, info: Option<Info>) {
            if self.shown == info { return }
            let Some(c) = self.controls.as_mut() else { return };
            if let Some(i) = &info {
                let _ = c.set_metadata(MediaMetadata {
                    title: Some(&i.title),
                    artist: Some(&i.artist),
                    album: Some(&i.album),
                    cover_url: (!i.art_url.is_empty()).then_some(i.art_url.as_str()),
                    duration: Some(std::time::Duration::from_secs(i.secs as u64)),
                });
            }
            let _ = c.set_playback(match &info {
                None => MediaPlayback::Stopped,
                Some(i) if i.playing => MediaPlayback::Playing { progress: None },
                Some(_) => MediaPlayback::Paused { progress: None },
            });
            self.shown = info;
        }
    }
}
