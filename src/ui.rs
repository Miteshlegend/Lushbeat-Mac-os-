//! Application state, playback control and input handling.
//! Rendering lives in `ui/chrome.rs` (background, sidebar, player) and `ui/pages.rs` (pages).
mod chrome;
mod home;
mod pages;
mod settings_page;

use crate::anim::*;
use crate::audio::{Fx, Player};
use crate::settings::{self, Settings, BANDS};
use crate::draw::*;
use crate::glass::Glass;
use crate::library::*;
use crate::text::Fonts;
use crate::yt::{self, YtTrack};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tiny_skia::*;
use crate::lyrics::{self, Lyrics};
use crate::playlists::{self, Item, Playlist};

/// A key press, as the window host reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Escape,
    Enter,
    Backspace,
    Space,
    Left,
    Right,
    Up,
    Down,
    MediaPlayPause,
    MediaNext,
    MediaPrev,
    Other,
}

pub struct KeyEvent {
    pub key: Key,
    /// Text the key types, if any.
    pub text: Option<String>,
}

const ID_NAV: u32 = 1; // 1..=4
const ID_PLAY: u32 = 10;
const ID_NEXT: u32 = 11;
const ID_PREV: u32 = 12;
const ID_EXPAND: u32 = 13;
const ID_CLOSE: u32 = 14;
const ID_SEEK: u32 = 15;
const ID_VOL: u32 = 16;
const ID_ADD: u32 = 17;
const ID_NPSEEK: u32 = 18;
const ID_NPVOL: u32 = 19;
const ID_SHUF: u32 = 20;
const ID_REP: u32 = 21;
const ID_SEARCH: u32 = 22;
const ID_HELPER: u32 = 23;
const ID_OPEN_STREAM: u32 = 24;
const ID_HERO_PLAY: u32 = 25;
const ID_CLEAR: u32 = 26;
const ID_GO_SEARCH: u32 = 27;
const ID_SETTINGS: u32 = 5; // sidebar entry
const ID_EQ_ON: u32 = 30;
const ID_AUTOMIX: u32 = 31;
const ID_SIMILAR: u32 = 32;
const ID_LOSSLESS: u32 = 33;
const ID_HQ: u32 = 34;
const ID_BADGES: u32 = 35;
const ID_SIGNIN: u32 = 36;
const ID_SIGNOUT: u32 = 37;
const ID_EQ_RESET: u32 = 38;
const ID_PREAMP: u32 = 39;
const ID_FADE: u32 = 40;
const ID_REFRESH_PL: u32 = 41;
const ID_GO_SETTINGS: u32 = 42;
const ID_SCROLL: u32 = 43;
const ID_SIGNIN_CANCEL: u32 = 44;
const ID_DISCORD: u32 = 45;
const ID_DISCORD_ID: u32 = 46;
const ID_OVERLAY: u32 = 47;
const ID_NEWPL: u32 = 48;
const ID_PLPLAY: u32 = 49;
const ID_PLDEL: u32 = 50;
const ID_MODAL_OK: u32 = 51;
const ID_MODAL_CANCEL: u32 = 52;
const ID_PICK_NEW: u32 = 53;
const ID_ADDCUR: u32 = 54;
const ID_GLOW: u32 = 55;
const ID_INSTANT: u32 = 56;
const ID_QUEUE: u32 = 57;
const ID_ROMAN: u32 = 58; // lyrics in English letters, in the full-screen player
const ID_LYRICS: u32 = 59; // show or hide the lyrics in the full-screen player
/// Added to a button's id to name the spring that folds it in and out of the row under the volume.
const DOCK_KEY: u32 = 0x7000_0000;
/// The spring that moves the full-screen player between the middle (0) and the left, beside the lyrics (1).
const NP_SIDE_KEY: u32 = 0x7F00_0000;
const ID_SUGG: u32 = 1_100; // search suggestions
const ID_LPL: u32 = 3_300; // playlists made in Lushbeat (sidebar)
const ID_PICK: u32 = 3_500; // playlists in the "Add to playlist" window
const ID_ADD_L: u32 = 2_000_000; // "+" on a library row
const ID_ADD_Y: u32 = 3_000_000; // "+" on an online row
const ID_PLROW: u32 = 4_000_000; // a song inside an open playlist
const ID_PLREM: u32 = 5_000_000; // its remove button
const ID_BAND: u32 = 2_000; // 10 vertical sliders
const ID_PRESET: u32 = 2_100;
const ID_PLAYLIST: u32 = 3_000;
const ID_RECENT: u32 = 4_000;
const ID_BLOCK: u32 = 99;
const ID_GLOWAMT: u32 = 60; // slider: how strongly the sung line glows
const ID_HOME: u32 = 6_000; // cards of the Home shelves
const ID_CHIP: u32 = 1_000;
const ID_ROW: u32 = 100_000;
const ID_CARD: u32 = 500_000;
const ID_YROW: u32 = 700_000;
const ID_UPNEXT: u32 = 900_000;

const WHITE: [f32; 3] = [1.0, 1.0, 1.0];
const INK: [f32; 3] = [0.035, 0.035, 0.06];
const BASE: [f32; 3] = [0.026, 0.027, 0.042];

pub const CHIPS: [(&str, &str); 8] = [
    ("Top hits", "top hits this week"),
    ("Chill", "chill vibes"),
    ("Focus", "focus music"),
    ("Workout", "workout motivation"),
    ("Bollywood", "bollywood hits"),
    ("Punjabi", "punjabi hits"),
    ("Lo-fi", "lofi beats"),
    ("Throwback", "90s hits"),
];

#[derive(Clone, Copy, PartialEq)]
pub enum Page {
    Home,
    Search,
    Library,
    Stream,
    Settings,
    /// One of the playlists made in Lushbeat (`App::lpl_open`).
    Playlist,
    /// One of the playlists of the signed-in account (`App::apl_open`); its songs are kept apart from the search results.
    Account,
}

/// The small window that asks for a playlist name, or which playlist a song goes into.
#[derive(Clone)]
enum Modal {
    Name { then: Option<Item> },
    Pick { item: Item },
    /// The songs that play next.
    Queue,
}

/// One row of the queue: the song in a slot of the list that is playing.
pub(crate) struct QItem {
    pub title: String,
    pub artist: String,
    pub slot: usize,
    /// Its place in the library, for a library song.
    pub lib: Option<usize>,
    /// Its id, for an online song.
    pub yid: Option<String>,
}

/// How long the old song takes to fade out when the user picks or skips to another one.
const SKIP_FADE: f32 = 1.5;
/// How often in a row a broken connection is tried again without the song getting any further.
const CUT_TRIES: u32 = 6;
/// From this try on, reconnecting downloads the whole song with the helper instead of asking for another link.
const WHOLE_AFTER: u32 = 3;

#[derive(Clone, Copy, PartialEq)]
enum Repeat {
    Off,
    All,
    One,
}

#[derive(Clone, PartialEq)]
enum YStatus {
    Idle,
    Searching,
    Empty,
    Error(String),
}

#[derive(Clone, PartialEq)]
enum PlState {
    Idle,
    Loading,
    Error(String),
}

enum AcctMsg {
    Name(Option<String>),
    Playlists(Result<Vec<yt::Playlist>, String>),
}

#[derive(Clone, PartialEq)]
enum Helper {
    Missing,
    Ready,
    Installing,
    Failed(String),
}

struct Hit {
    id: u32,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

pub struct Canvas {
    pub frame: Pixmap,
    pub scene: Pixmap,
    pub small: Pixmap,
    pub fonts: Fonts,
    grain: Vec<i8>,
    /// Pre-rendered ambient background (refreshed a few times a second, not every frame).
    bg: Pixmap,
    bg_t: f32,
    bg_pal: Palette,
    /// Pre-rendered sidebar (glass + background behind it).
    side: Option<Vec<u8>>,
    np_cache: Option<Vec<u8>>,
    /// The logo at the size the sidebar shows it.
    logo: Option<(u32, Pixmap)>,
    /// The frozen page behind the opening / closing player, frosted once at full size.
    frost: Option<Vec<u8>>,
    page_snap: Option<(Vec<u8>, Vec<Post>)>,
    np_t: f32,
}

#[derive(Clone)]
enum Post {
    Text { s: String, x: f32, y: f32, px: f32, bold: bool, rgb: [f32; 3], a: f32, mw: Option<f32>, ls: f32 },
    Icon { k: Icon, cx: f32, cy: f32, s: f32, rgb: [f32; 3], a: f32 },
    Rect { x: f32, y: f32, w: f32, h: f32, r: f32, rgb: [f32; 3], a: f32 },
}

struct PGlass {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    g: Glass,
}

struct ArtMsg {
    gen: u32,
    big: Option<(Vec<u8>, Palette)>,
    small: Option<Vec<u8>>,
}

/// What the player bar needs to know about whatever is playing.
struct Now {
    title: String,
    artist: String,
    album: String,
    dur: f32,
    stream: bool,
}

pub struct App {
    pub w: u32,
    pub h: u32,
    pub k: f32,
    pub time: f32,
    pub cv: Canvas,
    /// Start-up animation, gone once it has played.
    intro: Option<crate::intro::Intro>,

    pub lib: Vec<Track>,
    thumbs: Vec<Option<Pixmap>>,
    results: Vec<usize>,
    results_dirty: bool,
    pub query: String,

    page: Page,
    page_enter: Spring,
    page_t: f32,
    pill: Spring,
    np: Spring,
    play_sp: Spring,
    art_sc: Spring,
    title_fade: Spring,
    eq: Spring,
    toast_sp: Spring,
    scroll: f32,
    scroll_t: f32,
    scroll_max: f32,

    hv: HashMap<u32, Spring>,
    pr: HashMap<u32, Spring>,
    pub mouse: (f32, f32),
    pub hover: Option<u32>,
    down: Option<u32>,
    hits: Vec<Hit>,
    sliders: HashMap<u32, (f32, f32)>,
    vsliders: HashMap<u32, (f32, f32)>,
    drag: Option<u32>,
    drag_frac: f32,
    post: Vec<Post>,
    pglass: Vec<PGlass>,

    pub cur: Option<usize>,
    pub player: Option<Player>,
    pub playing: bool,
    pub volume: f32,
    shuffle: bool,
    repeat: Repeat,
    rng: u64,
    demo: bool,
    demo_pos: f32,
    art_big: Option<Pixmap>,
    art_small: Option<Pixmap>,
    art_gen: u32,
    art_rx: Option<Receiver<ArtMsg>>,
    pal: Palette,
    pal_t: Palette,
    lyrics: Vec<(f32, String)>,
    lyr_px: HashMap<usize, Pixmap>,
    /// The blurred copy of each rasterised lyric line, for its glow.
    lyr_glow: HashMap<usize, chrome::Halo>,
    lyr_cache: Option<((usize, u32, usize), Vec<Vec<String>>, Vec<f32>)>,
    lyric_active: f32,
    lyr_rx: Option<Receiver<(u32, Lyrics)>>,
    folder_rx: Option<Receiver<Option<PathBuf>>>,
    /// Per line: the timed words (start, end, visible characters) behind the left-to-right fill.
    lyr_words: Vec<Vec<lyrics::Word>>,
    /// Per line, per wrapped row: each word's left edge, right edge, start and end time.
    lyr_rows: Vec<Vec<Vec<[f32; 4]>>>,
    /// Lyrics without timing: they scroll with the song instead of following the words.
    lyr_plain: bool,
    /// Playback clock for the fill, advanced every frame so it moves evenly between audio updates.
    lyr_clock: f32,
    /// The lyrics as they arrived, in the song's own script.
    lyr_src: Lyrics,
    /// The same lines in English letters, once they have been worked out.
    lyr_rom: Option<Vec<String>>,
    /// True when some line is not in English letters: the switch is offered.
    lyr_foreign: bool,
    /// Counts lyrics changes, so an answer for an earlier song is dropped.
    rom_gen: u32,
    rom_rx: Option<Receiver<(u32, Vec<String>)>>,

    folders: Vec<PathBuf>,
    scan_rx: Option<Receiver<Vec<Track>>>,
    scan_progress: Arc<AtomicUsize>,
    scanning: bool,
    thumb_rx: Option<Receiver<Thumb>>,

    // ── streaming ──
    yq: String,
    ylast: String,
    yt: Vec<YtTrack>,
    yt_thumbs: HashMap<String, Pixmap>,
    ystatus: YStatus,
    ysearch_gen: u32,
    ysearch_rx: Option<Receiver<(u32, Result<Vec<YtTrack>, String>)>>,
    ythumb_tx: Sender<(u32, String, Vec<u8>)>,
    ythumb_rx: Receiver<(u32, String, Vec<u8>)>,
    ytrack: Option<YtTrack>,
    yqueue: Vec<YtTrack>,
    yq_idx: usize,
    ybuf: bool,
    play_gen: u32,
    play_rx: Option<Receiver<(u32, Result<yt::Resolved, String>)>>,
    ytdlp: Option<PathBuf>,
    helper: Helper,
    helper_rx: Option<Receiver<Result<PathBuf, String>>>,
    helper_prog: Arc<AtomicU32>,
    toast: Option<(String, f32)>,
    /// Seconds of full-rate redraws left after the last input.
    awake: f32,
    last_draw: f32,

    // ── home shelves ──
    releases: Vec<YtTrack>,
    home_artists: Vec<String>,
    home_art: HashMap<String, Pixmap>,
    home_rx: Option<Receiver<home::HomeMsg>>,
    station_rx: Option<Receiver<(u32, Result<Vec<YtTrack>, String>)>>,
    /// The moving background of the full-screen player.
    artbg: crate::artbg::ArtBg,

    // ── settings / audio ──
    pub set: Settings,
    fx: Arc<Fx>,
    rpc: Option<crate::discord::Rpc>,
    rpc_last: Option<(String, bool, f32, std::time::Instant)>,
    rpc_check: f32,
    swv: HashMap<u32, Spring>,
    fmt_info: (String, bool),
    /// With shuffle on: every slot of the queue once, in the order it plays, and the place in it.
    order: Vec<usize>,
    order_pos: usize,
    /// Reconnecting an online song that broke off: tries so far, where it last broke, the fresh link on its way.
    /// The song that was playing has run out (set while the next one is started).
    ended: bool,
    cut_tries: u32,
    cut_last: f32,
    cut_rx: Option<Receiver<(u32, Result<yt::Resolved, String>)>>,
    /// When the next try to reconnect is due, after one failed.
    cut_retry: Option<Instant>,
    /// Reconnecting was given up and the song paused; pressing play tries again.
    cut_stalled: bool,
    xf_swap: bool,
    next_pick: Option<Option<usize>>,
    pre: Option<(String, yt::Resolved)>,
    pre_rx: Option<Receiver<(String, Result<yt::Resolved, String>)>>,
    pre_tried: bool,
    radio_rx: Option<Receiver<(u32, Result<Vec<YtTrack>, String>)>>,

    // ── account ──
    auth: Option<yt::Auth>,
    signin_rx: Option<Receiver<Result<(), String>>>,
    signin_cancel: Arc<std::sync::atomic::AtomicBool>,
    account: Option<String>,
    playlists: Vec<yt::Playlist>,
    pl_state: PlState,
    acct_rx: Option<Receiver<AcctMsg>>,
    pl_thumbs: HashMap<String, Pixmap>,
    plthumb_tx: Sender<(String, Vec<u8>)>,
    plthumb_rx: Receiver<(String, Vec<u8>)>,
    recent: Vec<YtTrack>,
    /// The account playlist that is open: its songs, name, place in `playlists` and loading state.
    apl: Vec<YtTrack>,
    apl_title: String,
    apl_open: usize,
    apl_status: YStatus,
    /// Counts openings; starts high so it never equals a search's number (they share the thumbnail channel).
    apl_gen: u32,
    apl_rx: Option<Receiver<(u32, Result<Vec<YtTrack>, String>)>>,

    // ── playlists made in Lushbeat ──
    lpl: Vec<Playlist>,
    lpl_open: usize,
    /// Where each library file sits in `lib`.
    lib_index: HashMap<PathBuf, usize>,
    /// Library songs queued by a playlist, in its order. Empty: the library's own order.
    lq: Vec<usize>,
    modal: Option<Modal>,
    modal_text: String,
    modal_scroll: usize,
    modal_sp: Spring,

    // ── search while typing ──
    /// Seconds since the search text last changed, while a search for it is still due.
    ytype_t: Option<f32>,
    sugg: Vec<String>,
    sugg_rx: Option<Receiver<(String, Vec<String>)>>,
    /// The results on screen came from typing, not from Enter: the next ones replace them in place.
    ylive: bool,
}

const DEFAULT_PAL: Palette = [[0.42, 0.34, 0.95], [0.12, 0.62, 0.80], [0.90, 0.30, 0.55]];

fn seed_of(s: &str) -> u32 {
    let mut h: u32 = 2166136261;
    for b in s.bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(16777619);
    }
    h
}

fn fmt_time(s: f32) -> String {
    let s = s.max(0.0) as u32;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

fn wrap(fonts: &mut Fonts, s: &str, px: f32, bold: bool, maxw: f32) -> Vec<String> {
    let mut lines = Vec::new();
    let mut cur = String::new();
    for word in s.split_whitespace() {
        let trial = if cur.is_empty() { word.to_string() } else { format!("{cur} {word}") };
        if !cur.is_empty() && fonts.measure(&trial, px, bold) > maxw {
            lines.push(std::mem::take(&mut cur));
            cur = word.to_string();
        } else {
            cur = trial;
        }
    }
    if !cur.is_empty() || lines.is_empty() {
        lines.push(cur);
    }
    lines
}

fn make_grain() -> Vec<i8> {
    let mut v = Vec::with_capacity(256 * 256);
    let mut x: u32 = 0x9E3779B9;
    for _ in 0..256 * 256 {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        // roughly triangular distribution in -3..=3
        let a = (x & 0xff) as i32 % 4;
        let b = ((x >> 8) & 0xff) as i32 % 4;
        v.push((a + b - 3) as i8);
    }
    v
}

impl App {
    fn blank(w: u32, h: u32, k: f32) -> App {
        let (w, h) = (w.max(320), h.max(240));
        let (ttx, trx) = mpsc::channel();
        let (pltx, plrx) = mpsc::channel();
        App {
            w,
            h,
            k,
            time: 0.0,
            intro: None,
            cv: Canvas {
                frame: Pixmap::new(w, h).unwrap(),
                scene: Pixmap::new(w, h).unwrap(),
                small: Pixmap::new((w + 7) / 8, (h + 7) / 8).unwrap(),
                fonts: Fonts::new(),
                grain: make_grain(),
                bg: Pixmap::new(w, h).unwrap(),
                bg_t: -10.0,
                bg_pal: DEFAULT_PAL,
                side: None,
                np_cache: None,
                logo: None,
                frost: None,
                page_snap: None,
                np_t: 0.0,
            },
            lib: Vec::new(),
            thumbs: Vec::new(),
            results: Vec::new(),
            results_dirty: true,
            query: String::new(),
            page: Page::Home,
            page_enter: Spring::tuned(1.0, 150.0, 20.0),
            page_t: 10.0,
            pill: Spring::tuned(0.0, 320.0, 26.0),
            np: Spring::tuned(0.0, 150.0, 19.0),
            play_sp: Spring::tuned(0.0, 260.0, 24.0),
            art_sc: Spring::tuned(0.0, 120.0, 12.0),
            title_fade: Spring::tuned(1.0, 120.0, 18.0),
            eq: Spring::tuned(0.0, 80.0, 14.0),
            toast_sp: Spring::tuned(0.0, 240.0, 22.0),
            scroll: 0.0,
            scroll_t: 0.0,
            scroll_max: 0.0,
            hv: HashMap::new(),
            pr: HashMap::new(),
            mouse: (-1.0, -1.0),
            hover: None,
            down: None,
            hits: Vec::new(),
            sliders: HashMap::new(),
            vsliders: HashMap::new(),
            drag: None,
            drag_frac: 0.0,
            post: Vec::new(),
            pglass: Vec::new(),
            cur: None,
            player: None,
            playing: false,
            volume: 0.8,
            shuffle: false,
            repeat: Repeat::All,
            rng: 0x2545F4914F6CDD1D,
            demo: false,
            demo_pos: 0.0,
            art_big: None,
            art_small: None,
            art_gen: 0,
            art_rx: None,
            pal: DEFAULT_PAL,
            pal_t: DEFAULT_PAL,
            lyrics: Vec::new(),
            lyr_px: HashMap::new(),
            lyr_glow: HashMap::new(),
            lyr_cache: None,
            lyric_active: 0.0,
            lyr_rx: None,
            folder_rx: None,
            lyr_words: Vec::new(),
            lyr_rows: Vec::new(),
            lyr_plain: false,
            lyr_clock: 0.0,
            lyr_src: Lyrics::default(),
            lyr_rom: None,
            lyr_foreign: false,
            rom_gen: 0,
            rom_rx: None,
            folders: Vec::new(),
            scan_rx: None,
            scan_progress: Arc::new(AtomicUsize::new(0)),
            scanning: false,
            thumb_rx: None,
            yq: String::new(),
            ylast: String::new(),
            yt: Vec::new(),
            yt_thumbs: HashMap::new(),
            ystatus: YStatus::Idle,
            ysearch_gen: 0,
            ysearch_rx: None,
            ythumb_tx: ttx,
            ythumb_rx: trx,
            ytrack: None,
            yqueue: Vec::new(),
            yq_idx: 0,
            ybuf: false,
            play_gen: 0,
            play_rx: None,
            ytdlp: None,
            helper: Helper::Missing,
            helper_rx: None,
            helper_prog: Arc::new(AtomicU32::new(0)),
            toast: None,
            awake: 1.0,
            last_draw: 0.0,
            releases: Vec::new(),
            home_artists: Vec::new(),
            home_art: HashMap::new(),
            home_rx: None,
            station_rx: None,
            artbg: Default::default(),
            set: Settings::default(),
            fx: Fx::new(),
            rpc: None,
            rpc_last: None,
            rpc_check: 0.0,
            swv: HashMap::new(),
            fmt_info: (String::new(), false),
            order: Vec::new(),
            order_pos: 0,
            ended: false,
            cut_tries: 0,
            cut_last: -10.0,
            cut_rx: None,
            cut_retry: None,
            cut_stalled: false,
            xf_swap: false,
            next_pick: None,
            pre: None,
            pre_rx: None,
            pre_tried: false,
            radio_rx: None,
            auth: None,
            signin_rx: None,
            signin_cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            account: None,
            playlists: Vec::new(),
            pl_state: PlState::Idle,
            acct_rx: None,
            pl_thumbs: HashMap::new(),
            plthumb_tx: pltx,
            plthumb_rx: plrx,
            recent: Vec::new(),
            apl: Vec::new(),
            apl_title: String::new(),
            apl_open: 0,
            apl_status: YStatus::Idle,
            apl_gen: 1 << 31,
            apl_rx: None,
            lpl: Vec::new(),
            lpl_open: 0,
            lib_index: HashMap::new(),
            lq: Vec::new(),
            modal: None,
            modal_text: String::new(),
            modal_scroll: 0,
            modal_sp: Spring::tuned(0.0, 260.0, 24.0),
            ytype_t: None,
            sugg: Vec::new(),
            sugg_rx: None,
            ylive: false,
        }
    }

    pub fn new(w: u32, h: u32, k: f32) -> App {
        let mut a = App::blank(w, h, k);
        a.intro = Some(crate::intro::Intro::new());
        let cfg = settings::load();
        a.folders = cfg.folders;
        a.volume = cfg.volume;
        a.set = cfg.set;
        crate::discord::start_detector();
        a.apply_settings(false);
        a.player = Some(Player::new(cfg.volume, a.fx.clone()));
        a.recent = load_recent();
        a.lpl = playlists::load();
        {
            let items: Vec<(String, String)> = a.recent.iter().map(|t| (t.id.clone(), t.art_url.clone())).collect();
            let ttx = a.plthumb_tx.clone();
            std::thread::spawn(move || {
                for (id, url) in items {
                    if let Some(rgba) = yt::fetch_thumb(&url, 128) {
                        if ttx.send((id, rgba)).is_err() {
                            return;
                        }
                    }
                }
            });
        }
        a.auth = yt::load_auth();
        if a.auth.is_some() {
            a.fetch_account();
        }
        a.ytdlp = yt::find_ytdlp();
        // have recently played songs ready before they are clicked
        for t in a.recent.iter().take(6) {
            yt::prefetch(&t.id);
        }
        a.helper = if a.ytdlp.is_some() { Helper::Ready } else { Helper::Missing };
        a.rng ^= std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1);
        a.start_scan();
        a
    }

    /// Fake library + a "playing" state, used for headless screenshots.
    pub fn demo(w: u32, h: u32, k: f32) -> App {
        let mut a = App::blank(w, h, k);
        a.demo = true;
        a.helper = Helper::Ready;
        let names = [
            ("Midnight Static", "Nova Harbor", "Glass Hours"),
            ("Paper Lanterns", "Nova Harbor", "Glass Hours"),
            ("Slow Orbit", "The Velvet Engines", "Daylight Machines"),
            ("Afterimage", "The Velvet Engines", "Daylight Machines"),
            ("Saltwater Mile", "Mira Okafor", "Low Tide Letters"),
            ("Neon Parade", "Mira Okafor", "Low Tide Letters"),
            ("Quiet Frequencies", "Juniper & Moss", "Field Notes"),
            ("Cartography of Rain", "Juniper & Moss", "Field Notes"),
            ("Golden Static", "Lumen Choir", "Halo Season"),
            ("Tin Roof Summer", "Lumen Choir", "Halo Season"),
            ("Drifting Compass", "Kaito Rivera", "Ten Windows"),
            ("Overexposed", "Kaito Rivera", "Ten Windows"),
            ("Blue Hour Radio", "Sable Coast", "Night Swim"),
            ("Satellite Lullaby", "Sable Coast", "Night Swim"),
        ];
        for (i, (t, ar, al)) in names.iter().enumerate() {
            a.lib.push(Track {
                path: PathBuf::from(format!("demo{i}.flac")),
                title: t.to_string(),
                artist: ar.to_string(),
                album: al.to_string(),
                dur: 150.0 + (i as f32 * 17.0) % 120.0,
            });
            let (pix, _) = gen_art(seed_of(t), 128);
            a.thumbs.push(Some(pix));
        }
        a.lib_index = a.lib.iter().enumerate().map(|(i, t)| (t.path.clone(), i)).collect();
        a.results_dirty = true;
        a
    }

    pub fn resize(&mut self, w: u32, h: u32, k: f32) {
        let (w, h) = (w.max(320), h.max(240));
        if (w, h) == (self.w, self.h) && (k - self.k).abs() < 1e-3 {
            return;
        }
        self.w = w;
        self.h = h;
        self.k = k;
        self.cv.frame = Pixmap::new(w, h).unwrap();
        self.cv.scene = Pixmap::new(w, h).unwrap();
        self.cv.small = Pixmap::new((w + 7) / 8, (h + 7) / 8).unwrap();
        self.cv.bg = Pixmap::new(w, h).unwrap();
        self.cv.bg_t = -10.0;
        self.cv.side = None;
        self.cv.np_cache = None;
        self.cv.page_snap = None;
        self.cv.frost = None;
        self.awake = 0.8;
    }

    // ───────────────────────── small state helpers ─────────────────────────

    fn rand(&mut self) -> u32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        (self.rng >> 16) as u32
    }

    fn toast(&mut self, s: impl Into<String>) {
        self.toast = Some((s.into(), 5.0));
    }

    fn has_track(&self) -> bool {
        self.cur.is_some() || self.ytrack.is_some()
    }

    fn now(&self) -> Option<Now> {
        if let Some(t) = &self.ytrack {
            return Some(Now { title: t.title.clone(), artist: t.artist.clone(), album: t.album.clone(), dur: t.dur, stream: true });
        }
        self.cur
            .and_then(|i| self.lib.get(i))
            .map(|t| Now { title: t.title.clone(), artist: t.artist.clone(), album: t.album.clone(), dur: t.dur, stream: false })
    }

    /// True while a stream is being resolved / connected / filled.
    fn buffering(&self) -> bool {
        self.ytrack.is_some() && self.ybuf
    }

    fn typing(&self) -> bool {
        matches!(self.modal, Some(Modal::Name { .. })) || (self.modal.is_none() && (self.page == Page::Search || self.page == Page::Stream) && self.np.x < 0.5)
    }

    // ───────────────────────── library / playback ─────────────────────────

    fn start_scan(&mut self) {
        let (tx, rx) = mpsc::channel();
        let folders = self.folders.clone();
        let prog = self.scan_progress.clone();
        prog.store(0, Ordering::Relaxed);
        std::thread::spawn(move || {
            let v = scan(folders, prog);
            let _ = tx.send(v);
        });
        self.scan_rx = Some(rx);
        self.scanning = true;
    }

    fn start_thumbs(&mut self) {
        let paths: Vec<PathBuf> = self.lib.iter().map(|t| t.path.clone()).collect();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for (idx, p) in paths.iter().enumerate() {
                if let Some((rgba, _)) = load_art(p, 96) {
                    if tx.send(Thumb { idx, rgba, size: 96 }).is_err() {
                        return;
                    }
                }
            }
        });
        self.thumb_rx = Some(rx);
    }

    pub fn save_all(&self) {
        if !self.demo {
            settings::save(&self.folders, self.volume, &self.set);
        }
    }

    /// Pushes the settings into the audio engine and the scanner switches.
    fn apply_settings(&mut self, rescan: bool) {
        self.fx.apply(&self.set);
        let eid = crate::discord::effective_id(&self.set.discord_id);
        let want = self.set.discord && !eid.is_empty();
        if want && self.rpc.is_none() {
            self.rpc = Some(crate::discord::Rpc::start());
        }
        if let Some(r) = &self.rpc {
            r.set_id(if want { &eid } else { "" });
            if !want {
                r.set(None);
            }
        }
        self.rpc_last = None;
        let before = LOSSLESS_ON.swap(self.set.lossless, Ordering::Relaxed);
        if rescan && before != self.set.lossless {
            self.start_scan();
        }
    }

    fn setting_changed(&mut self) {
        self.apply_settings(true);
        self.save_all();
    }

    fn fetch_account(&mut self) {
        let Some(auth) = self.auth.clone() else { return };
        self.pl_state = PlState::Loading;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(AcctMsg::Name(yt::account_name(&auth)));
            let _ = tx.send(AcctMsg::Playlists(yt::library_playlists(&auth)));
        });
        self.acct_rx = Some(rx);
    }

    fn sign_in(&mut self) {
        if self.signin_rx.is_some() {
            return;
        }
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.signin_cancel = cancel.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(crate::browser_login::run(cancel));
        });
        self.signin_rx = Some(rx);
        self.toast("Sign in with Google in the window that just opened");
    }

    fn sign_out(&mut self) {
        yt::sign_out();
        self.auth = None;
        self.account = None;
        self.playlists.clear();
        self.pl_thumbs.clear();
        self.pl_state = PlState::Idle;
        self.apl.clear();
        self.apl_rx = None;
        if self.page == Page::Account {
            self.go(Page::Home);
        }
        self.toast("Signed out. Your cookies were deleted from this computer.");
    }

    /// The online songs the page on screen lists: an account playlist's, or the search results.
    fn ylist(&self) -> &Vec<YtTrack> {
        if self.page == Page::Account { &self.apl } else { &self.yt }
    }

    /// Opens the page of an account playlist, empty until its songs arrive. The search page keeps its own results.
    fn show_account_playlist(&mut self, i: usize, title: &str) -> u32 {
        if self.page == Page::Account && self.apl_open != i {
            self.page = Page::Home; // so the page change below replays its entrance
        }
        self.apl_open = i;
        self.apl_title = title.to_string();
        self.apl.clear();
        self.apl_status = YStatus::Searching;
        self.apl_gen += 1;
        self.go(Page::Account);
        self.scroll = 0.0;
        self.scroll_t = 0.0;
        self.page_t = 0.0;
        self.apl_gen
    }

    fn open_playlist(&mut self, i: usize) {
        let Some(pl) = self.playlists.get(i).cloned() else { return };
        let Some(auth) = self.auth.clone() else { return };
        let g = self.show_account_playlist(i, &pl.title);
        let exe = self.ytdlp.clone();
        let (tx, rx) = mpsc::channel();
        let ttx = self.ythumb_tx.clone();
        std::thread::spawn(move || {
            let res = yt::playlist_tracks(&auth, &pl.id, exe.as_deref());
            if let Ok(v) = &res {
                let list: Arc<Vec<(String, String)>> = Arc::new(v.iter().take(120).map(|t| (t.id.clone(), t.art_url.clone())).collect());
                let next = Arc::new(AtomicUsize::new(0));
                for _ in 0..4 {
                    let (list, next, ttx) = (list.clone(), next.clone(), ttx.clone());
                    std::thread::spawn(move || loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some((id, url)) = list.get(i) else { break };
                        if let Some(rgba) = yt::fetch_thumb(url, 128) {
                            if ttx.send((g, id.clone(), rgba)).is_err() {
                                break;
                            }
                        }
                    });
                }
            }
            let _ = tx.send((g, res));
        });
        self.apl_rx = Some(rx);
    }

    fn remember_recent(&mut self, t: &YtTrack) {
        self.recent.retain(|r| r.id != t.id);
        self.recent.insert(0, t.clone());
        self.recent.truncate(12);
        if !self.demo {
            save_recent(&self.recent);
        }
    }

    // ───────────────────────── automix ─────────────────────────

    /// Crossfades into the next song shortly before the current one ends.
    fn automix_tick(&mut self) {
        if let Some(p) = &self.player {
            p.tick();
        }
        if let Some(rx) = &self.pre_rx {
            if let Ok((id, res)) = rx.try_recv() {
                self.pre_rx = None;
                if let Ok(r) = res {
                    self.pre = Some((id, r));
                }
            }
        }
        if !self.set.automix || self.player.is_none() || !self.playing || self.buffering() || self.repeat == Repeat::One {
            return;
        }
        let fade = self.set.fade;
        // the longer of the listed and the real length: a wrong length must never cut a song short
        let dur = self.dur().max(self.player.as_ref().map_or(0.0, |p| p.duration() as f32));
        if dur < fade * 2.0 + 4.0 {
            return;
        }
        let rem = dur - self.pos();
        if rem > fade + 14.0 {
            return;
        }
        if self.next_pick.is_none() {
            self.sync_order();
            self.next_pick = Some(self.peek(1, true));
        }
        let Some(Some(n)) = self.next_pick else { return };
        let yt_mode = self.ytrack.is_some();
        if yt_mode {
            // resolve the next stream early so the fade-in starts instantly
            if self.pre.is_none() && self.pre_rx.is_none() && !self.pre_tried {
                {
                    let exe = self.ytdlp.clone();
                    self.pre_tried = true;
                    let id = self.yqueue[n].id.clone();
                    let (tx, rx) = mpsc::channel();
                    std::thread::spawn(move || {
                        let r = yt::resolve(exe.as_deref(), &id);
                        let _ = tx.send((id, r));
                    });
                    self.pre_rx = Some(rx);
                }
            }
            if !matches!(&self.pre, Some((id, _)) if *id == self.yqueue[n].id) {
                return; // not ready: fall back to a normal track change
            }
        }
        if rem <= fade + 0.05 {
            self.xf_swap = true;
            self.goto(n);
        }
    }

    /// Queue ran out: ask YouTube Music for similar songs and keep going.
    fn start_radio(&mut self) {
        let Some(t) = self.ytrack.clone() else {
            self.stop_at_end();
            return;
        };
        if self.ytdlp.is_none() {
            self.stop_at_end();
            return;
        }
        let g = self.play_gen;
        let auth = self.auth.clone();
        let exe = self.ytdlp.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut r = yt::radio(&t.id, auth.as_ref());
            if matches!(&r, Ok(v) if v.len() < 2) || r.is_err() {
                r = yt::search(&format!("{} songs", t.artist), exe.as_deref());
            }
            let _ = tx.send((g, r));
        });
        self.radio_rx = Some(rx);
        self.ybuf = true;
        self.toast("Automix: finding similar songs…");
    }

    /// How long the song that is playing fades out under the next one, if at all: the full
    /// crossfade when the song ran out, a short one when the user moved on.
    fn fade_for_change(&mut self, ready: bool) -> Option<f32> {
        let auto = std::mem::take(&mut self.xf_swap);
        if !self.set.automix || !self.playing || !self.has_track() || self.buffering() || self.ended {
            return None; // nothing is sounding that could fade out
        }
        if auto {
            return ready.then_some(self.set.fade);
        }
        Some(self.set.fade.min(SKIP_FADE))
    }

    fn begin_track(&mut self) {
        self.cut_tries = 0;
        self.cut_last = -10.0;
        self.cut_rx = None;
        self.cut_retry = None;
        self.cut_stalled = false;
        self.fmt_info = (String::new(), false);
        self.next_pick = None;
        self.pre_tried = false;
        self.title_fade.snap(0.0);
        self.title_fade.set(1.0);
        self.lyric_active = 0.0;
        self.set_lyrics(Lyrics::default());
        self.art_small = None;
        self.art_gen += 1;
    }

    /// Plays a library song and goes on in the library's order.
    pub fn play_idx(&mut self, i: usize) {
        self.lq.clear();
        self.play_idx_q(i);
    }

    /// Plays a library song, keeping the playlist queue it belongs to (if any).
    fn play_idx_q(&mut self, i: usize) {
        if i >= self.lib.len() {
            return;
        }
        let xf = self.fade_for_change(true);
        self.begin_track();
        self.cur = Some(i);
        self.ytrack = None;
        self.ybuf = false;
        self.play_gen += 1; // drop any stream that is still resolving
        self.play_rx = None;
        let path = self.lib[i].path.clone();
        if let Some(p) = &self.player {
            if let Some(secs) = xf {
                p.crossfade_swap(secs);
            }
            p.load(&path);
        }
        self.playing = true;
        self.set_lyrics(lyrics::find_local(&path));
        let gen = self.art_gen;
        if self.lyrics.is_empty() {
            // no .lrc next to the file: look the song up online
            if let Some(t) = self.lib.get(i).filter(|t| !t.title.is_empty() && !t.artist.is_empty()) {
                let (title, artist, album, dur) = (t.title.clone(), t.artist.clone(), t.album.clone(), t.dur);
                let (ltx, lrx) = mpsc::channel();
                std::thread::spawn(move || {
                    let _ = ltx.send((gen, lyrics::fetch(&lyrics::Query { title, artist, album, dur, video_id: None })));
                });
                self.lyr_rx = Some(lrx);
            }
        }
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(ArtMsg { gen, big: load_art(&path, 720), small: None });
        });
        self.art_rx = Some(rx);
    }

    /// Plays `list[idx]` from YouTube Music and keeps `list` as the queue.
    fn play_yt(&mut self, list: Vec<YtTrack>, idx: usize) {
        if idx >= list.len() {
            return;
        }
        if self.ytdlp.is_none() {
            self.ytdlp = yt::find_ytdlp();
            if self.ytdlp.is_some() {
                self.helper = Helper::Ready;
            }
        }
        let exe = self.ytdlp.clone();
        let t = list[idx].clone();
        let pre = self.pre.take().filter(|(id, _)| *id == t.id).map(|(_, r)| r);
        self.pre_rx = None;
        let xf = self.fade_for_change(pre.is_some());
        self.yqueue = list;
        self.yq_idx = idx;
        self.remember_recent(&t);
        self.begin_track();
        self.cur = None;
        self.ytrack = Some(t.clone());
        self.ybuf = true;
        self.playing = true;
        self.play_gen += 1;
        let pg = self.play_gen;
        if let Some(p) = &self.player {
            if let Some(secs) = xf {
                p.crossfade_swap(secs);
            }
            p.begin_stream();
        }
        // have the link of the song that plays next ready
        self.sync_order();
        if let Some(nx) = self.peek(1, true).and_then(|n| self.yqueue.get(n)) {
            yt::prefetch(&nx.id);
        }
        if let Some(r) = pre {
            // already resolved while the previous song was playing
            if let Some(p) = &self.player {
                p.load_stream(r.url, r.headers);
            }
            self.play_rx = None;
        } else {
            let (tx, rx) = mpsc::channel();
            let id = t.id.clone();
            std::thread::spawn(move || {
                let _ = tx.send((pg, yt::resolve(exe.as_deref(), &id)));
            });
            self.play_rx = Some(rx);
        }
        // cover art + palette
        let gen = self.art_gen;
        let (atx, arx) = mpsc::channel();
        {
            let url = t.art_url.clone();
            std::thread::spawn(move || {
                let r = yt::fetch_art(&url, 720, 128);
                let _ = atx.send(match r {
                    Some((big, small, pal)) => ArtMsg { gen, big: Some((big, pal)), small: Some(small) },
                    None => ArtMsg { gen, big: None, small: None },
                });
            });
        }
        self.art_rx = Some(arx);
        // synced lyrics
        let (ltx, lrx) = mpsc::channel();
        {
            let (title, artist, album, dur, vid) = (t.title.clone(), t.artist.clone(), t.album.clone(), t.dur, t.id.clone());
            std::thread::spawn(move || {
                let _ = ltx.send((gen, lyrics::fetch(&lyrics::Query { title, artist, album, dur, video_id: Some(vid) })));
            });
        }
        self.lyr_rx = Some(lrx);
    }

    fn yt_search(&mut self, q: String) {
        self.yt_search_as(q, false);
    }

    /// `live`: the search was started by typing. The results on screen stay until the new ones arrive.
    fn yt_search_as(&mut self, q: String, live: bool) {
        let q = q.trim().to_string();
        if q.is_empty() {
            return;
        }
        self.ytype_t = None;
        self.ysearch_gen += 1;
        let g = self.ysearch_gen;
        self.ystatus = YStatus::Searching;
        self.ylast = q.clone();
        self.ylive = live;
        if !live {
            self.yt.clear();
            self.scroll = 0.0;
            self.scroll_t = 0.0;
            self.page_t = 0.0;
        }
        if self.yt_thumbs.len() > 600 {
            self.yt_thumbs.clear();
        }
        if self.ytdlp.is_none() {
            self.ytdlp = yt::find_ytdlp();
        }
        let exe = self.ytdlp.clone();
        let (tx, rx) = mpsc::channel();
        let ttx = self.ythumb_tx.clone();
        std::thread::spawn(move || {
            let res = yt::search(&q, exe.as_deref());
            if let Ok(v) = &res {
                let list: Arc<Vec<(String, String)>> = Arc::new(v.iter().map(|t| (t.id.clone(), t.art_url.clone())).collect());
                let next = Arc::new(AtomicUsize::new(0));
                for _ in 0..4 {
                    let (list, next, ttx) = (list.clone(), next.clone(), ttx.clone());
                    std::thread::spawn(move || loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some((id, url)) = list.get(i) else { break };
                        if let Some(rgba) = yt::fetch_thumb(url, 128) {
                            if ttx.send((g, id.clone(), rgba)).is_err() {
                                break;
                            }
                        }
                    });
                }
            }
            let _ = tx.send((g, res));
        });
        self.ysearch_rx = Some(rx);
    }

    fn install_helper(&mut self) {
        if self.helper == Helper::Installing {
            return;
        }
        self.helper = Helper::Installing;
        self.helper_prog.store(0, Ordering::Relaxed);
        let prog = self.helper_prog.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(yt::install_ytdlp(prog));
        });
        self.helper_rx = Some(rx);
    }

    // ───────────────────────── the queue ─────────────────────────
    // A "slot" is a place in the list that is playing: the online queue, a playlist's library
    // songs, or the whole library.

    fn in_lq(&self) -> Option<usize> {
        let c = self.cur?;
        self.lq.iter().position(|&i| i == c)
    }

    fn q_len(&self) -> usize {
        if self.ytrack.is_some() {
            self.yqueue.len()
        } else if self.in_lq().is_some() {
            self.lq.len()
        } else {
            self.lib.len()
        }
    }

    fn q_cur(&self) -> Option<usize> {
        if self.ytrack.is_some() {
            Some(self.yq_idx)
        } else {
            self.in_lq().or(self.cur)
        }
    }

    fn q_play(&mut self, slot: usize) {
        if self.ytrack.is_some() {
            let l = self.yqueue.clone();
            self.play_yt(l, slot);
        } else if self.in_lq().is_some() {
            if let Some(&i) = self.lq.get(slot) {
                self.play_idx_q(i);
            }
        } else {
            self.lq.clear();
            self.play_idx_q(slot);
        }
    }

    pub(crate) fn q_item(&self, slot: usize) -> Option<QItem> {
        if self.ytrack.is_some() {
            let t = self.yqueue.get(slot)?;
            return Some(QItem { title: t.title.clone(), artist: t.artist.clone(), slot, lib: None, yid: Some(t.id.clone()) });
        }
        let i = if self.in_lq().is_some() { *self.lq.get(slot)? } else { slot };
        let t = self.lib.get(i)?;
        Some(QItem { title: t.title.clone(), artist: t.artist.clone(), slot, lib: Some(i), yid: None })
    }

    /// Keeps the shuffled order matching the list that is playing. Cheap when nothing changed.
    fn sync_order(&mut self) {
        if !self.shuffle {
            self.order.clear();
            return;
        }
        let (len, Some(cur)) = (self.q_len(), self.q_cur()) else { return };
        let rng = &mut self.rng;
        crate::queue::sync(&mut self.order, &mut self.order_pos, len, cur, &mut || {
            *rng ^= *rng << 13;
            *rng ^= *rng >> 7;
            *rng ^= *rng << 17;
            (*rng >> 16) as u32
        });
    }

    fn shuffled(&self) -> Option<(&[usize], usize)> {
        self.shuffle.then_some((&self.order[..], self.order_pos))
    }

    /// The slot after (or before) the song that is playing, honouring shuffle and repeat.
    /// `auto` is true when the song simply ended (so repeat-off stops at the end of the list).
    fn peek(&self, dir: i32, auto: bool) -> Option<usize> {
        let cur = self.q_cur()?;
        crate::queue::step(self.shuffled(), self.q_len(), cur, dir, auto && self.repeat == Repeat::Off)
    }

    /// Plays the song in `slot` of the list that is playing, keeping the shuffled order.
    fn goto(&mut self, slot: usize) {
        self.sync_order();
        if let Some(p) = self.order.iter().position(|&s| s == slot) {
            self.order_pos = p;
        }
        self.q_play(slot);
    }

    fn advance(&mut self, dir: i32, auto: bool) {
        if auto && self.repeat == Repeat::One {
            if self.ytrack.is_some() {
                let (l, i) = (self.yqueue.clone(), self.yq_idx);
                self.play_yt(l, i);
            } else if let Some(i) = self.cur {
                self.play_idx_q(i);
            }
            return;
        }
        if !self.has_track() {
            if !self.lib.is_empty() {
                self.play_idx(0);
            }
            return;
        }
        self.sync_order();
        match self.peek(dir, auto) {
            Some(n) => self.goto(n),
            None if auto && self.ytrack.is_some() && self.set.autoplay_similar => self.start_radio(),
            None => self.stop_at_end(),
        }
    }

    /// An online song stopped arriving at `at` seconds, before its end: connect again and carry on
    /// from there. A song is never skipped because its connection broke; when reconnecting keeps
    /// failing it is paused, and pressing play tries again.
    fn stream_cut(&mut self, at: f32) {
        if self.ytrack.is_none() {
            return;
        }
        if at > self.cut_last + 5.0 {
            self.cut_tries = 0; // the song got further since the last break
        }
        self.cut_last = self.cut_last.max(at);
        self.reconnect_failed(None);
    }

    /// Counts a failed attempt and either schedules the next one or pauses the song.
    fn reconnect_failed(&mut self, why: Option<String>) {
        self.cut_tries += 1;
        if self.cut_tries > CUT_TRIES {
            self.cut_retry = None;
            self.cut_stalled = true;
            self.toast(match why {
                Some(e) => format!("The connection keeps dropping, so this song was paused ({e}). Press play to try again."),
                None => "The connection keeps dropping, so this song was paused. Press play to try again.".to_string(),
            });
            self.stop_at_end();
            return;
        }
        // the first try is immediate, later ones wait a little longer each time
        let wait = Duration::from_secs(2 * (self.cut_tries as u64 - 1));
        self.cut_retry = Some(Instant::now() + wait);
        if wait.is_zero() {
            self.reconnect();
        }
    }

    /// Asks for a fresh link of the song that is playing; `update` carries on from where it stopped.
    fn reconnect(&mut self) {
        self.cut_retry = None;
        let Some(t) = self.ytrack.clone() else { return };
        if self.demo || self.cut_rx.is_some() {
            return;
        }
        if self.ytdlp.is_none() {
            self.ytdlp = yt::find_ytdlp();
        }
        let (pg, exe) = (self.play_gen, self.ytdlp.clone());
        // fresh links that keep breaking at the same place will not get further: fetch the whole song instead
        let whole = self.cut_tries >= WHOLE_AFTER && exe.is_some();
        if whole && self.cut_tries == WHOLE_AFTER {
            self.toast("The connection keeps dropping. Downloading the rest of this song…");
        }
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            yt::forget_url(&t.id);
            let res = match (&exe, whole) {
                (Some(p), true) => yt::download(p, &t.id).or_else(|_| yt::resolve(exe.as_deref(), &t.id)),
                _ => yt::resolve(exe.as_deref(), &t.id),
            };
            let _ = tx.send((pg, res));
        });
        self.cut_rx = Some(rx);
    }

    fn stop_at_end(&mut self) {
        self.playing = false;
        self.ybuf = false;
        if let Some(p) = &self.player {
            p.set_paused(true);
        }
    }

    fn next(&mut self) {
        self.advance(1, false);
    }

    fn prev(&mut self) {
        if self.pos() > 3.0 {
            self.seek_to(0.0);
            return;
        }
        self.advance(-1, false);
    }

    fn toggle(&mut self) {
        if !self.has_track() {
            if !self.lib.is_empty() {
                self.play_idx(0);
            }
            return;
        }
        self.playing = !self.playing;
        if let Some(p) = &self.player {
            p.set_paused(!self.playing);
        }        if self.playing && self.cut_stalled {
            // the song was paused because its connection kept dropping: try again from there
            self.cut_stalled = false;
            self.cut_tries = 0;
            self.reconnect();
        }
    }

    fn seek_to(&mut self, s: f32) {
        if self.buffering() {
            return;
        }
        if let Some(p) = &self.player {
            p.seek(s as f64);
        }
        self.demo_pos = s;
    }

    fn pos(&self) -> f32 {
        match &self.player {
            Some(p) => p.position() as f32,
            None => self.demo_pos,
        }
    }

    fn dur(&self) -> f32 {
        let td = self.now().map_or(0.0, |n| n.dur);
        if td > 0.5 {
            return td;
        }
        self.player.as_ref().map_or(0.0, |p| p.duration() as f32)
    }

    fn add_folder(&mut self) {
        // the picker runs beside the window, not inside its event handling; the choice is collected in `update`
        if self.folder_rx.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            #[cfg(any(windows, target_os = "macos"))]
            let picked = rfd::FileDialog::new().set_title("Add a music folder").pick_folder();
            #[cfg(not(any(windows, target_os = "macos")))]
            let picked: Option<PathBuf> = None;
            let _ = tx.send(picked);
        });
        self.folder_rx = Some(rx);
    }

    pub fn add_path(&mut self, p: PathBuf) {
        if !self.folders.contains(&p) {
            self.folders.push(p);
            self.save_all();
        }
        self.start_scan();
    }

    /// The songs that will play after the current one, in the order they will play.
    pub(crate) fn up_next(&self, n: usize) -> Vec<QItem> {
        let Some(cur) = self.q_cur() else { return Vec::new() };
        crate::queue::upcoming(self.shuffled(), self.q_len(), cur).into_iter().take(n).filter_map(|s| self.q_item(s)).collect()
    }

    // ───────────────────────── update ─────────────────────────

    fn discord_tick(&mut self) {
        let Some(r) = &self.rpc else { return };
        if !self.set.discord {
            return;
        }
        let Some(n) = self.now() else {
            if self.rpc_last.take().is_some() {
                r.set(None);
            }
            return;
        };
        let pos = self.pos();
        let key = format!("{}|{}|{}", n.title, n.artist, self.ytrack.as_ref().map_or("", |t| t.id.as_str()));
        let playing = self.playing && !self.buffering();
        let changed = match &self.rpc_last {
            Some((k, p, p0, t0)) => *k != key || *p != playing || (pos - (p0 + if *p { t0.elapsed().as_secs_f32() } else { 0.0 })).abs() > 2.5,
            None => true,
        };
        if changed {
            let art_url = self.ytrack.as_ref().map_or(String::new(), |t| t.art_url.clone());
            r.set(Some(crate::discord::Activity { title: n.title, artist: n.artist, album: n.album, art_url, dur: n.dur.max(self.dur()), pos, playing }));
            self.rpc_last = Some((key, playing, pos, std::time::Instant::now()));
        }
    }

    pub fn update(&mut self, dt: f32) {
        self.warm_lyrics();
        self.home_tick();
        // pictures of lyric lines far from the one being sung are dropped; they are redrawn if needed
        if self.lyr_px.len() > 40 {
            let at = self.lyric_active.max(0.0) as usize;
            self.lyr_px.retain(|i, _| i.abs_diff(at) <= 16);
            self.lyr_glow.retain(|i, _| i.abs_diff(at) <= 16);
        }
        self.artbg.step(dt, self.playing);
        self.rpc_check += dt;
        if self.rpc_check > 1.0 {
            self.rpc_check = 0.0;
            self.discord_tick();
        }
        self.time += dt;
        self.step_intro(dt);
        self.page_t += dt;
        self.page_enter.step(dt);
        self.pill.step(dt);
        self.np.step(dt);
        self.play_sp.step(dt);
        self.art_sc.step(dt);
        self.title_fade.step(dt);
        self.eq.step(dt);
        self.toast_sp.step(dt);
        self.modal_sp.step(dt);
        self.search_tick(dt);
        let (hov, dn) = (self.hover, self.down);
        for (id, sp) in self.hv.iter_mut() {
            sp.set(if Some(*id) == hov { 1.0 } else { 0.0 });
            sp.step(dt);
        }
        for (id, sp) in self.pr.iter_mut() {
            sp.set(if Some(*id) == dn { 1.0 } else { 0.0 });
            sp.step(dt);
        }
        for sp in self.swv.values_mut() {
            sp.step(dt);
        }
        self.scroll = damp(self.scroll, self.scroll_t, 14.0, dt);
        for i in 0..3 {
            for c in 0..3 {
                self.pal[i][c] = damp(self.pal[i][c], self.pal_t[i][c], 2.2, dt);
            }
        }
        if let Some((_, t)) = self.toast.as_mut() {
            *t -= dt;
        }
        if matches!(self.toast, Some((_, t)) if t <= 0.0) {
            self.toast = None;
        }
        self.toast_sp.set(if self.toast.is_some() { 1.0 } else { 0.0 });

        // library scan
        let got = self.scan_rx.as_ref().and_then(|rx| rx.try_recv().ok());
        if let Some(v) = got {
            let cur_path = self.cur.and_then(|i| self.lib.get(i)).map(|t| t.path.clone());
            self.lib = v;
            self.thumbs = (0..self.lib.len()).map(|_| None).collect();
            self.cur = cur_path.and_then(|p| self.lib.iter().position(|t| t.path == p));
            self.lib_index = self.lib.iter().enumerate().map(|(i, t)| (t.path.clone(), i)).collect();
            self.lq.clear();
            self.scanning = false;
            self.scan_rx = None;
            self.results_dirty = true;
            self.start_thumbs();
        }
        for _ in 0..24 {
            let t = match self.thumb_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
                Some(t) => t,
                None => break,
            };
            if let Some(sz) = IntSize::from_wh(t.size, t.size) {
                if let Some(px) = Pixmap::from_vec(t.rgba, sz) {
                    if t.idx < self.thumbs.len() {
                        self.thumbs[t.idx] = Some(px);
                    }
                }
            }
        }

        // cover art for whatever is playing
        let art = self.art_rx.as_ref().and_then(|rx| rx.try_recv().ok());
        if let Some(m) = art {
            if m.gen == self.art_gen {
                match m.big {
                    Some((rgba, pal)) => {
                        let s = (rgba.len() as f32 / 4.0).sqrt() as u32;
                        self.art_big = IntSize::from_wh(s, s).and_then(|sz| Pixmap::from_vec(rgba, sz));
                        self.art_small = m.small.and_then(|d| {
                            let s = (d.len() as f32 / 4.0).sqrt() as u32;
                            IntSize::from_wh(s, s).and_then(|sz| Pixmap::from_vec(d, sz))
                        });
                        self.pal_t = pal;
                    }
                    None => {
                        self.art_big = None;
                        self.art_small = None;
                        let seed = self.now().map_or(1, |n| seed_of(&n.title));
                        self.pal_t = gen_art(seed, 8).1;
                    }
                }
            }
        }
        match self.folder_rx.as_ref().map(|rx| rx.try_recv()) {
            Some(Ok(picked)) => {
                self.folder_rx = None;
                if let Some(f) = picked {
                    self.add_path(f);
                }
            }
            Some(Err(mpsc::TryRecvError::Disconnected)) => self.folder_rx = None,
            _ => {}
        }
        let lyr = self.lyr_rx.as_ref().and_then(|rx| rx.try_recv().ok());
        if let Some((gen, l)) = lyr {
            if gen == self.art_gen {
                self.set_lyrics(l);
            }
        }
        let rom = self.rom_rx.as_ref().and_then(|rx| rx.try_recv().ok());
        if let Some((gen, lines)) = rom {
            self.rom_rx = None;
            if gen == self.rom_gen && lines.len() == self.lyr_src.lines.len() && self.lyr_rom.as_ref() != Some(&lines) {
                self.lyr_rom = Some(lines);
                self.show_lyrics();
            }
        }

        // streaming: search results, thumbnails, helper install, resolved URLs
        let sr = self.ysearch_rx.as_ref().and_then(|rx| rx.try_recv().ok());
        if let Some((g, res)) = sr {
            if g == self.ysearch_gen {
                self.ysearch_rx = None;
                match res {
                    Ok(v) if v.is_empty() => {
                        self.yt.clear();
                        self.ystatus = YStatus::Empty;
                    }
                    Ok(v) => {
                        for t in v.iter().take(8) {
                            yt::prefetch(&t.id);
                        }
                        if self.ylive {
                            self.scroll = 0.0;
                            self.scroll_t = 0.0;
                        }
                        self.yt = v;
                        self.ystatus = YStatus::Idle;
                        self.page_t = 0.0;
                    }
                    Err(e) => self.ystatus = YStatus::Error(e),
                }
            }
        }
        if let Some((g, res)) = self.apl_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            if g == self.apl_gen {
                self.apl_rx = None;
                match res {
                    Ok(v) if v.is_empty() => self.apl_status = YStatus::Empty,
                    Ok(v) => {
                        for t in v.iter().take(4) {
                            yt::prefetch(&t.id);
                        }
                        self.apl = v;
                        self.apl_status = YStatus::Idle;
                        if self.page == Page::Account {
                            self.page_t = 0.0;
                        }
                    }
                    Err(e) => self.apl_status = YStatus::Error(e),
                }
            }
        }
        for _ in 0..8 {
            let Ok((g, id, rgba)) = self.ythumb_rx.try_recv() else { break };
            if g != self.ysearch_gen && g != self.apl_gen {
                continue;
            }
            if let Some(sz) = IntSize::from_wh(128, 128) {
                if let Some(px) = Pixmap::from_vec(rgba, sz) {
                    self.yt_thumbs.insert(id, px);
                }
            }
        }
        let hr = self.helper_rx.as_ref().and_then(|rx| rx.try_recv().ok());
        if let Some(r) = hr {
            self.helper_rx = None;
            match r {
                Ok(p) => {
                    self.ytdlp = Some(p);
                    self.helper = Helper::Ready;
                    self.toast("Playback helper is ready.");
                }
                Err(e) => {
                    self.helper = Helper::Failed(e.clone());
                    self.toast(format!("Couldn't install the helper: {e}"));
                }
            }
        }
        let pr = self.play_rx.as_ref().and_then(|rx| rx.try_recv().ok());
        if let Some((g, res)) = pr {
            if g == self.play_gen {
                self.play_rx = None;
                match res {
                    Ok(r) => {
                        if let Some(p) = &self.player {
                            p.load_stream(r.url, r.headers);
                        }
                    }
                    Err(e) => {
                        self.toast(e);
                        self.ybuf = false;
                        self.stop_at_end();
                    }
                }
            }
        }
        let (perr, ploaded) = match &self.player {
            Some(p) => (p.take_error(), p.loaded()),
            None => (None, false),
        };
        if let Some(e) = perr {
            if self.cut_last >= 0.0 && self.ytrack.is_some() {
                // reconnecting a song that broke off failed: try again, never drop the song
                self.reconnect_failed(Some(e));
            } else {
                self.toast(format!("Couldn't open that stream ({e}). Updating the helper often fixes this."));
                self.ybuf = false;
                self.stop_at_end();
            }
        }
        if self.ybuf && ploaded {
            self.ybuf = false;
        }
        // an online song that broke off in the middle is reconnected, not skipped
        if let Some(at) = self.player.as_ref().and_then(|p| p.take_cut()) {
            self.stream_cut(at as f32);
        }
        if let Some((g, res)) = self.cut_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.cut_rx = None;
            if g == self.play_gen {
                match (res, &self.player) {
                    (Ok(r), Some(p)) => p.resume_stream(r.url, r.headers, p.position()),
                    (Err(e), _) => self.reconnect_failed(Some(e)),
                    _ => {}
                }
            }
        }
        if self.cut_retry.map_or(false, |t| Instant::now() >= t) {
            self.reconnect();
        }
        self.sync_order();

        // transport state
        let fin = self.player.as_ref().map_or(false, |p| p.take_finished());
        if self.player.is_some() {
            if let Some(p) = &self.player {
                if self.has_track() {
                    self.playing = !p.paused();
                }
            }
        } else if self.playing {
            self.demo_pos += dt;
        }
        if fin {
            self.ended = true;
            self.advance(1, true);
            self.ended = false;
        }
        self.automix_tick();
        let rr = self.radio_rx.as_ref().and_then(|rx| rx.try_recv().ok());
        if let Some((g, res)) = rr {
            self.radio_rx = None;
            if g == self.play_gen {
                match res {
                    Ok(v) => {
                        let have: Vec<String> = self.yqueue.iter().map(|t| t.id.clone()).collect();
                        let fresh: Vec<YtTrack> = v.into_iter().filter(|t| !have.contains(&t.id)).collect();
                        if fresh.is_empty() {
                            self.ybuf = false;
                            self.stop_at_end();
                        } else {
                            let start = self.yqueue.len();
                            let mut l = self.yqueue.clone();
                            l.extend(fresh);
                            self.play_yt(l, start);
                        }
                    }
                    Err(_) => {
                        self.ybuf = false;
                        self.stop_at_end();
                    }
                }
            }
        }
        let sr = self.signin_rx.as_ref().and_then(|rx| rx.try_recv().ok());
        if let Some(r) = sr {
            self.signin_rx = None;
            match r {
                Ok(()) => {
                    self.auth = yt::load_auth();
                    self.account = None;
                    self.playlists.clear();
                    self.toast("Signed in. Loading your playlists…");
                    self.fetch_account();
                }
                Err(e) if e == "cancelled" => {}
                Err(e) => self.toast(format!("Couldn't sign in: {e}")),
            }
        }
        let am = self.acct_rx.as_ref().and_then(|rx| rx.try_recv().ok());
        if let Some(m) = am {
            match m {
                AcctMsg::Name(n) => self.account = n,
                AcctMsg::Playlists(r) => {
                    self.acct_rx = None;
                    match r {
                        Ok(v) => {
                            self.pl_state = PlState::Idle;
                            let ttx = self.plthumb_tx.clone();
                            let items: Vec<(String, String)> = v.iter().filter(|p| !p.art_url.is_empty()).map(|p| (p.id.clone(), p.art_url.clone())).collect();
                            std::thread::spawn(move || {
                                for (id, url) in items {
                                    if let Some(rgba) = yt::fetch_thumb(&url, 128) {
                                        if ttx.send((id, rgba)).is_err() {
                                            return;
                                        }
                                    }
                                }
                            });
                            self.playlists = v;
                        }
                        Err(e) => self.pl_state = PlState::Error(e),
                    }
                }
            }
        }
        while let Ok((id, rgba)) = self.plthumb_rx.try_recv() {
            if let Some(sz) = IntSize::from_wh(128, 128) {
                if let Some(px) = Pixmap::from_vec(rgba, sz) {
                    self.pl_thumbs.insert(id, px);
                }
            }
        }
        if let Some(p) = &self.player {
            if p.loaded() && self.fmt_info.0.is_empty() {
                self.fmt_info = p.format();
            }
        }
        self.play_sp.set(if self.playing { 1.0 } else { 0.0 });
        self.art_sc.set(if self.playing { 1.0 } else { 0.0 });
        self.eq.set(if self.playing && !self.buffering() { 1.0 } else { 0.0 });

        if self.results_dirty {
            self.results_dirty = false;
            let q = self.query.to_lowercase();
            self.results = if q.is_empty() {
                Vec::new()
            } else {
                self.lib
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| {
                        t.title.to_lowercase().contains(&q)
                            || t.artist.to_lowercase().contains(&q)
                            || t.album.to_lowercase().contains(&q)
                    })
                    .map(|(i, _)| i)
                    .take(300)
                    .collect()
            };
        }
        if !self.lyrics.is_empty() {
            // the audio position moves in steps; run an even clock between them and follow it gently
            let real = self.pos();
            if self.playing {
                self.lyr_clock += dt;
            }
            let off = real - self.lyr_clock;
            if off.abs() > 0.35 || !self.playing {
                self.lyr_clock = real;
            } else {
                self.lyr_clock += off * (dt * 4.0).min(1.0);
            }
            let idx = if self.lyr_plain {
                let d = self.dur();
                if d > 1.0 { (real / d).clamp(0.0, 1.0) * (self.lyrics.len() - 1) as f32 } else { 0.0 }
            } else {
                let pos = real + 0.25;
                self.lyrics.partition_point(|(t, _)| *t <= pos) as f32 - 1.0
            };
            self.lyric_active = damp(self.lyric_active, idx.max(0.0), 6.5, dt);
        }
    }

    fn step_intro(&mut self, dt: f32) {
        let Some(i) = self.intro.as_mut() else { return };
        let covered = i.covers_app();
        i.t += dt;
        let (uncovering, done) = (covered && !i.covers_app(), i.t >= crate::intro::END);
        if uncovering {
            self.replay_entrance();
        }
        if done {
            self.intro = None;
        }
    }

    /// The page slides in as the intro lifts.
    fn replay_entrance(&mut self) {
        self.page_t = 0.0;
        self.page_enter.snap(0.0);
        self.page_enter.set(1.0);
    }

    /// A click or key press during the intro only skips it.
    fn skip_intro(&mut self) -> bool {
        match self.intro.as_mut() {
            Some(i) if i.covers_app() => {
                i.skip();
                self.replay_entrance();
                true
            }
            _ => false,
        }
    }

    pub fn start_intro_demo(&mut self) {
        self.intro = Some(crate::intro::Intro::new());
    }

    /// Faster frame pacing while something is actually animating.
    pub fn player_open(&self) -> bool {
        self.np.target > 0.5
    }

    pub fn busy(&self) -> bool {
        self.intro.is_some()
            || !self.np.settled()
            || !self.art_sc.settled()
            || !self.page_enter.settled()
            || self.page_t < 1.2
            || !self.pill.settled()
            || (self.scroll - self.scroll_t).abs() > 0.5
            || self.drag.is_some()
            || self.hv.values().any(|s| !s.settled())
            || self.pr.values().any(|s| !s.settled())
            || !self.play_sp.settled()
            || !self.title_fade.settled()
            || !self.toast_sp.settled()
            || self.swv.values().any(|s| !s.settled())
            || self.pl_state == PlState::Loading
            || self.signin_rx.is_some()
            || self.toast.is_some()
            || !self.modal_sp.settled()
            || self.ytype_t.is_some()
            || self.buffering()
            || self.ystatus == YStatus::Searching
            || self.helper == Helper::Installing
    }

    // ───────────────────────── input ─────────────────────────

    fn hit_at(&self, p: (f32, f32)) -> Option<u32> {
        for h in self.hits.iter().rev() {
            if p.0 >= h.x && p.0 <= h.x + h.w && p.1 >= h.y && p.1 <= h.y + h.h {
                return if h.id == ID_BLOCK { None } else { Some(h.id) };
            }
        }
        None
    }

    pub fn mouse_move(&mut self, x: f32, y: f32) {
        self.mouse = (x, y);
        if let Some(id) = self.drag {
            self.drag_to(id, x, y);
        } else {
            self.hover = self.hit_at(self.mouse);
            if let Some(h) = self.hover {
                if h >= ID_YROW && h < ID_YROW + 1000 {
                    if let Some(t) = self.ylist().get((h - ID_YROW) as usize) {
                        yt::prefetch(&t.id);
                    }
                }
            }
        }
    }

    fn drag_to(&mut self, id: u32, x: f32, y: f32) {
        if id == ID_SCROLL {
            if let Some(&(ty, range)) = self.vsliders.get(&id) {
                let f = ((y - ty) / range.max(1.0)).clamp(0.0, 1.0);
                self.scroll_t = f * self.scroll_max;
                self.scroll = self.scroll_t;
            }
            return;
        }
        if (ID_BAND..ID_BAND + BANDS as u32).contains(&id) {
            if let Some(&(sy, sh)) = self.vsliders.get(&id) {
                let f = ((y - sy) / sh).clamp(0.0, 1.0);
                let mut v = ((12.0 - 24.0 * f) * 2.0).round() / 2.0;
                if v.abs() < 0.6 {
                    v = 0.0;
                }
                self.set.eq[(id - ID_BAND) as usize] = v;
                self.set.eq_on = true;
                self.fx.apply(&self.set);
            }
            return;
        }
        if id == ID_PREAMP || id == ID_FADE || id == ID_GLOWAMT {
            if let Some(&(sx, sw)) = self.sliders.get(&id) {
                let f = ((x - sx) / sw).clamp(0.0, 1.0);
                if id == ID_PREAMP {
                    let mut v = ((-12.0 + 24.0 * f) * 2.0).round() / 2.0;
                    if v.abs() < 0.6 {
                        v = 0.0;
                    }
                    self.set.preamp = v;
                } else if id == ID_GLOWAMT {
                    self.set.glow_amount = (f * 40.0).round() / 20.0;
                } else {
                    self.set.fade = ((1.0 + 11.0 * f) * 2.0).round() / 2.0;
                }
                self.fx.apply(&self.set);
            }
            return;
        }
        if let Some(&(sx, sw)) = self.sliders.get(&id) {
            self.drag_frac = ((x - sx) / sw).clamp(0.0, 1.0);
            if id == ID_VOL || id == ID_NPVOL {
                self.volume = self.drag_frac;
                if let Some(p) = &self.player {
                    p.set_volume(self.volume);
                }
            }
        }
    }

    pub fn mouse_down(&mut self) {
        if self.skip_intro() {
            return;
        }
        self.hover = self.hit_at(self.mouse);
        self.down = self.hover;
        if let Some(id) = self.hover {
            if matches!(id, ID_SEEK | ID_NPSEEK | ID_VOL | ID_NPVOL | ID_PREAMP | ID_FADE | ID_GLOWAMT | ID_SCROLL) || (ID_BAND..ID_BAND + BANDS as u32).contains(&id) {
                self.drag = Some(id);
                self.drag_to(id, self.mouse.0, self.mouse.1);
            }
        }
    }

    pub fn mouse_up(&mut self) {
        let down = self.down.take();
        if let Some(id) = self.drag.take() {
            if id == ID_SEEK || id == ID_NPSEEK {
                let d = self.dur();
                self.seek_to(self.drag_frac * d);
            } else {
                self.save_all();
            }
            return;
        }
        self.hover = self.hit_at(self.mouse);
        if down.is_some() && down == self.hover {
            self.click(down.unwrap());
        }
    }

    fn go(&mut self, p: Page) {
        if self.page != p {
            self.page = p;
            self.page_t = 0.0;
            self.page_enter.snap(0.0);
            self.page_enter.set(1.0);
            self.scroll = 0.0;
            self.scroll_t = 0.0;
        }
    }

    fn click(&mut self, id: u32) {
        match id {
            1 => self.go(Page::Home),
            2 => self.go(Page::Stream),
            3 => self.go(Page::Library),
            ID_SETTINGS | ID_GO_SETTINGS => self.go(Page::Settings),
            ID_PLAY => self.toggle(),
            ID_NEXT => self.next(),
            ID_PREV => self.prev(),
            ID_EXPAND => self.np.set(1.0),
            ID_CLOSE => self.np.set(0.0),
            ID_ADD => self.add_folder(),
            ID_SHUF => {
                self.shuffle = !self.shuffle;
                self.sync_order();
            }
            ID_QUEUE => {
                if matches!(self.modal, Some(Modal::Queue)) {
                    self.modal = None;
                } else {
                    self.open_modal(Modal::Queue);
                }
            }
            ID_REP => {
                self.repeat = match self.repeat {
                    Repeat::Off => Repeat::All,
                    Repeat::All => Repeat::One,
                    Repeat::One => Repeat::Off,
                }
            }
            ID_OVERLAY => {
                self.set.media_overlay = !self.set.media_overlay;
                self.setting_changed();
            }
            ID_EQ_ON => {
                self.set.eq_on = !self.set.eq_on;
                self.setting_changed();
            }
            ID_AUTOMIX => {
                self.set.automix = !self.set.automix;
                self.setting_changed();
            }
            ID_SIMILAR => {
                self.set.autoplay_similar = !self.set.autoplay_similar;
                self.setting_changed();
            }
            ID_LOSSLESS => {
                self.set.lossless = !self.set.lossless;
                self.setting_changed();
            }
            ID_HQ => {
                self.set.hq_resample = !self.set.hq_resample;
                self.setting_changed();
            }
            ID_BADGES => {
                self.set.badges = !self.set.badges;
                self.setting_changed();
            }
            ID_DISCORD => {
                self.set.discord = !self.set.discord;
                if self.set.discord && crate::discord::effective_id(&self.set.discord_id).is_empty() {
                    self.toast("Paste your Discord Application ID below to finish setting this up.");
                }
                self.setting_changed();
            }
            ID_DISCORD_ID => {
                let t = crate::discord::clipboard_text().unwrap_or_default();
                let id: String = t.trim().chars().filter(|c| c.is_ascii_digit()).collect();
                if id.len() >= 15 && id.len() <= 21 {
                    self.set.discord_id = id;
                    self.set.discord = true;
                    self.toast("Discord Application ID saved.");
                    self.setting_changed();
                } else {
                    self.toast("Copy the Application ID from the Discord developer page first, then press the button.");
                }
            }
            ID_EQ_RESET => {
                self.set.eq = [0.0; BANDS];
                self.set.preamp = 0.0;
                self.setting_changed();
            }
            ID_LYRICS => {
                self.set.lyrics_show = !self.set.lyrics_show;
                self.save_all();
            }
            ID_ROMAN => {
                self.set.lyrics_roman = !self.set.lyrics_roman;
                self.save_all();
                self.show_lyrics();
            }
            ID_GLOW => {
                self.set.lyrics_glow = !self.set.lyrics_glow;
                self.setting_changed();
            }
            ID_INSTANT => {
                self.set.instant_search = !self.set.instant_search;
                if !self.set.instant_search {
                    self.sugg.clear();
                    self.ytype_t = None;
                }
                self.setting_changed();
            }
            ID_NEWPL => self.open_modal(Modal::Name { then: None }),
            ID_MODAL_CANCEL => self.modal = None,
            ID_MODAL_OK => self.modal_confirm(),
            ID_PICK_NEW => {
                if let Some(Modal::Pick { item }) = self.modal.clone() {
                    self.open_modal(Modal::Name { then: Some(item) });
                }
            }
            ID_ADDCUR => {
                let item = match (&self.ytrack, self.cur.and_then(|i| self.lib.get(i))) {
                    (Some(t), _) => Some(Item::Yt(t.clone())),
                    (None, Some(t)) => Some(Item::Local(t.path.clone())),
                    _ => None,
                };
                if let Some(item) = item {
                    self.open_modal(Modal::Pick { item });
                }
            }
            ID_PLPLAY => self.play_lpl_item(0),
            ID_PLDEL => {
                if self.lpl_open < self.lpl.len() {
                    let gone = self.lpl.remove(self.lpl_open);
                    self.save_playlists();
                    self.go(Page::Home);
                    self.toast(format!("Deleted the playlist “{}”.", gone.name));
                }
            }
            i if i >= ID_PLREM => {
                let n = (i - ID_PLREM) as usize;
                if let Some(p) = self.lpl.get_mut(self.lpl_open) {
                    if n < p.items.len() {
                        p.items.remove(n);
                        self.save_playlists();
                    }
                }
            }
            i if i >= ID_PLROW => self.play_lpl_item((i - ID_PLROW) as usize),
            i if i >= ID_ADD_Y => {
                if let Some(t) = self.ylist().get((i - ID_ADD_Y) as usize).cloned() {
                    self.open_modal(Modal::Pick { item: Item::Yt(t) });
                }
            }
            i if i >= ID_ADD_L => {
                if let Some(t) = self.lib.get((i - ID_ADD_L) as usize) {
                    let item = Item::Local(t.path.clone());
                    self.open_modal(Modal::Pick { item });
                }
            }
            i if (ID_PICK..ID_PICK + 200).contains(&i) => self.modal_pick((i - ID_PICK) as usize),
            i if (ID_LPL..ID_LPL + 200).contains(&i) => self.open_lpl((i - ID_LPL) as usize),
            i if (ID_SUGG..ID_SUGG + 16).contains(&i) => {
                if let Some(q) = self.sugg.get((i - ID_SUGG) as usize).cloned() {
                    self.yq = q.clone();
                    self.sugg.clear();
                    self.yt_search(q);
                }
            }
            ID_SIGNIN => self.sign_in(),
            ID_SIGNIN_CANCEL => self.signin_cancel.store(true, Ordering::Relaxed),
            ID_SIGNOUT => self.sign_out(),
            ID_REFRESH_PL => self.fetch_account(),
            i if (ID_PRESET..ID_PRESET + 16).contains(&i) => {
                if let Some((_, g)) = settings::PRESETS.get((i - ID_PRESET) as usize) {
                    self.set.eq = *g;
                    self.set.eq_on = true;
                    self.setting_changed();
                }
            }
            i if (ID_HOME..ID_HOME + 100).contains(&i) => self.home_click(i - ID_HOME),
            i if (ID_PLAYLIST..ID_PLAYLIST + 200).contains(&i) => self.open_playlist((i - ID_PLAYLIST) as usize),
            i if (ID_RECENT..ID_RECENT + 32).contains(&i) => {
                let l = self.recent.clone();
                self.play_yt(l, (i - ID_RECENT) as usize);
            }
            ID_HELPER => self.install_helper(),
            ID_OPEN_STREAM => self.go(Page::Stream),
            ID_GO_SEARCH if self.page == Page::Account => self.open_playlist(self.apl_open),
            ID_GO_SEARCH => {
                let q = self.yq.clone();
                self.yt_search(q);
            }
            ID_CLEAR => {
                if self.page == Page::Stream {
                    self.yq.clear();
                    self.sugg.clear();
                    self.ytype_t = None;
                } else {
                    self.query.clear();
                    self.results_dirty = true;
                }
            }
            ID_HERO_PLAY => {
                if self.has_track() {
                    self.toggle();
                } else if !self.lib.is_empty() {
                    self.play_idx(0);
                }
            }
            i if i >= ID_UPNEXT => {
                self.goto((i - ID_UPNEXT) as usize);
                self.modal_scroll = 0;
            }
            i if i >= ID_YROW => {
                let j = (i - ID_YROW) as usize;
                let l = self.ylist().clone();
                self.play_yt(l, j);
            }
            i if i >= ID_CARD => self.play_idx((i - ID_CARD) as usize),
            i if i >= ID_ROW => self.play_idx((i - ID_ROW) as usize),
            i if (ID_CHIP..ID_CHIP + 32).contains(&i) => {
                if let Some((label, q)) = CHIPS.get((i - ID_CHIP) as usize) {
                    self.yq = label.to_string();
                    self.yt_search(q.to_string());
                }
            }
            _ => {}
        }
    }

    pub fn wheel(&mut self, dy: f32) {
        if self.modal.is_some() {
            if dy < 0.0 {
                self.modal_scroll += 1;
            } else {
                self.modal_scroll = self.modal_scroll.saturating_sub(1);
            }
            return;
        }
        if self.np.x > 0.5 {
            return;
        }
        self.scroll_t = (self.scroll_t - dy).clamp(0.0, self.scroll_max.max(0.0));
    }

    fn type_buf(&mut self) -> &mut String {
        if self.modal.is_some() {
            &mut self.modal_text
        } else if self.page == Page::Stream {
            &mut self.yq
        } else {
            &mut self.query
        }
    }

    pub fn overlay_on(&self) -> bool {
        self.set.media_overlay
    }

    /// The current song, for the Windows media overlay.
    pub fn media_info(&self) -> Option<crate::media::Info> {
        let n = self.now()?;
        Some(crate::media::Info {
            title: n.title,
            artist: n.artist,
            album: n.album,
            art_url: self.ytrack.as_ref().map_or(String::new(), |t| t.art_url.clone()),
            secs: n.dur as u32,
            playing: self.playing,
        })
    }

    /// Keys that keep acting while held down (typing, seeking, volume).
    pub fn repeats(&self, ev: &KeyEvent) -> bool {
        match ev.key {
            Key::Backspace | Key::Left | Key::Right | Key::Up | Key::Down => true,
            _ => self.typing(),
        }
    }

    pub fn cancel_input(&mut self) {
        self.down = None;
        if self.drag.take().is_some() {
            self.save_all();
        }
    }

    pub fn media_key(&mut self, key: u32) {
        match key {
            crate::media::PLAY_PAUSE => self.toggle(),
            crate::media::NEXT => self.next(),
            crate::media::PREV => self.prev(),
            crate::media::STOP if self.playing => self.toggle(),
            crate::media::PLAY if !self.playing => self.toggle(),
            crate::media::PAUSE if self.playing => self.toggle(),
            _ => {}
        }
    }

    pub fn key(&mut self, ev: &KeyEvent) {
        // media keys still control playback while the intro runs
        let media = matches!(ev.key, Key::MediaPlayPause | Key::MediaNext | Key::MediaPrev);
        if !media && self.skip_intro() {
            return;
        }
        if self.modal.is_some() && !media {
            // the small window takes the keyboard while it is open
            match ev.key {
                Key::Escape => self.modal = None,
                Key::Enter => self.modal_confirm(),
                Key::Backspace => {
                    self.modal_text.pop();
                }
                Key::Space if self.typing() => self.modal_text.push(' '),
                _ if self.typing() => {
                    for c in ev.text.iter().flat_map(|t| t.chars()) {
                        if !c.is_control() && self.modal_text.chars().count() < 60 {
                            self.modal_text.push(c);
                        }
                    }
                }
                _ => {}
            }
            return;
        }
        let typing = self.typing();
        match ev.key {
            Key::Escape => {
                if self.np.target > 0.5 {
                    self.np.set(0.0);
                } else if typing && !self.type_buf().is_empty() {
                    self.type_buf().clear();
                    self.results_dirty = true;
                    self.typed();
                }
            }
            Key::Enter if typing && self.page == Page::Stream => {
                let q = self.yq.clone();
                self.yt_search(q);
            }
            Key::Backspace if typing => {
                self.type_buf().pop();
                self.results_dirty = true;
                self.typed();
            }
            Key::Space => {
                if typing {
                    self.type_buf().push(' ');
                    self.results_dirty = true;
                    self.typed();
                } else {
                    self.toggle();
                }
            }
            Key::Right if !typing => {
                let t = self.pos() + 5.0;
                self.seek_to(t.min(self.dur()));
            }
            Key::Left if !typing => {
                let t = self.pos() - 5.0;
                self.seek_to(t.max(0.0));
            }
            Key::Up | Key::Down => {
                let d = if ev.key == Key::Up { 0.05 } else { -0.05 };
                self.volume = (self.volume + d).clamp(0.0, 1.0);
                if let Some(p) = &self.player {
                    p.set_volume(self.volume);
                }
                self.save_all();
            }
            #[cfg(not(windows))]
            Key::MediaPlayPause => self.toggle(),
            #[cfg(not(windows))]
            Key::MediaNext => self.next(),
            #[cfg(not(windows))]
            Key::MediaPrev => self.prev(),
            _ => {
                if typing {
                    if let Some(t) = &ev.text {
                        for c in t.chars() {
                            if !c.is_control() {
                                self.type_buf().push(c);
                                self.results_dirty = true;
                            }
                        }
                        self.typed();
                    }
                }
            }
        }
    }

    // ───────────────────────── small drawing helpers ─────────────────────────

    fn hov(&mut self, id: u32) -> f32 {
        self.hv.entry(id).or_insert_with(|| Spring::tuned(0.0, 300.0, 28.0)).x.clamp(-0.05, 1.05)
    }
    fn prs(&mut self, id: u32) -> f32 {
        self.pr.entry(id).or_insert_with(|| Spring::tuned(0.0, 420.0, 30.0)).x.clamp(-0.05, 1.05)
    }
    fn hit(&mut self, id: u32, x: f32, y: f32, w: f32, h: f32) {
        self.hits.push(Hit { id, x, y, w, h });
    }
    fn txt(&mut self, s: &str, x: f32, y: f32, px: f32, bold: bool, rgb: [f32; 3], a: f32, mw: Option<f32>) -> f32 {
        self.cv.fonts.draw(&mut self.cv.frame, s, x, y, px, bold, rgb, a, mw)
    }
    fn txt_ls(&mut self, s: &str, x: f32, y: f32, px: f32, bold: bool, rgb: [f32; 3], a: f32, mw: Option<f32>, ls: f32) -> f32 {
        self.cv.fonts.draw_ls(&mut self.cv.frame, s, x, y, px, bold, rgb, a, mw, ls)
    }
    fn accent(&self) -> [f32; 3] {
        let c = self.pal[0];
        [lerp(c[0], 1.0, 0.22), lerp(c[1], 1.0, 0.22), lerp(c[2], 1.0, 0.22)]
    }
    fn set_lyrics(&mut self, l: Lyrics) {
        self.lyr_foreign = l.lines.iter().any(|(_, s)| crate::translit::needs(s));
        self.lyr_src = l;
        self.lyr_rom = None;
        self.rom_rx = None;
        self.rom_gen = self.rom_gen.wrapping_add(1);
        self.show_lyrics();
    }
    /// Puts the lyrics on screen: in English letters when that is switched on and they are in another script,
    /// otherwise as they arrived. The first time, the lines are worked out here at once and Google Translate
    /// is asked in the background; its answer replaces them when it comes.
    fn show_lyrics(&mut self) {
        let roman = self.set.lyrics_roman && self.lyr_foreign;
        if roman && self.lyr_rom.is_none() {
            let lines: Vec<String> = self.lyr_src.lines.iter().map(|(_, s)| s.clone()).collect();
            self.lyr_rom = Some(crate::translit::offline_all(&lines));
            if !self.demo {
                let gen = self.rom_gen;
                let (tx, rx) = mpsc::channel();
                std::thread::spawn(move || {
                    if let Some(r) = crate::translit::online(&lines) {
                        let _ = tx.send((gen, r));
                    }
                });
                self.rom_rx = Some(rx);
            }
        }
        let src = &self.lyr_src;
        match self.lyr_rom.as_ref().filter(|r| roman && r.len() == src.lines.len()) {
            Some(rom) => {
                self.lyrics = src.lines.iter().zip(rom).map(|((t, _), r)| (*t, r.clone())).collect();
                self.lyr_words = src
                    .lines
                    .iter()
                    .zip(rom)
                    .enumerate()
                    .map(|(i, ((_, old), new))| {
                        let w = src.words.get(i).map(|w| w.as_slice()).unwrap_or(&[]);
                        if old == new { w.to_vec() } else { lyrics::retime(old, w, new) }
                    })
                    .collect();
            }
            None => {
                self.lyrics = src.lines.clone();
                self.lyr_words = src.words.clone();
            }
        }
        self.lyr_plain = src.plain;
        self.lyr_cache = None;
        self.lyr_rows.clear();
        self.lyr_px.clear();
        self.lyr_glow.clear();
        self.lyr_clock = self.pos();
    }
    fn glass_params(&self, radius: f32) -> Glass {
        let k = self.k;
        let mut g = Glass::new(radius);
        g.bezel = 16.0 * k;
        g.refraction = 8.0 * k;
        g.blur = ((6.0 * k).round() as usize).max(2);
        g
    }
}

// ───────────── search while typing ─────────────
/// How long typing has to pause before the search runs by itself.
const TYPE_PAUSE: f32 = 0.28;

impl App {
    /// The text in the online search box changed.
    fn typed(&mut self) {
        if self.modal.is_some() || self.page != Page::Stream || !self.set.instant_search {
            return;
        }
        let q = self.yq.trim().to_string();
        if q.chars().count() < 2 {
            self.sugg.clear();
            self.sugg_rx = None;
            self.ytype_t = None;
            return;
        }
        self.ytype_t = Some(0.0);
        if self.demo {
            return;
        }
        // suggestions are asked for on every keystroke; an answer for older text is dropped when it arrives
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let v = yt::suggest(&q);
            let _ = tx.send((q, v));
        });
        self.sugg_rx = Some(rx);
    }

    fn search_tick(&mut self, dt: f32) {
        if let Some((q, v)) = self.sugg_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.sugg_rx = None;
            if q == self.yq.trim() && self.set.instant_search {
                // the text itself is not a suggestion
                self.sugg = v.into_iter().filter(|s| !s.eq_ignore_ascii_case(&q)).take(6).collect();
            }
        }
        if let Some(t) = self.ytype_t.as_mut() {
            *t += dt;
            if *t >= TYPE_PAUSE {
                self.ytype_t = None;
                let q = self.yq.trim().to_string();
                if q.chars().count() >= 2 && q != self.ylast && !self.demo {
                    self.yt_search_as(q, true);
                }
            }
        }
    }
}

// ───────────── playlists made in Lushbeat ─────────────
impl App {
    fn save_playlists(&self) {
        if !self.demo {
            playlists::save(&self.lpl);
        }
    }

    fn open_modal(&mut self, m: Modal) {
        self.modal = Some(m);
        self.modal_text.clear();
        self.modal_scroll = 0;
        self.modal_sp.snap(0.0);
        self.modal_sp.set(1.0);
    }

    /// Enter / "Create" in the name window.
    fn modal_confirm(&mut self) {
        let Some(Modal::Name { then }) = self.modal.clone() else { return };
        let name = playlists::clean_name(&self.modal_text);
        if name.is_empty() {
            self.toast("Type a name for the playlist first.");
            return;
        }
        if self.lpl.iter().any(|p| p.name.eq_ignore_ascii_case(&name)) {
            self.toast(format!("You already have a playlist called “{name}”."));
            return;
        }
        let mut p = Playlist { name: name.clone(), items: Vec::new() };
        let added = then.map_or(false, |item| p.add(item));
        self.lpl.push(p);
        self.save_playlists();
        self.modal = None;
        if added {
            self.toast(format!("Created “{name}” and added the song."));
        } else {
            self.toast(format!("Created the playlist “{name}”."));
            self.open_lpl(self.lpl.len() - 1);
        }
    }

    /// A playlist was chosen in the "Add to playlist" window.
    fn modal_pick(&mut self, i: usize) {
        let Some(Modal::Pick { item }) = self.modal.clone() else { return };
        let Some(p) = self.lpl.get_mut(i) else { return };
        let name = p.name.clone();
        let added = p.add(item);
        self.modal = None;
        if added {
            self.save_playlists();
            self.toast(format!("Added to “{name}”."));
        } else {
            self.toast(format!("That song is already in “{name}”."));
        }
    }

    fn open_lpl(&mut self, i: usize) {
        if i >= self.lpl.len() {
            return;
        }
        if self.page == Page::Playlist && self.lpl_open != i {
            self.page = Page::Home; // so the page change below replays its entrance
        }
        self.lpl_open = i;
        self.go(Page::Playlist);
        // covers of the online songs in it
        let want: Vec<(String, String)> = self.lpl[i]
            .items
            .iter()
            .filter_map(|it| match it {
                Item::Yt(t) if !t.art_url.is_empty() && !self.pl_thumbs.contains_key(&t.id) && !self.yt_thumbs.contains_key(&t.id) => Some((t.id.clone(), t.art_url.clone())),
                _ => None,
            })
            .collect();
        if !want.is_empty() && !self.demo {
            let ttx = self.plthumb_tx.clone();
            std::thread::spawn(move || {
                for (id, url) in want {
                    if let Some(rgba) = yt::fetch_thumb(&url, 128) {
                        if ttx.send((id, rgba)).is_err() {
                            return;
                        }
                    }
                }
            });
        }
    }

    /// Plays song `n` of the open playlist and queues the rest of it. Online songs continue with the
    /// playlist's online songs, library songs with its library songs.
    fn play_lpl_item(&mut self, n: usize) {
        let Some(p) = self.lpl.get(self.lpl_open) else { return };
        // "Play" starts at the first song that can be played
        let n = (n..p.items.len()).find(|&j| match &p.items[j] {
            Item::Local(path) => self.lib_index.contains_key(path),
            Item::Yt(_) => true,
        });
        let Some(n) = n else {
            self.toast("There is nothing to play in this playlist yet.");
            return;
        };
        match p.items[n].clone() {
            Item::Yt(t) => {
                let list: Vec<YtTrack> = p.items.iter().filter_map(|i| if let Item::Yt(t) = i { Some(t.clone()) } else { None }).collect();
                let idx = list.iter().position(|x| x.id == t.id).unwrap_or(0);
                self.play_yt(list, idx);
            }
            Item::Local(path) => {
                let queue: Vec<usize> = p.items.iter().filter_map(|i| if let Item::Local(q) = i { self.lib_index.get(q).copied() } else { None }).collect();
                if let Some(&i) = self.lib_index.get(&path) {
                    self.lq = queue;
                    self.play_idx_q(i);
                }
            }
        }
    }
}

// ───────────── demo / screenshot helpers ─────────────
impl App {
    pub fn play_idx_demo(&mut self, i: usize) {
        self.cur = Some(i);
        self.playing = true;
        self.demo_pos = 47.0;
        let (pix, pal) = gen_art(seed_of(&self.lib[i].title), 720);
        self.art_big = Some(pix);
        self.pal_t = pal;
        self.pal = pal;
        self.set_lyrics(lyrics::parse_lrc(
            "[00:00.00]Lyrics scroll and glow in time\n\
             [00:08.00]Each line eases into focus\n\
             [00:20.00]While the ones before it fade away\n\
             [00:33.00]Drop a .lrc file next to any song\n\
             [00:46.00]And it plays along with the music\n\
             [00:58.00]Smooth as glass, all the way down\n\
             [01:12.00]Never a hard cut, never a jump\n\
             [01:25.00]Just motion that follows the beat",
        ));
        self.lyr_clock = self.demo_pos;
        self.lyric_active = 4.0;
    }

    /// Hindi lyrics for the screenshot tool, to see them in their own script and in English letters.
    pub fn demo_hindi_lyrics(&mut self, roman: bool) {
        self.set.lyrics_roman = roman;
        self.set_lyrics(lyrics::parse_lrc(
            "[00:00.00]हम तेरे बिन अब रह नहीं सकते\n\
             [00:08.00]तेरे बिना क्या वजूद मेरा\n\
             [00:20.00]तुझसे जुदा अगर हो जाएँगे\n\
             [00:33.00]तो खुद से ही हो जाएँगे जुदा\n\
             [00:46.00]क्योंकि तुम ही हो\n\
             [00:58.00]अब तुम ही हो\n\
             [01:12.00]ज़िंदगी अब तुम ही हो\n\
             [01:25.00]चैन भी, मेरा दर्द भी",
        ));
        self.lyr_clock = self.demo_pos;
        self.lyric_active = 4.0;
    }

    pub fn set_page_demo(&mut self, p: Page) {
        self.go(p);
    }

    pub fn set_np_target_demo(&mut self, open: bool) {
        self.np.target = if open { 1.0 } else { 0.0 };
    }

    pub fn set_scroll_demo(&mut self, v: f32) {
        self.scroll = v;
        self.scroll_t = v;
        self.scroll_max = self.scroll_max.max(v);
    }

    pub fn open_np_demo(&mut self) {
        self.np.set(1.0);
    }

    /// Fake playlists for screenshots: `open` shows the first one, `modal` opens one of the small windows.
    /// Opens the queue window, with shuffle on or off.
    pub fn demo_queue(&mut self, shuffle: bool) {
        self.shuffle = shuffle;
        self.sync_order();
        self.open_modal(Modal::Queue);
    }

    /// An account playlist open on its own page, for the screenshot tool.
    pub fn demo_account_playlist(&mut self) {
        let songs: Vec<YtTrack> = self.yt.iter().rev().cloned().collect();
        self.show_account_playlist(0, "Liked songs");
        self.apl = songs;
        self.apl_status = YStatus::Idle;
    }

    pub fn demo_playlists(&mut self, open: bool, modal: &str) {
        let mut a = Playlist { name: "Road trip".into(), items: Vec::new() };
        for t in self.lib.iter().take(5) {
            a.add(Item::Local(t.path.clone()));
        }
        a.add(Item::Yt(YtTrack { id: "demo1".into(), title: "Heatwave Letters".into(), artist: "Mira Okafor".into(), album: "Low Tide Letters".into(), dur: 187.0, art_url: String::new() }));
        self.lpl = vec![a, Playlist { name: "Late night focus".into(), items: Vec::new() }, Playlist { name: "Gym".into(), items: Vec::new() }];
        if open {
            self.open_lpl(0);
        }
        match modal {
            "name" => {
                self.open_modal(Modal::Name { then: None });
                self.modal_text = "Sunday morning".into();
            }
            "pick" => {
                let item = Item::Local(self.lib[2].path.clone());
                self.open_modal(Modal::Pick { item });
            }
            _ => {}
        }
    }

    /// Fake search suggestions for screenshots.
    pub fn demo_suggestions(&mut self) {
        self.yq = "aurora".into();
        self.sugg = ["aurora vale night drive", "aurora runaway", "aurora vale live", "aurora borealis lofi", "aurora cure for me"].iter().map(|s| s.to_string()).collect();
    }

    pub fn set_helper_missing_demo(&mut self) {
        self.helper = Helper::Missing;
    }

    /// Fake signed-in account for screenshots.
    pub fn demo_account(&mut self) {
        self.auth = Some(yt::Auth { cookie_header: String::new(), sapisid: String::new() });
        self.account = Some("Arnav Singh".into());
        for (i, (t, sub)) in [("Liked songs", "Auto playlist"), ("Road trip", "Playlist • 42 songs"), ("Late night focus", "Playlist • 118 songs"), ("Gym 2026", "Playlist • 67 songs"), ("Bollywood classics", "Playlist • 90 songs"), ("Lo-fi study", "Playlist • 31 songs")].iter().enumerate() {
            let id = format!("VLdemo{i}");
            self.playlists.push(yt::Playlist { id: id.clone(), title: t.to_string(), sub: sub.to_string(), art_url: String::new() });
            self.pl_thumbs.insert(id, gen_art(seed_of(t) ^ 0x77, 128).0);
        }
        for (i, (t, ar)) in [("Neon Skyline", "Aurora Vale"), ("Heatwave Letters", "Mira Okafor"), ("Glass Garden", "Lumen Choir"), ("Signal Fire", "Sable Coast")].iter().enumerate() {
            let id = format!("rdemo{i}");
            self.recent.push(YtTrack { id: id.clone(), title: t.to_string(), artist: ar.to_string(), album: String::new(), dur: 200.0, art_url: String::new() });
            self.pl_thumbs.insert(id, gen_art(seed_of(t) ^ 0x51, 128).0);
        }
        self.fmt_info = ("FLAC · 24-bit / 96 kHz".into(), true);
        self.set.eq_on = true;
        self.set.eq = settings::PRESETS[4].1;
        self.set.automix = true;
    }

    /// Fills the YouTube Music page with believable fake results.
    pub fn demo_stream(&mut self, play: Option<usize>) {
        let items = [
            ("Neon Skyline", "Aurora Vale", "Night Drive", 201.0),
            ("Heatwave Letters", "Mira Okafor", "Low Tide Letters", 187.0),
            ("Cold Open", "The Velvet Engines", "Daylight Machines", 233.0),
            ("Paper Planes at Dusk", "Sable Coast", "Night Swim", 176.0),
            ("Glass Garden", "Lumen Choir", "Halo Season", 249.0),
            ("Rewind the Summer", "Kaito Rivera", "Ten Windows", 212.0),
            ("Low Light", "Nova Harbor", "Glass Hours", 194.0),
            ("Echoes in Amber", "Juniper & Moss", "Field Notes", 268.0),
            ("Velvet Hours", "Aurora Vale", "Night Drive", 205.0),
            ("Signal Fire", "Sable Coast", "Night Swim", 181.0),
        ];
        for (i, (t, ar, al, d)) in items.iter().enumerate() {
            let id = format!("demo{i}");
            self.yt.push(YtTrack { id: id.clone(), title: t.to_string(), artist: ar.to_string(), album: al.to_string(), dur: *d, art_url: String::new() });
            let (pix, _) = gen_art(seed_of(t) ^ 0x51, 128);
            self.yt_thumbs.insert(id, pix);
        }
        self.yq = "aurora vale".into();
        self.ylast = self.yq.clone();
        self.go(Page::Stream);
        if let Some(i) = play {
            let t = self.yt[i].clone();
            self.yqueue = self.yt.clone();
            self.yq_idx = i;
            self.ytrack = Some(t.clone());
            self.cur = None;
            self.playing = true;
            self.demo_pos = 71.0;
            let (pix, pal) = gen_art(seed_of(&t.title) ^ 0x51, 720);
            self.art_small = Some(gen_art(seed_of(&t.title) ^ 0x51, 128).0);
            self.art_big = Some(pix);
            self.pal_t = pal;
            self.pal = pal;
            self.set_lyrics(Lyrics::default());
        }
    }
}


// ───────────────────────── recently streamed (persisted) ─────────────────────────

fn recent_path() -> Option<PathBuf> {
    Some(settings::config_dir()?.join("recent.tsv"))
}

fn load_recent() -> Vec<YtTrack> {
    let Some(t) = recent_path().and_then(|p| std::fs::read_to_string(p).ok()) else { return Vec::new() };
    t.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            (f.len() >= 6).then(|| YtTrack { id: f[0].into(), title: f[1].into(), artist: f[2].into(), album: f[3].into(), dur: f[4].parse().unwrap_or(0.0), art_url: f[5].into() })
        })
        .take(12)
        .collect()
}

fn save_recent(v: &[YtTrack]) {
    if let Some(p) = recent_path() {
        let clean = |s: &str| s.replace(['\t', '\n', '\r'], " ");
        let o: String = v
            .iter()
            .map(|t| format!("{}\t{}\t{}\t{}\t{}\t{}\n", t.id, clean(&t.title), clean(&t.artist), clean(&t.album), t.dur, t.art_url))
            .collect();
        let _ = std::fs::write(p, o);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn type_text(app: &mut App, s: &str) {
        for c in s.chars() {
            app.key(&KeyEvent { key: if c == ' ' { Key::Space } else { Key::Other }, text: Some(c.to_string()) });
        }
    }

    #[test]
    fn a_new_playlist_is_made_by_typing_a_name_and_pressing_enter() {
        let mut app = App::demo(1280, 820, 1.0);
        app.click(ID_NEWPL);
        type_text(&mut app, "Road trip");
        app.key(&KeyEvent { key: Key::Enter, text: None });
        assert_eq!(app.lpl.len(), 1);
        assert_eq!(app.lpl[0].name, "Road trip");
        assert!(app.modal.is_none());
        assert!(app.page == Page::Playlist);
        // a second playlist with the same name is refused
        app.click(ID_NEWPL);
        type_text(&mut app, "road trip");
        app.key(&KeyEvent { key: Key::Enter, text: None });
        assert_eq!(app.lpl.len(), 1);
    }

    #[test]
    fn songs_are_added_with_the_plus_button_and_only_once() {
        let mut app = App::demo(1280, 820, 1.0);
        app.lpl.push(Playlist { name: "Gym".into(), items: Vec::new() });
        app.click(ID_ADD_L + 2);
        assert!(matches!(app.modal, Some(Modal::Pick { .. })));
        app.click(ID_PICK);
        assert_eq!(app.lpl[0].items, vec![Item::Local(app.lib[2].path.clone())]);
        app.click(ID_ADD_L + 2);
        app.click(ID_PICK);
        assert_eq!(app.lpl[0].items.len(), 1);
        // from the "Add to playlist" window a new playlist can be made, and the song lands in it
        app.click(ID_ADD_L + 5);
        app.click(ID_PICK_NEW);
        type_text(&mut app, "Chill");
        app.click(ID_MODAL_OK);
        assert_eq!(app.lpl[1].name, "Chill");
        assert_eq!(app.lpl[1].items, vec![Item::Local(app.lib[5].path.clone())]);
    }

    #[test]
    fn a_playlist_plays_its_own_songs_in_its_own_order() {
        let mut app = App::demo(1280, 820, 1.0);
        let items = [7usize, 1, 4].iter().map(|&i| Item::Local(app.lib[i].path.clone())).collect();
        app.lpl.push(Playlist { name: "Mix".into(), items });
        app.open_lpl(0);
        app.shuffle = false;
        app.click(ID_PLPLAY);
        assert_eq!(app.cur, Some(7));
        app.next();
        assert_eq!(app.cur, Some(1));
        app.next();
        assert_eq!(app.cur, Some(4));
        // removing a song takes it out of the playlist
        app.click(ID_PLREM + 1);
        assert_eq!(app.lpl[0].items.len(), 2);
        // picking a song from the library goes back to the library's order
        app.click(ID_ROW + 2);
        app.next();
        assert_eq!(app.cur, Some(3));
    }

    #[test]
    fn shuffle_plays_each_song_once_and_previous_goes_back() {
        let mut app = App::demo(1280, 820, 1.0);
        let n = app.lib.len();
        app.click(ID_ROW + 2);
        app.click(ID_SHUF);
        let mut played = vec![2];
        for _ in 1..n {
            let promised = app.up_next(1)[0].lib;
            app.next();
            assert_eq!(app.cur, promised, "the queue shows the song that really plays next");
            played.push(app.cur.unwrap());
        }
        let mut sorted = played.clone();
        sorted.sort();
        assert_eq!(sorted, (0..n).collect::<Vec<_>>(), "every song once: {played:?}");
        assert!(app.up_next(9).is_empty());
        app.prev();
        assert_eq!(app.cur, Some(played[n - 2]));
        // switching shuffle off carries on in the library's order
        app.click(ID_SHUF);
        let c = app.cur.unwrap();
        app.next();
        assert_eq!(app.cur, Some((c + 1) % n));
    }

    #[test]
    fn the_queue_button_lists_what_is_next_and_a_click_jumps_there() {
        let mut app = App::demo(1280, 820, 1.0);
        app.click(ID_ROW + 1);
        app.click(ID_QUEUE);
        assert!(matches!(app.modal, Some(Modal::Queue)));
        let next: Vec<Option<usize>> = app.up_next(3).iter().map(|q| q.lib).collect();
        assert_eq!(next, vec![Some(2), Some(3), Some(4)]);
        app.click(ID_UPNEXT + 4);
        assert_eq!(app.cur, Some(4));
        assert_eq!(app.up_next(1)[0].lib, Some(5));
        // inside a playlist the queue is the playlist
        let items = [7usize, 1, 4].iter().map(|&i| Item::Local(app.lib[i].path.clone())).collect();
        app.lpl.push(Playlist { name: "Mix".into(), items });
        app.open_lpl(0);
        app.click(ID_PLPLAY);
        assert_eq!(app.up_next(9).iter().map(|q| q.lib).collect::<Vec<_>>(), vec![Some(1), Some(4)]);
        app.click(ID_UPNEXT + 2);
        assert_eq!(app.cur, Some(4));
    }

    #[test]
    fn an_online_song_that_breaks_off_is_reconnected_not_skipped() {
        let mut app = App::demo(1280, 820, 1.0);
        app.demo_stream(Some(1));
        let id = app.ytrack.clone().unwrap().id;
        app.stream_cut(50.0);
        assert_eq!(app.ytrack.as_ref().unwrap().id, id, "same song after the connection dropped");
        app.stream_cut(120.0);
        assert_eq!(app.ytrack.as_ref().unwrap().id, id);
        // a fresh connection that gets no further is tried again; the song is never skipped
        for _ in 0..CUT_TRIES + 3 {
            app.stream_cut(120.4);
            assert_eq!(app.ytrack.as_ref().unwrap().id, id, "a song must not skip by itself");
        }
        assert!(app.cut_stalled && !app.playing, "after too many tries the song is paused, not skipped");
        // once it gets further again the count starts over
        app.cut_stalled = false;
        app.stream_cut(180.0);
        assert_eq!(app.cut_tries, 1);
    }

    /// A short test tone as a WAV file.
    fn tone(path: &std::path::Path, secs: u32, hz: f32) {
        let rate = 8000u32;
        let n = rate * secs;
        let mut b = Vec::with_capacity(44 + n as usize * 2);
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + n * 2).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&rate.to_le_bytes());
        b.extend_from_slice(&(rate * 2).to_le_bytes());
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&(n * 2).to_le_bytes());
        for i in 0..n {
            let v = (i as f32 * hz * std::f32::consts::TAU / rate as f32).sin() * 12000.0;
            b.extend_from_slice(&(v as i16).to_le_bytes());
        }
        std::fs::write(path, b).unwrap();
    }

    #[test]
    fn crossfade_runs_between_every_pair_of_songs_and_never_cuts_one_short() {
        let dir = std::env::temp_dir().join(format!("lushbeat-xf-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::demo(1280, 820, 1.0);
        app.lib.clear();
        for i in 0..4 {
            let path = dir.join(format!("{i}.wav"));
            tone(&path, 10, 220.0 * (i + 1) as f32);
            app.lib.push(Track { path, title: String::new(), artist: String::new(), album: String::new(), dur: 10.0 });
        }
        app.thumbs = (0..4).map(|_| None).collect();
        app.set.automix = true;
        app.set.fade = 1.0;
        app.repeat = Repeat::Off;
        app.shuffle = false;
        app.player = Some(Player::new(1.0, app.fx.clone()));
        app.click(ID_ROW);
        assert!(!app.player.as_ref().unwrap().fading(), "the first song just starts");

        // run the sound card by hand: 1/60 s of audio per step
        let mut changes: Vec<(usize, f32, bool, f32)> = Vec::new(); // new song, where the old one was, fading, loudness
        let (mut skipped, mut last_pos) = (false, 0.0f32);
        for _ in 0..40_000 {
            if !app.playing {
                break;
            }
            let p = app.player.as_ref().unwrap();
            if !p.loaded() {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            let out = p.pump(800);
            let before = app.cur;
            if app.cur == Some(0) && !skipped && app.pos() > 2.0 {
                // pressing Next in the middle of a song fades over too
                skipped = true;
                app.next();
            } else {
                app.update(1.0 / 60.0);
            }
            if app.cur != before {
                let loud = out.iter().fold(0.0f32, |m, v| m.max(v.abs()));
                changes.push((app.cur.unwrap(), last_pos, app.player.as_ref().unwrap().fading(), loud));
            }
            last_pos = app.pos();
            std::thread::sleep(std::time::Duration::from_micros(300));
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(changes.iter().map(|c| c.0).collect::<Vec<_>>(), vec![1, 2, 3], "{changes:?}");
        assert!(changes.iter().all(|c| c.2), "every change fades: {changes:?}");
        assert!(changes[0].1 < 3.0, "the skip happened where Next was pressed: {changes:?}");
        for c in &changes[1..] {
            // the next song comes in one fade length (1 s) before the end, while the old one still sounds
            assert!(c.1 > 8.7 && c.1 < 9.3, "song changed at {:.2}s of 10s: {changes:?}", c.1);
            assert!(c.3 > 0.05, "the old song is still playing when the next one starts: {changes:?}");
        }
        assert!(!app.playing && app.cur == Some(3), "the list stops after its last song");
    }

    #[test]
    fn an_account_playlist_has_its_own_page_apart_from_search() {
        let mut app = App::demo(1280, 820, 1.0);
        app.demo_stream(None);
        let found = app.yt.len();
        assert!(found > 0);
        app.show_account_playlist(0, "Liked songs");
        app.apl = vec![YtTrack { id: "p1".into(), title: "Only in the playlist".into(), artist: "A".into(), album: String::new(), dur: 100.0, art_url: String::new() }];
        app.apl_status = YStatus::Idle;
        assert!(app.page == Page::Account, "a playlist opens on its own page, not on Search");
        assert_eq!(app.ylist()[0].id, "p1");
        assert_eq!(app.yt.len(), found, "opening a playlist leaves the search results alone");
        app.click(2); // Search in the sidebar
        assert!(app.page == Page::Stream);
        assert!(app.ylist().iter().all(|t| t.id != "p1"), "Search does not show the playlist's songs");
        assert_eq!(app.apl.len(), 1, "and the playlist keeps its songs");
    }

    #[test]
    fn lyrics_are_hidden_until_switched_on() {
        let mut app = App::demo(1280, 820, 1.0);
        app.set.lyrics_show = false;
        app.click(ID_LYRICS);
        assert!(app.set.lyrics_show);
        app.click(ID_LYRICS);
        assert!(!app.set.lyrics_show);
        assert!(!Settings::default().lyrics_show, "lyrics start hidden");
    }

    #[test]
    fn the_player_is_in_the_middle_until_the_lyrics_are_switched_on() {
        let mut app = App::demo(1280, 820, 1.0);
        app.play_idx_demo(3);
        app.demo_hindi_lyrics(false);
        app.set.lyrics_show = false;
        app.open_np_demo();
        let settle = |app: &mut App| {
            for _ in 0..180 {
                app.update(1.0 / 60.0);
                app.render();
            }
        };
        let play_x = |app: &App| app.hits.iter().rev().find(|h| h.id == ID_PLAY).map(|h| h.x + h.w * 0.5).expect("play button");
        settle(&mut app);
        assert!((play_x(&app) - 640.0).abs() < 12.0, "lyrics off: the player is centred, play at {}", play_x(&app));
        app.set.lyrics_show = true;
        settle(&mut app);
        assert!(play_x(&app) < 400.0, "lyrics on: the player is on the left, play at {}", play_x(&app));
        app.set.lyrics_show = false;
        settle(&mut app);
        assert!((play_x(&app) - 640.0).abs() < 12.0, "lyrics off again: back in the middle, play at {}", play_x(&app));
    }

    #[test]
    fn the_extras_sit_in_one_row_under_the_volume_and_open_under_the_mouse() {
        let mut app = App::demo(1280, 820, 1.0);
        app.play_idx_demo(3);
        app.demo_hindi_lyrics(false);
        app.set.lyrics_show = false;
        app.open_np_demo();
        let settle = |app: &mut App| {
            for _ in 0..120 {
                app.update(1.0 / 60.0);
                app.render();
            }
        };
        settle(&mut app);
        let rect = |app: &App, id: u32| app.hits.iter().rev().find(|h| h.id == id).map(|h| (h.x, h.y, h.w, h.h));
        let vol = app.sliders[&ID_NPVOL];
        let (q, p, l) = (rect(&app, ID_QUEUE).unwrap(), rect(&app, ID_ADDCUR).unwrap(), rect(&app, ID_LYRICS).unwrap());
        assert!(q.0 < p.0 && p.0 < l.0, "queue, playlist, lyrics from left to right");
        assert!((q.1 - p.1).abs() < 0.5 && (p.1 - l.1).abs() < 0.5, "all on one line");
        let row_mid = (q.0 + l.0 + l.2) * 0.5;
        assert!((row_mid - (vol.0 + vol.1 * 0.5)).abs() < 2.0, "centred under the volume slider");
        // English letters only joins the row once the lyrics are on
        assert!(rect(&app, ID_ROMAN).is_none());
        app.click(ID_LYRICS);
        settle(&mut app);
        let r = rect(&app, ID_ROMAN).expect("English letters appears with the lyrics");
        // closed it is as wide as the others; under the mouse it opens to show its name
        let closed = r.2;
        assert!((closed - rect(&app, ID_QUEUE).unwrap().2).abs() < 0.5);
        app.mouse_move(r.0 + r.2 * 0.5, r.1 + r.3 * 0.5);
        settle(&mut app);
        let open = rect(&app, ID_ROMAN).unwrap();
        assert!(open.2 > closed + 80.0, "opens into a pill with its name");
        assert_eq!(app.hover, Some(ID_ROMAN), "and stays under the mouse while it does");
    }

    #[test]
    fn typing_in_search_schedules_a_search_and_clearing_cancels_it() {
        let mut app = App::demo(1280, 820, 1.0);
        app.go(Page::Stream);
        type_text(&mut app, "ar");
        assert!(app.ytype_t.is_some());
        app.key(&KeyEvent { key: Key::Backspace, text: None });
        assert!(app.ytype_t.is_none());
        // with the setting off, typing waits for Enter
        app.set.instant_search = false;
        type_text(&mut app, "rijit");
        assert!(app.ytype_t.is_none());
    }
}
