// SPDX-License-Identifier: GPL-2.0-or-later
//! The Home / overlay application: state, hostd events, input, and the frame (SPEC §8.3).
//!
//! Screens are drawn in [`crate::screens`], layers above them (modals, host dialogs, consent
//! prompts, popups, the viewer, toasts) in [`crate::layers`]. Everything here is plain state
//! plus `on_*` handlers so the logic runs headless in tests ([`App::frame`] takes an
//! `egui::Context` and needs no window).

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Instant;

use bathys_proto::api::{
    ActionApproval, ConsentRequest, DialogKind, DialogOpenPush, HardwareStateResult, Health, HelloResult, LogEntry,
    MaybeConsent, ModalOpenPush, PluginEntry, Push, RemoteDevice, RemotePairStart, StoreCatalogResult,
    SurfaceOpenResult, SurfaceTreePush, ToastPush, UpdateInfo,
};
use bathys_proto::doctor::DoctorStatus;
use bathys_proto::manifest::{Manifest, PluginId, Surface, SurfaceKind};
use bathys_proto::rpc::RpcError;
use bathys_proto::store::CatalogEntry;
use bathys_proto::ui::{error_card, Node};
use eframe::egui;
use serde_json::{json, Map, Value};

use crate::args::{Args, Mode};
use crate::client::{Client, NetEvent};
use crate::focus::{layer, FocusEngine, FocusKey};
use crate::input::{Action, Button, ButtonEvent, InputState};
use crate::media::Media;
use crate::tree::{DeliveredSettings, LocalState, SelectTarget, TreeAction, ViewerItem};
use crate::widgets::Editing;
use crate::window::OverlayWindow;

/// How long consent prompts and confirms ignore input after they appear (§4).
pub const INPUT_DELAY: f64 = 1.0;
/// The approval password's length limit: the field's buffer never grows (no stale copies) and
/// is zeroed when the prompt goes. The `dialog.answer` request sent to hostd is not.
pub const MAX_PASSWORD: usize = 256;
/// How long the host's own toasts stay (plugin toasts stay for their `durationMs`).
pub const TOAST_SECS: f64 = 5.0;

/// Static configuration.
#[derive(Debug, Clone)]
pub struct Config {
    /// Arguments.
    pub args: Args,
    /// Resolved Bathysphere paths (for installed manifests).
    pub paths: bathys_proto::Paths,
    /// The user's home (Steam data for Home's appid and the game picker).
    pub home_dir: Option<PathBuf>,
    /// Home's own shortcut appid.
    pub home_appid: Option<u32>,
}

/// Top-level sections in the navigation rail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Section {
    /// Installed plugins.
    Plugins,
    /// The catalog.
    Store,
    /// Updates.
    Updates,
    /// Host settings.
    Settings,
    /// Hardware (Phase H).
    Hardware,
    /// Health.
    Health,
    /// Tester screens (`--tester`).
    Tester,
}

impl Section {
    /// Label.
    pub fn label(self) -> &'static str {
        match self {
            Section::Plugins => "Plugins",
            Section::Store => "Store",
            Section::Updates => "Updates",
            Section::Settings => "Settings",
            Section::Hardware => "Hardware",
            Section::Health => "Health",
            Section::Tester => "Tester",
        }
    }

    /// Glyph.
    pub fn icon(self) -> &'static str {
        match self {
            Section::Plugins => "home",
            Section::Store => "download",
            Section::Updates => "refresh",
            Section::Settings => "settings",
            Section::Hardware => "cpu",
            Section::Health => "info",
            Section::Tester => "check",
        }
    }
}

/// What the main area shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Screen {
    /// A section's root screen.
    Section(Section),
    /// A plugin's page.
    Plugin(PluginId),
    /// A catalog entry.
    StoreEntry(PluginId),
    /// The tester's Key test screen (§10.1 key-echo checks).
    KeyTest,
    /// A plugin's route page (§8.3): full screen under the host bar.
    Route(PluginId, String),
}

/// Tabs of a plugin page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PluginTab {
    /// Panels.
    Panels,
    /// Game-page sections.
    Game,
    /// Quick Access tabs.
    QuickAccess,
    /// Route pages.
    Pages,
    /// Commands.
    Commands,
    /// Settings form.
    Settings,
    /// Run-this-yourself cards.
    Instructions,
    /// Permissions, status, logs, enable/uninstall.
    About,
}

impl PluginTab {
    /// Label.
    pub fn label(self) -> &'static str {
        match self {
            PluginTab::Panels => "Panels",
            PluginTab::Game => "This game",
            PluginTab::QuickAccess => "Quick Access",
            PluginTab::Pages => "Pages",
            PluginTab::Commands => "Commands",
            PluginTab::Settings => "Settings",
            PluginTab::Instructions => "Run this yourself",
            PluginTab::About => "About",
        }
    }
}

/// One surface instance this window has open (or is opening).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SurfaceId {
    /// Plugin.
    pub plugin: PluginId,
    /// Kind.
    pub surface: SurfaceKind,
    /// Contribution id.
    pub id: String,
    /// The game of a game-page section.
    pub appid: Option<u32>,
}

impl SurfaceId {
    /// The focus scope of this instance.
    pub fn scope(&self) -> String {
        format!(
            "{}/{}/{}/{}",
            self.plugin,
            self.surface,
            self.id,
            self.appid.map(|a| a.to_string()).unwrap_or_default()
        )
    }
}

/// State of an open surface instance.
#[derive(Debug, Default)]
pub struct SurfaceInst {
    /// hostd's instance id (`None` while `surface.open` is in flight).
    pub inst: Option<u64>,
    /// The current delivered tree (already validated; an error card if it was not valid).
    pub tree: Option<Node>,
    /// The tree's expanded `setting` nodes.
    pub settings: DeliveredSettings,
    /// Why it could not open.
    pub error: Option<String>,
    /// Renderer state.
    pub local: LocalState,
    /// Drawn this frame.
    pub seen: bool,
}

/// A plugin modal (`modal.open`).
#[derive(Debug)]
pub struct ModalState {
    /// Plugin.
    pub plugin: PluginId,
    /// Name.
    pub plugin_name: String,
    /// `m:<n>`.
    pub modal_id: String,
    /// Tree.
    pub tree: Node,
    /// The tree's expanded `setting` nodes.
    pub settings: DeliveredSettings,
    /// Renderer state.
    pub local: LocalState,
}

/// A host dialog pushed by hostd (`dialog.open`).
#[derive(Debug, Clone)]
pub struct DialogState {
    /// The push.
    pub d: DialogOpenPush,
    /// When it appeared.
    pub opened: f64,
}

/// A root-action approval prompt (`dialog.open` kind `action`, Home only, §12).
pub struct ActionPrompt {
    /// The push.
    pub d: DialogOpenPush,
    /// When it came to the front (input is ignored for 1 s).
    pub opened: f64,
    /// Typed on Home's own keyboard only; zeroed when the prompt is dropped.
    pub password: zeroize::Zeroizing<String>,
    /// "Also allow it for everyone else on this device".
    pub everyone: bool,
    /// The keyboard's shift.
    pub shift: bool,
}

/// A pending consent prompt.
#[derive(Debug, Clone)]
pub struct ConsentState {
    /// The request.
    pub req: ConsentRequest,
    /// When it appeared (input is ignored for 1 s).
    pub opened: f64,
    /// "Keep this plugin's data".
    pub keep_data: bool,
    /// An answer was sent.
    pub answered: bool,
}

/// Popups (layer POPUP).
#[derive(Debug, Clone)]
pub enum Popup {
    /// A select's options.
    Select {
        /// The surface (None for host settings forms).
        from: Option<SurfaceRef>,
        /// Return focus here.
        key: FocusKey,
        /// Title.
        label: String,
        /// Options.
        options: Vec<bathys_proto::manifest::SelectOption>,
        /// Current.
        value: String,
        /// Target.
        target: SelectTarget,
    },
    /// A rich-text stop's links.
    Links {
        /// The surface.
        from: SurfaceRef,
        /// (text, href).
        links: Vec<(String, String)>,
    },
    /// Choose a game for game-page sections.
    Games,
    /// Choose the plugin that gets a hardware lease.
    LeaseTarget {
        /// The knob.
        knob: bathys_proto::hardware::Knob,
        /// Candidate plugins (id, name).
        plugins: Vec<(PluginId, String)>,
    },
}

/// The surface a tree action came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurfaceRef {
    /// Plugin.
    pub plugin: PluginId,
    /// Surface (modal: `id` is the modal id and `inst` is absent).
    pub surface: Surface,
    /// Contribution or modal id.
    pub id: String,
    /// Instance.
    pub inst: Option<u64>,
    /// Instance key in `surfaces` (not for modals).
    pub sid: Option<SurfaceId>,
}

/// The fullscreen viewer.
#[derive(Debug, Clone)]
pub struct Viewer {
    /// Images.
    pub items: Vec<ViewerItem>,
    /// Shown.
    pub index: usize,
    /// The gallery (surface, local key, onIndexChange).
    pub gallery: Option<(SurfaceRef, String, Option<bathys_proto::ui::HandlerId>)>,
}

/// A dialog the host itself opens (no hostd round trip).
#[derive(Debug, Clone)]
pub struct LocalDialog {
    /// Title.
    pub title: String,
    /// Body.
    pub body: String,
    /// Lines (warnings are drawn red when they start with "⚠").
    pub lines: Vec<String>,
    /// OK label (`None`: only a Close button).
    pub ok: Option<String>,
    /// Cancel label.
    pub cancel: String,
    /// OK is dangerous: red, focus on Cancel.
    pub destructive: bool,
    /// What OK does.
    pub action: LocalAction,
    /// When it appeared.
    pub opened: f64,
    /// Ignore input for 1 s (debug-port notice).
    pub delay: bool,
}

/// What a local dialog's OK does.
#[derive(Debug, Clone, PartialEq)]
pub enum LocalAction {
    /// Nothing (information only).
    None,
    /// Uninstall a plugin.
    Uninstall(PluginId, bool),
    /// Turn L2 on after the debug-port notice.
    EnableL2,
    /// Restart hostd in safe mode.
    SafeModeOn,
    /// Restart Steam (hostd checks the §4 rule).
    RestartSteam,
}

/// The Run-this-yourself card being shown.
#[derive(Debug, Clone)]
pub struct InstructionsCard {
    /// Plugin.
    pub plugin: PluginId,
    /// Instruction id.
    pub id: String,
    /// Steps to show (empty: all).
    pub steps: Vec<u32>,
}

/// A toast.
#[derive(Debug, Clone)]
pub struct Toast {
    /// Plugin id (icon), when from a plugin.
    pub plugin: Option<PluginId>,
    /// Who it is from.
    pub from: String,
    /// Title.
    pub title: String,
    /// Body.
    pub body: Option<String>,
    /// When it appeared.
    pub at: f64,
    /// How long it stays (seconds).
    pub secs: f64,
    /// Red.
    pub error: bool,
}

/// How long a plugin toast stays: the push's `durationMs` clamped to 1,000–10,000 ms (§5.3).
pub fn toast_secs(duration_ms: u32) -> f64 {
    f64::from(duration_ms.clamp(TOAST_MIN_MS, TOAST_MAX_MS)) / 1000.0
}

/// Shortest plugin toast.
pub const TOAST_MIN_MS: u32 = 1000;
/// Longest plugin toast.
pub const TOAST_MAX_MS: u32 = 10_000;

/// What a request was for.
#[derive(Debug, Clone)]
pub enum Pending {
    /// `plugins.list`.
    PluginsList,
    /// `settings.get`.
    Settings,
    /// `health`.
    Health,
    /// `hardware.state`.
    Hardware,
    /// `consent.pending`.
    ConsentPending,
    /// `store.catalog`.
    Catalog,
    /// `store.search`.
    Search,
    /// `update.check`.
    Updates,
    /// `plugin.settings.get`.
    PluginSettings(PluginId),
    /// `plugin.logs`.
    Logs(PluginId),
    /// `actions.list {plugin}`.
    Approvals(PluginId),
    /// `surface.open`.
    SurfaceOpen(SurfaceId),
    /// `install.start`, `update.apply`, `plugin.rollback`: may return a consent.
    MaybeConsent(String),
    /// `remote.pair.start`.
    PairStart,
    /// `remote.devices`.
    Devices,
    /// `doctor.run`.
    DoctorRun,
    /// `doctor.status`.
    DoctorStatus,
    /// `copy.done`: hostd only starts the `clipboard.write` lockout, so an error is logged, not
    /// shown (the text was copied either way).
    CopyDone,
    /// `ui.setting` or `plugin.settings.set` (what it was, for an error); once it is applied,
    /// the plugin's images a `when` toggle refused are asked for again.
    SettingChange(PluginId, String),
    /// Anything else: show errors with this description; refresh after.
    Action(String, Refresh),
}

/// What to re-read after an action succeeds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refresh {
    /// Nothing.
    None,
    /// `plugins.list`.
    Plugins,
    /// `settings.get` and `health`.
    Settings,
    /// `hardware.state`.
    Hardware,
    /// `remote.devices`.
    Devices,
    /// `actions.list` of the plugin on screen.
    Approvals,
}

/// Tester run state.
#[derive(Debug, Default)]
pub struct Tester {
    /// Consent flags.
    pub consent: BTreeMap<String, bool>,
    /// Run id.
    pub run: Option<String>,
    /// Last status.
    pub status: Option<DoctorStatus>,
    /// Last poll.
    pub polled: f64,
    /// "Tap me" counter.
    pub taps: u32,
    /// The keyboard check text.
    pub typed: String,
}

/// Connection state.
#[derive(Debug, Clone)]
pub enum Conn {
    /// Starting.
    Connecting,
    /// Connected.
    Up(HelloResult),
    /// Lost.
    Down(String),
}

/// The application.
pub struct App {
    pub(crate) cfg: Config,
    pub(crate) client: Option<Client>,
    pub(crate) events: Option<mpsc::Receiver<NetEvent>>,
    pub(crate) pad: Option<mpsc::Receiver<ButtonEvent>>,
    pub(crate) input: InputState,
    pub(crate) focus: FocusEngine,
    /// The focused key before this frame's input moved it (consent "Allow", §4).
    pub(crate) focus_at_frame_start: Option<crate::focus::FocusKey>,
    /// Overlay mode: when the hostd connection was lost (`now`), see [`HOSTD_GONE_SECS`].
    pub(crate) hostd_lost_at: Option<f64>,
    /// A `hello` succeeded at least once.
    pub(crate) ever_connected: bool,
    pub(crate) media: Media,
    pub(crate) editing: Option<Editing>,
    pub(crate) start: Instant,
    pub(crate) now: f64,
    pub(crate) conn: Conn,
    pub(crate) pending: HashMap<u64, Pending>,
    pub(crate) plugins: Vec<PluginEntry>,
    pub(crate) plugins_loaded: bool,
    pub(crate) manifests: HashMap<PluginId, Option<Manifest>>,
    pub(crate) plugin_settings: HashMap<PluginId, Map<String, Value>>,
    pub(crate) settings: BTreeMap<String, Value>,
    pub(crate) health: Option<Health>,
    pub(crate) hardware: Option<HardwareStateResult>,
    pub(crate) catalog: Option<StoreCatalogResult>,
    pub(crate) search: Option<Vec<CatalogEntry>>,
    pub(crate) search_q: String,
    pub(crate) category: Option<String>,
    pub(crate) updates: Option<Vec<UpdateInfo>>,
    pub(crate) pairing: Option<RemotePairStart>,
    pub(crate) devices: Option<Vec<RemoteDevice>>,
    pub(crate) logs: HashMap<PluginId, Vec<LogEntry>>,
    pub(crate) local_path: String,
    pub(crate) stack: Vec<Screen>,
    pub(crate) section: Section,
    pub(crate) plugin_tab: HashMap<PluginId, PluginTab>,
    pub(crate) chosen: HashMap<(PluginId, SurfaceKind), String>,
    pub(crate) game: Option<crate::home::Game>,
    pub(crate) games: Vec<crate::home::Game>,
    pub(crate) games_loaded: bool,
    pub(crate) surfaces: HashMap<SurfaceId, SurfaceInst>,
    pub(crate) modals: Vec<ModalState>,
    pub(crate) dialogs: Vec<DialogState>,
    /// Approval prompts, the first one shown.
    pub(crate) prompts: Vec<ActionPrompt>,
    pub(crate) approvals: HashMap<PluginId, Vec<ActionApproval>>,
    pub(crate) consents: VecDeque<ConsentState>,
    pub(crate) popup: Option<Popup>,
    pub(crate) viewer: Option<Viewer>,
    pub(crate) card: Option<InstructionsCard>,
    pub(crate) local_dialog: Option<LocalDialog>,
    pub(crate) details: Option<(Option<String>, bathys_proto::ui::Details)>,
    pub(crate) toasts: Vec<Toast>,
    pub(crate) tree_actions: Vec<(SurfaceRef, TreeAction)>,
    pub(crate) overlay: Option<OverlayWindow>,
    pub(crate) overlay_error: Option<String>,
    pub(crate) shown: bool,
    pub(crate) want_shown: Option<bool>,
    /// Frames seen before the first-frame map was undone (overlay mode).
    update_count: u32,
    /// The post-first-frame unmap of a hidden overlay was done.
    unmap_done: bool,
    /// Steam draws its menu inside this window (see [`steam_draws_inside`]).
    steam_draws_inside: bool,
    pub(crate) root_size: Option<(u16, u16)>,
    pub(crate) tester: Tester,
    pub(crate) key_test: crate::keytest::KeyTest,
    pub(crate) frames: u64,
    pub(crate) scale: f32,
    pub(crate) quit: bool,
    pub(crate) last_legend: Option<crate::focus::Legend>,
    pub(crate) settings_local: LocalState,
    pub(crate) viewer_close: bool,
    pub(crate) fonts_ready: bool,
    pub(crate) focus_pending: bool,
    pub(crate) stack_focus: Vec<Option<FocusKey>>,
    pub(crate) content_focus: Option<u64>,
    #[cfg(test)]
    pub(crate) sent: Vec<(String, Value)>,
}

impl App {
    /// A new app. `client`/`events` may be `None` (headless tests without hostd).
    pub fn new(
        cfg: Config,
        client: Option<Client>,
        events: Option<mpsc::Receiver<NetEvent>>,
        pad: Option<mpsc::Receiver<ButtonEvent>>,
    ) -> App {
        let media = Media::new(client.clone());
        let key_test = crate::keytest::KeyTest::new(cfg.args.tester);
        let section = if cfg.args.tester { Section::Tester } else { Section::Plugins };
        let shown = !(cfg.args.mode == Mode::Overlay && cfg.args.start_hidden);
        let mut tester = Tester::default();
        for f in bathys_proto::doctor::REQUIRED_CONSENT_FLAGS {
            tester.consent.insert((*f).to_owned(), false);
        }
        App {
            cfg,
            client,
            events,
            pad,
            input: InputState::default(),
            focus: FocusEngine::new(),
            focus_at_frame_start: None,
            hostd_lost_at: None,
            ever_connected: false,
            media,
            editing: None,
            start: Instant::now(),
            now: 0.0,
            conn: Conn::Connecting,
            pending: HashMap::new(),
            plugins: Vec::new(),
            plugins_loaded: false,
            manifests: HashMap::new(),
            plugin_settings: HashMap::new(),
            settings: BTreeMap::new(),
            health: None,
            hardware: None,
            catalog: None,
            search: None,
            search_q: String::new(),
            category: None,
            updates: None,
            pairing: None,
            devices: None,
            logs: HashMap::new(),
            local_path: String::new(),
            stack: vec![Screen::Section(section)],
            section,
            plugin_tab: HashMap::new(),
            chosen: HashMap::new(),
            game: None,
            games: Vec::new(),
            games_loaded: false,
            surfaces: HashMap::new(),
            modals: Vec::new(),
            dialogs: Vec::new(),
            prompts: Vec::new(),
            approvals: HashMap::new(),
            consents: VecDeque::new(),
            popup: None,
            viewer: None,
            card: None,
            local_dialog: None,
            details: None,
            toasts: Vec::new(),
            tree_actions: Vec::new(),
            overlay: None,
            overlay_error: None,
            shown,
            want_shown: None,
            update_count: 0,
            unmap_done: false,
            steam_draws_inside: steam_draws_inside(),
            root_size: None,
            tester,
            key_test,
            frames: 0,
            scale: 1.0,
            quit: false,
            last_legend: None,
            settings_local: LocalState::default(),
            viewer_close: false,
            fonts_ready: false,
            focus_pending: shown,
            stack_focus: Vec::new(),
            content_focus: None,
            #[cfg(test)]
            sent: Vec::new(),
        }
    }

    /// Install fonts and the style (call before the first frame).
    pub fn setup(&mut self, ctx: &egui::Context) {
        crate::theme::install_fonts(ctx);
        crate::theme::apply_style(ctx);
        self.fonts_ready = true;
    }

    /// The X root size (overlay sizing and scale).
    pub fn set_root_size(&mut self, s: Option<(u16, u16)>) {
        self.root_size = s;
    }

    /// Mode.
    pub fn mode(&self) -> Mode {
        self.cfg.args.mode
    }

    /// Is the window shown (always in Home)?
    pub fn is_shown(&self) -> bool {
        self.shown
    }

    /// Where the gamepad thread sends every button by name for the Key test screen (`None`
    /// without `--tester`).
    pub fn key_test_sender(&self) -> Option<std::sync::mpsc::Sender<crate::keytest::KeyEvent>> {
        self.key_test.sender()
    }

    // -----------------------------------------------------------------------------------------
    // Requests and responses
    // -----------------------------------------------------------------------------------------

    pub(crate) fn req(&mut self, op: &str, p: Value, why: Pending) -> Option<u64> {
        #[cfg(test)]
        self.sent.push((op.to_owned(), p.clone()));
        let c = self.client.as_ref()?;
        let id = c.request(op, p);
        self.pending.insert(id, why);
        Some(id)
    }

    pub(crate) fn act(&mut self, op: &str, p: Value, what: &str, refresh: Refresh) {
        self.req(op, p, Pending::Action(what.to_owned(), refresh));
    }

    /// Re-read everything after (re)connecting.
    pub(crate) fn resync(&mut self) {
        self.req("plugins.list", json!({}), Pending::PluginsList);
        self.req("settings.get", json!({}), Pending::Settings);
        self.req("health", json!({}), Pending::Health);
        self.req("hardware.state", json!({}), Pending::Hardware);
        self.req("consent.pending", json!({}), Pending::ConsentPending);
        // Instances of the previous connection are gone; reopen what is on screen. Consent
        // prompts of a previous hostd are gone too: hostd lists the live ones again
        // (consent.pending), each with a fresh input delay, so a prompt on screen is always one
        // hostd still waits for.
        self.surfaces.clear();
        self.modals.clear();
        self.dialogs.clear();
        self.prompts.clear();
        self.consents.clear();
        self.media.retry_failed();
    }

    /// Handle one network event.
    pub fn on_net(&mut self, ctx: &egui::Context, e: NetEvent) {
        match e {
            NetEvent::Connected(h) => {
                tracing::info!("connected to hostd {} (api {}, trusted {})", h.host_version, h.api, h.trusted);
                self.hostd_lost_at = None;
                self.ever_connected = true;
                if !h.trusted {
                    self.toast_error(
                        "Bathysphere does not trust this window",
                        "Consent prompts cannot be answered here.",
                    );
                }
                self.conn = Conn::Up(h);
                self.resync();
            }
            NetEvent::Disconnected(why) => {
                if !matches!(self.conn, Conn::Down(_)) {
                    tracing::warn!("hostd connection: {why}");
                }
                // hostd started this overlay and owns it ("stopped with hostd", §4): when hostd
                // goes away (a crash leaves this process behind), the overlay gives the input
                // back at once (unmapped, STEAM_INPUT_FOCUS=0) and exits shortly after, so a
                // restarted hostd never finds a second overlay window next to its own.
                if self.mode() == Mode::Overlay && matches!(self.conn, Conn::Up(_)) && self.hostd_lost_at.is_none() {
                    tracing::warn!("hostd is gone: hiding the overlay; it exits in {HOSTD_GONE_SECS} s");
                    self.hostd_lost_at = Some(self.now);
                    self.want_shown = Some(false);
                }
                self.conn = Conn::Down(why);
                for s in self.surfaces.values_mut() {
                    s.inst = None;
                }
            }
            NetEvent::Response { id, result } => {
                if let Some(p) = self.pending.remove(&id) {
                    self.on_response(p, result);
                }
            }
            NetEvent::Push(p) => self.on_push(p),
            NetEvent::Image { key, result } => self.media.on_image(ctx, key, result),
        }
    }

    pub(crate) fn on_response(&mut self, p: Pending, r: Result<Value, RpcError>) {
        let v = match r {
            Ok(v) => v,
            Err(e) => {
                match &p {
                    Pending::SurfaceOpen(sid) => {
                        if let Some(s) = self.surfaces.get_mut(sid) {
                            s.error = Some(format!("{}: {}", e.code, e.message));
                        }
                    }
                    Pending::Action(what, _) | Pending::MaybeConsent(what) | Pending::SettingChange(_, what) => {
                        self.toast_error(&format!("{what} failed"), &format!("{} ({})", e.message, e.code))
                    }
                    Pending::Search | Pending::Catalog => self.toast_error("The store could not be read", &e.message),
                    Pending::PairStart => self.toast_error("Pairing could not start", &e.message),
                    Pending::DoctorRun | Pending::DoctorStatus => {
                        self.toast_error("The tester could not run", &e.message)
                    }
                    Pending::CopyDone => tracing::info!("copy.done refused: {} {}", e.code, e.message),
                    _ => tracing::debug!("{p:?}: {} {}", e.code, e.message),
                }
                return;
            }
        };
        match p {
            Pending::PluginsList => match serde_json::from_value::<Vec<PluginEntry>>(v) {
                Ok(list) => {
                    for pl in &list {
                        if !self.manifests.contains_key(&pl.id) {
                            let m = self.read_manifest(&pl.id, &pl.version);
                            self.manifests.insert(pl.id.clone(), m);
                        }
                    }
                    self.plugins = list;
                    self.plugins_loaded = true;
                }
                Err(e) => tracing::warn!("bad plugins.list result: {e}"),
            },
            Pending::Settings => {
                if let Value::Object(m) = v {
                    self.settings = m.into_iter().collect();
                }
            }
            Pending::Health => match serde_json::from_value::<Health>(v) {
                Ok(h) => self.health = Some(h),
                Err(e) => tracing::warn!("bad health result: {e}"),
            },
            Pending::Hardware => match serde_json::from_value::<HardwareStateResult>(v) {
                Ok(h) => self.hardware = Some(h),
                Err(e) => tracing::warn!("bad hardware.state result: {e}"),
            },
            Pending::ConsentPending => {
                if let Ok(list) = serde_json::from_value::<Vec<ConsentRequest>>(v) {
                    for c in list {
                        self.add_consent(c);
                    }
                }
            }
            Pending::Catalog => {
                if let Ok(c) = serde_json::from_value::<StoreCatalogResult>(v) {
                    self.catalog = Some(c);
                }
            }
            Pending::Search => {
                if let Ok(c) = serde_json::from_value::<Vec<CatalogEntry>>(v) {
                    self.search = Some(c);
                }
            }
            Pending::Updates => {
                if let Ok(u) = serde_json::from_value::<Vec<UpdateInfo>>(v) {
                    self.updates = Some(u);
                }
            }
            Pending::PluginSettings(id) => {
                if let Value::Object(m) = v {
                    self.plugin_settings.insert(id, m);
                }
            }
            Pending::Logs(id) => {
                if let Ok(l) = serde_json::from_value::<Vec<LogEntry>>(v) {
                    self.logs.insert(id, l);
                }
            }
            Pending::Approvals(id) => {
                if let Ok(l) = serde_json::from_value::<Vec<ActionApproval>>(v) {
                    self.approvals.insert(id, l);
                }
            }
            Pending::SurfaceOpen(sid) => match serde_json::from_value::<SurfaceOpenResult>(v) {
                Ok(r) => {
                    let name = self.plugin_name(&sid.plugin);
                    let now = self.now;
                    if let Some(s) = self.surfaces.get_mut(&sid) {
                        let (tree, settings) = deliver_with_settings(&name, &r.tree);
                        s.inst = Some(r.inst);
                        s.tree = Some(tree);
                        s.settings = settings;
                        s.error = None;
                        s.local.new_tree(now);
                    }
                }
                Err(e) => {
                    if let Some(s) = self.surfaces.get_mut(&sid) {
                        s.error = Some(format!("bad surface.open result: {e}"));
                    }
                }
            },
            Pending::MaybeConsent(_) => {
                // install.start returns a ConsentRequest; update.apply and plugin.rollback {consent?}.
                if let Ok(c) = serde_json::from_value::<ConsentRequest>(v.clone()) {
                    self.add_consent(c);
                } else if let Ok(m) = serde_json::from_value::<MaybeConsent>(v) {
                    match m.consent {
                        Some(c) => self.add_consent(*c),
                        None => {
                            self.req("plugins.list", json!({}), Pending::PluginsList);
                            self.req("update.check", json!({}), Pending::Updates);
                        }
                    }
                }
            }
            Pending::PairStart => {
                if let Ok(p) = serde_json::from_value::<RemotePairStart>(v) {
                    self.pairing = Some(p);
                }
            }
            Pending::Devices => {
                if let Ok(d) = serde_json::from_value::<Vec<RemoteDevice>>(v) {
                    self.devices = Some(d);
                }
            }
            Pending::DoctorRun => {
                if let Some(id) = v.get("runId").and_then(Value::as_str) {
                    self.tester.run = Some(id.to_owned());
                    self.tester.status = None;
                    self.tester.polled = 0.0;
                }
            }
            Pending::DoctorStatus => {
                if let Ok(s) = serde_json::from_value::<DoctorStatus>(v) {
                    self.tester.status = Some(s);
                }
            }
            Pending::CopyDone => {}
            Pending::SettingChange(id, _) => self.media.retry_failed_of(&id),
            Pending::Action(_, refresh) => match refresh {
                Refresh::None => {}
                Refresh::Plugins => {
                    self.req("plugins.list", json!({}), Pending::PluginsList);
                }
                Refresh::Settings => {
                    self.req("settings.get", json!({}), Pending::Settings);
                    self.req("health", json!({}), Pending::Health);
                }
                Refresh::Hardware => {
                    self.req("hardware.state", json!({}), Pending::Hardware);
                    self.req("health", json!({}), Pending::Health);
                }
                Refresh::Devices => {
                    self.req("remote.devices", json!({}), Pending::Devices);
                }
                Refresh::Approvals => {
                    if let Screen::Plugin(id) = self.screen().clone() {
                        self.req("actions.list", json!({ "plugin": id }), Pending::Approvals(id));
                    }
                }
            },
        }
    }

    pub(crate) fn add_consent(&mut self, c: ConsentRequest) {
        if self.consents.iter().any(|x| x.req.consent_id == c.consent_id) {
            return;
        }
        self.consents.push_back(ConsentState { req: c, opened: self.now, keep_data: false, answered: false });
    }

    /// Handle a push.
    pub fn on_push(&mut self, mut p: Push) {
        use bathys_proto::api::push_names as n;
        // Renderers clamp a toast's `durationMs` to 1,000–10,000 (§5.3) rather than drop the
        // toast for it.
        if p.ev == n::TOAST {
            if let Some(ms) = p.p.get("durationMs").and_then(Value::as_f64) {
                p.p["durationMs"] = json!(ms.clamp(f64::from(TOAST_MIN_MS), f64::from(TOAST_MAX_MS)).round() as u32);
            }
        }
        // bathys-proto checks the push, with the one null a tree may hold (`progress.value`);
        // `deliver` validates the tree itself (an invalid one becomes the error card).
        if let Err(e) = bathys_proto::api::check_push(&p) {
            tracing::warn!("ignoring invalid push {}: {e}", p.ev);
            return;
        }
        match p.ev.as_str() {
            n::SURFACE_TREE => {
                let Ok(t) = serde_json::from_value::<SurfaceTreePush>(p.p) else { return };
                let name = self.plugin_name(&t.plugin);
                let now = self.now;
                if t.surface == Surface::Modal {
                    if let Some(m) = self.modals.iter_mut().find(|m| m.plugin == t.plugin && m.modal_id == t.id) {
                        (m.tree, m.settings) = deliver_with_settings(&name, &t.tree);
                        m.local.new_tree(now);
                    }
                    return;
                }
                for (sid, s) in self.surfaces.iter_mut() {
                    if sid.plugin == t.plugin
                        && Surface::from(sid.surface) == t.surface
                        && sid.id == t.id
                        && s.inst.is_some()
                        && s.inst == t.inst
                    {
                        let (tree, settings) = deliver_with_settings(&name, &t.tree);
                        s.tree = Some(tree);
                        s.settings = settings;
                        s.local.new_tree(now);
                    }
                }
            }
            n::TOAST => {
                if let Ok(t) = serde_json::from_value::<ToastPush>(p.p) {
                    self.toasts.push(Toast {
                        plugin: Some(t.plugin),
                        from: t.plugin_name,
                        title: t.title,
                        body: t.body,
                        at: self.now,
                        secs: toast_secs(t.duration_ms),
                        error: false,
                    });
                }
            }
            n::PLUGINS_CHANGED => {
                self.manifests.clear();
                self.req("plugins.list", json!({}), Pending::PluginsList);
            }
            n::HEALTH_CHANGED => {
                self.req("health", json!({}), Pending::Health);
                self.req("settings.get", json!({}), Pending::Settings);
                // A surface's status (Works, Paused) follows its layer and Steam point.
                self.req("plugins.list", json!({}), Pending::PluginsList);
            }
            n::CONSENT_REQUEST => {
                if let Ok(c) = serde_json::from_value::<ConsentRequest>(p.p) {
                    self.add_consent(c);
                }
            }
            n::OVERLAY_VISIBILITY => {
                if let Some(s) = p.p.get("shown").and_then(Value::as_bool) {
                    self.want_shown = Some(s);
                }
            }
            n::ROUTE_OPEN => {
                // `ui.navigate` opened a route here (§5.6): its page, over where the user was.
                let Ok(r) = serde_json::from_value::<bathys_proto::api::RouteOpenPush>(p.p) else { return };
                let known = self.plugin(&r.plugin).is_some_and(|p| p.contributes.routes.iter().any(|x| x.id == r.id));
                let page = Screen::Route(r.plugin, r.id);
                if known && *self.screen() != page {
                    self.push(page);
                }
                if known && self.mode() == Mode::Overlay && !self.shown {
                    self.act("overlay.show", json!({}), "Showing the overlay", Refresh::None);
                }
            }
            n::ROUTE_CLOSE => {
                // `ui.navigate {back: true}` (§5.6): the page closes as B closes it.
                let Ok(r) = serde_json::from_value::<bathys_proto::api::RouteOpenPush>(p.p) else { return };
                if *self.screen() == Screen::Route(r.plugin, r.id) {
                    self.pop();
                }
            }
            n::DIALOG_OPEN => match serde_json::from_value::<DialogOpenPush>(p.p) {
                // The approval prompt is Home's alone (§12).
                Ok(d) if d.kind == DialogKind::Action => {
                    if self.mode() == Mode::Home && !self.prompts.iter().any(|x| x.d.dialog_id == d.dialog_id) {
                        let (password, everyone, shift) =
                            (zeroize::Zeroizing::new(String::with_capacity(MAX_PASSWORD)), false, false);
                        self.prompts.push(ActionPrompt { d, opened: self.now, password, everyone, shift });
                    }
                }
                Ok(d) => {
                    self.dialogs.retain(|x| x.d.dialog_id != d.dialog_id);
                    self.dialogs.push(DialogState { d, opened: self.now });
                }
                Err(_) => {}
            },
            n::DIALOG_CLOSED => {
                if let Some(id) = p.p.get("dialogId").and_then(Value::as_str) {
                    self.dialogs.retain(|x| x.d.dialog_id != id);
                    self.close_prompt(id);
                }
            }
            n::MODAL_OPEN => {
                if let Ok(m) = serde_json::from_value::<ModalOpenPush>(p.p) {
                    let (tree, settings) = deliver_with_settings(&m.plugin_name, &m.tree);
                    self.modals.retain(|x| !(x.plugin == m.plugin && x.modal_id == m.modal_id));
                    self.modals.push(ModalState {
                        plugin: m.plugin,
                        plugin_name: m.plugin_name,
                        modal_id: m.modal_id,
                        tree,
                        settings,
                        local: LocalState::default(),
                    });
                }
            }
            n::MODAL_CLOSED => {
                let plugin = p.p.get("plugin").and_then(Value::as_str).unwrap_or_default().to_owned();
                let mid = p.p.get("modalId").and_then(Value::as_str).unwrap_or_default().to_owned();
                self.modals.retain(|m| !(m.plugin.as_str() == plugin && m.modal_id == mid));
            }
            n::DOCTOR_PROGRESS => {
                if let (Some(run), Some(st)) = (self.tester.run.clone(), self.tester.status.as_mut()) {
                    if p.p.get("runId").and_then(Value::as_str) == Some(run.as_str()) {
                        if let Ok(pp) = serde_json::from_value::<bathys_proto::api::DoctorProgressPush>(p.p) {
                            match st.results.iter_mut().find(|r| r.id == pp.id) {
                                Some(r) => r.status = pp.status,
                                None => {
                                    st.results.push(bathys_proto::doctor::ItemStatus { id: pp.id, status: pp.status })
                                }
                            }
                        }
                    }
                }
                self.tester.polled = 0.0;
            }
            n::HARDWARE_CHANGED => {
                self.req("hardware.state", json!({}), Pending::Hardware);
            }
            _ => {}
        }
    }

    // -----------------------------------------------------------------------------------------
    // Plugins
    // -----------------------------------------------------------------------------------------

    /// The installed manifest, read from `data/plugins/<id>/current/manifest.json`, for what
    /// `plugins.list` does not carry: the About tab's description, authors, licence and source,
    /// and the settings form's notes on `when` toggles. Settings definitions and the icon come
    /// from `plugins.list` (§8.2). `None` unless it is the listed version.
    fn read_manifest(&self, id: &PluginId, version: &str) -> Option<Manifest> {
        let path = self.cfg.paths.plugin_current_link(id).join("manifest.json");
        let meta = std::fs::metadata(&path).ok()?;
        if !meta.is_file() || meta.len() > 256 * 1024 {
            return None;
        }
        let text = std::fs::read_to_string(&path).ok()?;
        match Manifest::parse(&text) {
            Ok(m) if &m.id == id && m.version.to_string() == version => Some(m),
            Ok(_) => None,
            Err(e) => {
                tracing::warn!("installed manifest of {id} does not validate: {e}");
                None
            }
        }
    }

    /// The plugin's display name.
    pub fn plugin_name(&self, id: &PluginId) -> String {
        self.plugins.iter().find(|p| &p.id == id).map(|p| p.name.clone()).unwrap_or_else(|| id.to_string())
    }

    pub(crate) fn plugin(&self, id: &PluginId) -> Option<&PluginEntry> {
        self.plugins.iter().find(|p| &p.id == id)
    }

    // -----------------------------------------------------------------------------------------
    // Surfaces
    // -----------------------------------------------------------------------------------------

    /// Make sure `sid` is open (sends `surface.open` the first time) and mark it seen.
    pub(crate) fn want_surface(&mut self, sid: &SurfaceId) {
        let connected = matches!(self.conn, Conn::Up(_));
        let needs_open = match self.surfaces.get_mut(sid) {
            Some(s) => {
                s.seen = true;
                s.inst.is_none()
                    && s.error.is_none()
                    && !self.pending.values().any(|p| matches!(p, Pending::SurfaceOpen(x) if x == sid))
            }
            None => {
                self.surfaces.insert(sid.clone(), SurfaceInst { seen: true, ..SurfaceInst::default() });
                true
            }
        };
        if needs_open && connected {
            let ctx = match sid.appid {
                Some(a) => json!({ "appid": a }),
                None => json!({}),
            };
            let p = json!({ "plugin": sid.plugin, "surface": sid.surface, "id": sid.id, "ctx": ctx });
            self.req("surface.open", p, Pending::SurfaceOpen(sid.clone()));
        }
    }

    /// Close instances not drawn this frame.
    fn close_unseen(&mut self) {
        let gone: Vec<SurfaceId> = self.surfaces.iter().filter(|(_, s)| !s.seen).map(|(k, _)| k.clone()).collect();
        for sid in gone {
            if let Some(s) = self.surfaces.remove(&sid) {
                if let Some(inst) = s.inst {
                    let p = json!({ "plugin": sid.plugin, "surface": sid.surface, "id": sid.id, "inst": inst });
                    self.act("surface.close", p, "Closing", Refresh::None);
                }
            }
        }
        for s in self.surfaces.values_mut() {
            s.seen = false;
        }
    }

    /// Apply what drawn trees asked for.
    fn apply_tree_actions(&mut self, ctx: &egui::Context) {
        for (from, a) in std::mem::take(&mut self.tree_actions) {
            let head = |extra: Value| -> Value {
                let mut m = json!({ "plugin": from.plugin, "surface": from.surface, "id": from.id });
                if let Some(i) = from.inst {
                    m["inst"] = json!(i);
                }
                if let (Value::Object(m), Value::Object(e)) = (&mut m, extra) {
                    m.extend(e);
                }
                m
            };
            match a {
                TreeAction::Event { handler, value } => {
                    if from.inst.is_none() && from.surface != Surface::Modal {
                        continue;
                    }
                    let mut extra = json!({ "handler": handler.to_string() });
                    if let Some(v) = value {
                        extra["value"] = v;
                    }
                    self.act("ui.event", head(extra), "That action", Refresh::None);
                }
                TreeAction::Setting { key, value } => {
                    if let Some(m) = self.plugin_settings.get_mut(&from.plugin) {
                        m.insert(key.clone(), value.clone());
                    }
                    self.req(
                        "ui.setting",
                        head(json!({ "key": key, "value": value })),
                        Pending::SettingChange(from.plugin.clone(), "Changing the setting".into()),
                    );
                }
                TreeAction::Link(href) => {
                    self.act("link.open", head(json!({ "href": href })), "Opening the link", Refresh::None);
                }
                TreeAction::LinkList(links) => self.popup = Some(Popup::Links { from, links }),
                TreeAction::Instructions { id, steps } => {
                    self.card = Some(InstructionsCard { plugin: from.plugin, id, steps })
                }
                TreeAction::Details(d) => self.details = Some((Some(self.plugin_name(&from.plugin)), d)),
                TreeAction::Select { key, label, options, value, target } => {
                    self.popup = Some(Popup::Select { from: Some(from), key, label, options, value, target });
                }
                TreeAction::Viewer { items, index, gallery } => {
                    let gallery = gallery.map(|(k, h)| (from.clone(), k, h));
                    self.viewer = Some(Viewer { items, index, gallery });
                }
                TreeAction::Copy(text) => self.host_copy(ctx, &from.plugin, text),
                TreeAction::KeyboardWanted => self.keyboard_wanted(),
                TreeAction::Note(s) => self.toast_info(&s, ""),
            }
        }
    }

    /// A host Copy button (a `code` node or a Run-this-yourself step) was pressed: copy the text
    /// here and report it with `copy.done`, which starts hostd's 60 s `clipboard.write` lockout
    /// (§5.3, §6.2; D-COPY-PATH).
    pub(crate) fn host_copy(&mut self, ctx: &egui::Context, plugin: &PluginId, text: String) {
        ctx.copy_text(text);
        self.req("copy.done", json!({ "plugin": plugin }), Pending::CopyDone);
        let name = self.plugin_name(plugin);
        self.toast_info("Copied", &format!("Copied text from {name}. It is not a reviewed instruction."));
    }

    pub(crate) fn keyboard_wanted(&self) {
        if self.mode() == Mode::Home {
            crate::home::open_keyboard();
        }
    }

    // -----------------------------------------------------------------------------------------
    // Toasts
    // -----------------------------------------------------------------------------------------

    pub(crate) fn toast_info(&mut self, title: &str, body: &str) {
        self.toasts.push(Toast {
            plugin: None,
            from: "Bathysphere".into(),
            title: title.into(),
            body: (!body.is_empty()).then(|| body.into()),
            at: self.now,
            secs: TOAST_SECS,
            error: false,
        });
    }

    pub(crate) fn toast_error(&mut self, title: &str, body: &str) {
        self.toasts.push(Toast {
            plugin: None,
            from: "Bathysphere".into(),
            title: title.into(),
            body: (!body.is_empty()).then(|| body.into()),
            at: self.now,
            secs: TOAST_SECS,
            error: true,
        });
    }

    /// Drop toasts whose time is up.
    fn expire_toasts(&mut self) {
        let now = self.now;
        self.toasts.retain(|t| now - t.at < t.secs);
    }

    // -----------------------------------------------------------------------------------------
    // Navigation
    // -----------------------------------------------------------------------------------------

    /// The screen on top of the stack.
    pub fn screen(&self) -> &Screen {
        self.stack.last().unwrap_or(&Screen::Section(Section::Plugins))
    }

    pub(crate) fn push(&mut self, s: Screen) {
        self.stack_focus.push(self.focus.current().cloned());
        self.stack.push(s);
        // Focus the new screen's first widget once it has been drawn (next frame on).
        self.content_focus = Some(self.frames + 1);
    }

    /// Back to the previous screen, with focus where it was when this one opened.
    pub(crate) fn pop(&mut self) {
        self.stack.pop();
        if let Some(Some(k)) = self.stack_focus.pop() {
            self.focus.prefer(k);
        }
        self.content_focus = None;
    }

    pub(crate) fn go_section(&mut self, s: Section) {
        self.section = s;
        self.stack = vec![Screen::Section(s)];
        self.stack_focus.clear();
        self.content_focus = None;
        match s {
            Section::Store => {
                if self.catalog.is_none() {
                    self.req("store.catalog", json!({}), Pending::Catalog);
                }
            }
            Section::Updates => {
                self.req("update.check", json!({}), Pending::Updates);
            }
            Section::Hardware | Section::Health => {
                self.req("hardware.state", json!({}), Pending::Hardware);
                self.req("health", json!({}), Pending::Health);
            }
            Section::Settings => {
                self.req("settings.get", json!({}), Pending::Settings);
                if self.settings.get("remote.enabled") == Some(&Value::Bool(true)) {
                    self.req("remote.devices", json!({}), Pending::Devices);
                }
            }
            _ => {}
        }
    }

    /// Sections in the rail.
    pub fn sections(&self) -> Vec<Section> {
        let mut v = vec![Section::Plugins];
        if self.settings.get("catalogUrl").is_some_and(|v| !v.is_null()) {
            v.push(Section::Store);
        }
        v.extend([Section::Updates, Section::Settings, Section::Hardware, Section::Health]);
        if self.cfg.args.tester {
            v.push(Section::Tester);
        }
        v
    }

    /// B (§6.6): close the topmost of viewer, popup, host dialog, modal, then the screen. At the
    /// root screen the overlay hides itself.
    pub fn back(&mut self) {
        if self.consents.front().is_some_and(|c| !c.answered) {
            // B on a consent prompt is "Don't allow" once the input delay is over.
            if let Some(c) = self.consents.front() {
                if self.now - c.opened >= INPUT_DELAY {
                    let id = c.req.consent_id.clone();
                    self.answer_consent(&id, false);
                }
            }
            return;
        }
        if let Some(p) = self.prompts.first() {
            // B on the approval prompt is "Don't allow" once the input delay is over.
            if self.now - p.opened >= INPUT_DELAY {
                self.answer_prompt(false);
            }
            return;
        }
        if self.viewer.take().is_some() {
            return;
        }
        if self.popup.take().is_some() {
            return;
        }
        if self.local_dialog.take().is_some() || self.details.take().is_some() || self.card.take().is_some() {
            return;
        }
        if let Some(d) = self.dialogs.last().cloned() {
            if self.now - d.opened < INPUT_DELAY && needs_delay(&d.d) {
                return;
            }
            let value = if d.d.kind == DialogKind::Details { Value::Null } else { Value::Bool(false) };
            self.answer_dialog(&d.d.dialog_id, value);
            return;
        }
        if let Some(m) = self.modals.pop() {
            self.act(
                "surface.close",
                json!({ "plugin": m.plugin, "surface": "modal", "id": m.modal_id }),
                "Closing",
                Refresh::None,
            );
            return;
        }
        if self.stack.len() > 1 {
            self.pop();
            return;
        }
        if self.mode() == Mode::Overlay {
            self.want_shown = Some(false);
            self.act("overlay.hide", json!({}), "Hiding the overlay", Refresh::None);
        } else if self.section != Section::Plugins && !self.cfg.args.tester {
            self.go_section(Section::Plugins);
        }
    }

    pub(crate) fn answer_dialog(&mut self, id: &str, value: Value) {
        self.dialogs.retain(|d| d.d.dialog_id != id);
        self.act("dialog.answer", json!({ "dialogId": id, "value": value }), "Answering", Refresh::None);
    }

    /// Drop prompt `id` (its password is zeroed); the next one starts its own input delay.
    pub(crate) fn close_prompt(&mut self, id: &str) {
        let front = self.prompts.first().is_some_and(|p| p.d.dialog_id == id);
        self.prompts.retain(|p| p.d.dialog_id != id);
        if let Some(p) = self.prompts.first_mut().filter(|_| front) {
            p.opened = self.now;
        }
    }

    /// Answer the shown approval prompt: Allow sends the password, never an empty one (§12).
    pub(crate) fn answer_prompt(&mut self, allow: bool) {
        let Some(p) = self.prompts.first() else { return };
        if allow && p.password.is_empty() {
            return;
        }
        let value =
            if allow { json!({ "password": p.password.as_str(), "everyone": p.everyone }) } else { Value::Null };
        let id = p.d.dialog_id.clone();
        self.close_prompt(&id);
        self.act("dialog.answer", json!({ "dialogId": id, "value": value }), "Answering", Refresh::None);
    }

    pub(crate) fn answer_consent(&mut self, id: &str, accept: bool) {
        let keep = self.consents.iter().find(|c| c.req.consent_id == id).map(|c| (c.keep_data, c.req.replaces_source));
        let mut p = json!({ "consentId": id, "accept": accept });
        if let Some((k, true)) = keep {
            p["keepData"] = json!(k);
        }
        self.consents.retain(|c| c.req.consent_id != id);
        self.act("consent.answer", p, if accept { "Installing" } else { "Refusing" }, Refresh::Plugins);
    }

    // -----------------------------------------------------------------------------------------
    // Frame
    // -----------------------------------------------------------------------------------------

    /// Does the top layer ignore input right now (consent prompt or confirm in its first 1 s)?
    pub fn input_delayed(&self) -> bool {
        if let Some(c) = self.consents.front() {
            return self.now - c.opened < INPUT_DELAY;
        }
        if let Some(p) = self.prompts.first() {
            return self.now - p.opened < INPUT_DELAY;
        }
        if let Some(d) = &self.local_dialog {
            if d.delay && self.now - d.opened < INPUT_DELAY {
                return true;
            }
        }
        if self.local_dialog.is_none() && self.card.is_none() && self.details.is_none() {
            if let Some(d) = self.dialogs.last() {
                return needs_delay(&d.d) && self.now - d.opened < INPUT_DELAY;
            }
        }
        false
    }

    /// Is an approval prompt up, or was one drawn last frame? Keys and focus moves on its
    /// keyboard would spell the password: they are never logged then.
    fn prompted(&self) -> bool {
        !self.prompts.is_empty() || self.focus.top_layer() == layer::APPROVAL
    }

    fn collect_keys(&mut self, ctx: &egui::Context) {
        let typing = self.editing.is_some() || ctx.wants_keyboard_input();
        // The Key test screen lists egui's key events until its X11 listener runs.
        if *self.screen() == Screen::KeyTest && !self.key_test.x11() {
            let chord = self.chord_key();
            let keys: Vec<crate::keytest::KeyEvent> = ctx.input(|i| {
                i.events
                    .iter()
                    .filter_map(|e| match e {
                        egui::Event::Key { key, pressed, repeat: false, .. } => {
                            Some(crate::keytest::KeyEvent::key(key.name(), *pressed))
                        }
                        _ => None,
                    })
                    .collect()
            });
            for k in keys {
                self.key_test.record(k, &chord);
            }
        }
        let mut events = Vec::new();
        ctx.input_mut(|i| {
            i.events.retain(|e| {
                if let egui::Event::Key { key, pressed, repeat, modifiers, .. } = e {
                    if typing || modifiers.ctrl || modifiers.alt || modifiers.command {
                        return true;
                    }
                    if let Some(b) = crate::input::key_button(*key) {
                        if !*repeat {
                            events.push(if *pressed { ButtonEvent::Pressed(b) } else { ButtonEvent::Released(b) });
                        }
                        return false;
                    }
                }
                true
            });
        });
        let log = !self.prompted();
        for e in events {
            if log {
                tracing::debug!("key {e:?}");
            }
            self.input.push(e);
        }
        if let Some(rx) = &self.pad {
            while let Ok(e) = rx.try_recv() {
                if self.editing.is_some() {
                    // B (or A) on the pad ends typing; nothing else goes to the text field.
                    if matches!(e, ButtonEvent::Pressed(Button::B) | ButtonEvent::Pressed(Button::A)) {
                        ctx.memory_mut(|m| m.stop_text_input());
                    }
                    continue;
                }
                self.input.push(e);
            }
        }
    }

    /// The overlay chord to bind (`overlay.chord`, else the §8.4 first-run binding).
    pub(crate) fn chord(&self) -> String {
        self.settings
            .get("overlay.chord")
            .and_then(Value::as_str)
            .filter(|c| !c.is_empty())
            .unwrap_or(crate::keytest::DEFAULT_CHORD)
            .to_owned()
    }

    /// The keysym name of the chord's key (the Key test screen counts its presses).
    pub(crate) fn chord_key(&self) -> String {
        crate::keytest::chord_key(&self.chord())
    }

    /// Overlay mode: give up on hostd ([`HOSTD_GONE_SECS`] after losing it, or
    /// [`HOSTD_NEVER_SECS`] without ever reaching it) and quit.
    fn check_hostd_gone(&mut self, ctx: &egui::Context) {
        if self.mode() != Mode::Overlay || self.quit {
            return;
        }
        let gone = match self.hostd_lost_at {
            Some(t) => self.now - t >= HOSTD_GONE_SECS,
            None => !self.ever_connected && self.client.is_some() && self.now >= HOSTD_NEVER_SECS,
        };
        if gone {
            tracing::warn!("no hostd: the overlay exits (hostd starts a new one when it is needed)");
            self.quit = true;
        } else if self.hostd_lost_at.is_some() || !self.ever_connected {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
    }

    /// Draw one frame (also used headless by tests).
    pub fn frame(&mut self, ctx: &egui::Context) {
        self.frames += 1;
        self.now = self.start.elapsed().as_secs_f64();
        self.check_hostd_gone(ctx);
        if !self.fonts_ready {
            // Fonts take effect at the next pass: skip drawing once.
            self.setup(ctx);
            ctx.request_repaint();
            return;
        }
        self.apply_scale(ctx);
        if let Some(rx) = self.events.take() {
            while let Ok(e) = rx.try_recv() {
                self.on_net(ctx, e);
            }
            self.events = Some(rx);
        }
        let chord = self.chord_key();
        self.key_test.drain(self.shown && *self.screen() == Screen::KeyTest, &chord);
        if self.mode() == Mode::Overlay && !self.shown {
            // Hidden (unmapped, STEAM_INPUT_FOCUS=0): keep the hostd session and its state, but
            // draw nothing (no animation keeps the CPU busy) and drop any pad input, which
            // belongs to Steam or the game now.
            if let Some(rx) = &self.pad {
                while rx.try_recv().is_ok() {}
            }
            self.expire_toasts();
            return;
        }
        self.media.begin_frame();
        if !self.prompts.is_empty() {
            // Nothing typed reaches a plugin while the approval prompt is up: its text field
            // stops taking input, and text, pastes and keys go nowhere but Home's buttons (§12).
            self.editing = None;
            ctx.memory_mut(|m| m.stop_text_input());
        }
        self.collect_keys(ctx);
        if !self.prompts.is_empty() {
            ctx.input_mut(|i| {
                i.events
                    .retain(|e| !matches!(e, egui::Event::Text(_) | egui::Event::Paste(_) | egui::Event::Key { .. }))
            });
        }
        let now_i = Instant::now();
        let mut actions = self.input.actions(now_i);
        let delayed = self.input_delayed();
        if delayed {
            actions.clear();
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        self.focus.block_pointer(delayed);
        if !actions.is_empty() && !self.prompted() {
            tracing::debug!("actions {actions:?} focus {:?}", self.focus.current());
        }
        self.focus_at_frame_start = self.focus.current().cloned();
        let rest = self.focus.begin_frame(&actions);
        self.rail_moves(&actions);
        for a in rest {
            match a {
                Action::Back => self.back(),
                Action::TabPrev | Action::TabNext => {
                    let secs = self.sections();
                    if self.stack.len() == 1 && self.focus.top_layer() == layer::BASE {
                        let i = secs.iter().position(|s| *s == self.section).unwrap_or(0);
                        let n = secs.len() as i64;
                        let d = if a == Action::TabPrev { -1 } else { 1 };
                        let next = secs[((i as i64 + d).rem_euclid(n)) as usize];
                        self.go_section(next);
                    }
                }
                _ => {}
            }
        }
        if !self.plugins_loaded && self.client.is_none() {
            self.plugins_loaded = true;
        }
        self.draw(ctx);
        self.apply_tree_actions(ctx);
        self.focus.end_frame();
        if self.focus.current() != self.focus_at_frame_start.as_ref() && !self.prompted() {
            tracing::debug!("focus -> {}", self.focus.current().map(|k| k.0.as_str()).unwrap_or("-"));
        }
        self.close_unseen();
        self.expire_toasts();
        if !self.toasts.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        if let Some(d) = self.input.deadline() {
            ctx.request_repaint_after(d.saturating_duration_since(Instant::now()));
        }
        self.poll_tester();
    }

    /// Left and right between the section rail and the content (§6.6 with only a D-pad): the
    /// spatial rule alone needs a content widget level with the rail item, so Right on "Hardware"
    /// (whose first widget sits far below it) did nothing, and Left from content landed on
    /// whichever section happened to be level with it. Right on a rail item that found no
    /// target goes to the first content widget; Left from content that found no target, or
    /// would land on the rail, goes to the selected section's rail item. A widget that takes
    /// left/right itself (a slider, a gallery) keeps them.
    fn rail_moves(&mut self, actions: &[Action]) {
        if self.focus.top_layer() != layer::BASE {
            return;
        }
        let Some(start) = self.focus_at_frame_start.clone() else { return };
        let items = self.focus.last_items();
        let Some(from) = items.iter().find(|i| i.key == start && i.layer == layer::BASE) else { return };
        if from.takes_horizontal {
            return;
        }
        let on_rail = |k: &crate::focus::FocusKey| k.0.starts_with("rail:");
        let now = self.focus.current().cloned();
        let target = if actions.contains(&Action::Move(crate::input::Dir::Right))
            && on_rail(&start)
            && now.as_ref() == Some(&start)
        {
            items.iter().find(|i| i.layer == layer::BASE && !on_rail(&i.key)).map(|i| i.key.clone())
        } else if actions.contains(&Action::Move(crate::input::Dir::Left))
            && !on_rail(&start)
            && (now.as_ref() == Some(&start) || now.as_ref().is_some_and(on_rail))
        {
            let mine = crate::focus::FocusKey::new(format!("rail:{}", self.section.label()));
            items.iter().any(|i| i.key == mine).then_some(mine)
        } else {
            None
        };
        if let Some(t) = target {
            if now.as_ref() != Some(&t) {
                self.focus.focus(t);
            }
        }
    }

    fn apply_scale(&mut self, ctx: &egui::Context) {
        let px = match (self.mode(), self.root_size) {
            (Mode::Overlay, Some((w, h))) => egui::vec2(f32::from(w), f32::from(h)),
            _ => ctx.screen_rect().size() * ctx.pixels_per_point(),
        };
        let s = crate::theme::scale_for(px);
        if (s - ctx.pixels_per_point()).abs() > 0.01 {
            ctx.set_pixels_per_point(s);
        }
        self.scale = s;
    }

    fn poll_tester(&mut self) {
        let Some(run) = self.tester.run.clone() else { return };
        let done = self.tester.status.as_ref().is_some_and(|s| {
            matches!(s.state, bathys_proto::doctor::RunState::Done | bathys_proto::doctor::RunState::Error)
        });
        if done || self.now - self.tester.polled < 1.0 {
            return;
        }
        if self.pending.values().any(|p| matches!(p, Pending::DoctorStatus)) {
            return;
        }
        self.tester.polled = self.now;
        self.req("doctor.status", json!({ "runId": run }), Pending::DoctorStatus);
    }

    /// Overlay: show or hide (properties first, then map/unmap; §8.3).
    pub(crate) fn apply_visibility(&mut self, ctx: &egui::Context) {
        let Some(want) = self.want_shown.take() else { return };
        if self.mode() != Mode::Overlay || want == self.shown {
            return;
        }
        if let Some(w) = &self.overlay {
            if let Err(e) = w.set_shown(want) {
                tracing::warn!("overlay properties: {e}");
            }
            if want {
                if let Some((rw, rh)) = w.root_size() {
                    self.root_size = Some((rw, rh));
                    let ppp = ctx.pixels_per_point();
                    ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(0.0, 0.0)));
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                        f32::from(rw) / ppp,
                        f32::from(rh) / ppp,
                    )));
                }
            }
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(want));
        if want {
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            self.focus_pending = true;
            // Nothing was drawn while hidden: draw the page now.
            ctx.request_repaint();
        }
        self.shown = want;
        self.input.release_all();
        tracing::info!("overlay {}", if want { "shown" } else { "hidden" });
    }

    /// Ask the app to quit (tests).
    pub fn should_quit(&self) -> bool {
        self.quit
    }
}

/// Overlay mode: seconds between losing hostd and exiting (the window is hidden at once).
pub const HOSTD_GONE_SECS: f64 = 2.0;
/// Overlay mode: seconds to wait for a first hostd connection before exiting.
pub const HOSTD_NEVER_SECS: f64 = 15.0;

/// Dialog kinds that ignore input for 1 s (§4 hardware confirms; §5.3 openUrl confirm).
pub fn needs_delay(d: &DialogOpenPush) -> bool {
    match d.kind {
        DialogKind::Hardware => true,
        DialogKind::OpenUrl => d.confirm == Some(true),
        _ => false,
    }
}

/// Validate a delivered tree; an invalid one becomes the error card (§6.3).
pub fn deliver(plugin_name: &str, tree: &Value) -> Node {
    deliver_with_settings(plugin_name, tree).0
}

/// [`deliver`], with the tree's expanded `setting` nodes (none for an error card).
pub fn deliver_with_settings(plugin_name: &str, tree: &Value) -> (Node, DeliveredSettings) {
    match Node::from_delivered(tree) {
        Ok(n) => (n, crate::tree::delivered_settings(tree)),
        Err(e) => {
            tracing::warn!("{plugin_name}: invalid tree: {e}");
            let card = Node::from_value(&error_card(plugin_name, &e)).unwrap_or(Node {
                key: None,
                kind: bathys_proto::ui::NodeKind::Panel { title: Some(plugin_name.to_owned()) },
                children: Vec::new(),
            });
            (card, DeliveredSettings::new())
        }
    }
}

/// Whether Steam draws its menu (the Steam button's) inside our window: it loaded its overlay
/// library into us (`LD_PRELOAD`), as for a program it starts from Big Picture on a desktop,
/// outside gamescope (which draws that menu as a layer of its own). The menu then changes only
/// when we present a frame, and Home, drawing only on change, would leave it frozen.
fn steam_draws_inside() -> bool {
    std::env::var("LD_PRELOAD").is_ok_and(|p| p.contains("gameoverlayrenderer"))
        && std::env::var_os("GAMESCOPE_WAYLAND_DISPLAY").is_none()
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if self.mode() == Mode::Overlay && self.overlay.is_none() && self.overlay_error.is_none() {
            use raw_window_handle::HasWindowHandle as _;
            match frame.window_handle().ok().and_then(|h| crate::window::x11_window_id(h.as_raw())) {
                Some(id) => match OverlayWindow::new(id, self.cfg.args.slot) {
                    Ok(w) => {
                        if self.shown {
                            if let Err(e) = w.set_shown(true) {
                                tracing::warn!("overlay properties: {e}");
                            }
                        }
                        tracing::info!("overlay window 0x{id:x} ({:?})", self.cfg.args.slot);
                        self.overlay = Some(w);
                    }
                    Err(e) => {
                        tracing::warn!("overlay window: {e}");
                        self.overlay_error = Some(e);
                    }
                },
                None => self.overlay_error = Some("not an X11 window".into()),
            }
        }
        // eframe maps the window after its first painted frame whatever was asked; a pre-started
        // hidden overlay (a 1x1 window carrying STEAM_INPUT_FOCUS=0) is unmapped again on the
        // next frame and stays so until hostd shows it.
        if self.mode() == Mode::Overlay && !self.unmap_done {
            self.update_count += 1;
            if self.update_count >= 2 {
                self.unmap_done = true;
                if !self.shown && self.want_shown != Some(true) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                    tracing::info!("overlay pre-started hidden");
                }
            } else {
                ctx.request_repaint();
            }
        }
        self.apply_visibility(ctx);
        if self.focus_pending && self.shown {
            match &self.overlay {
                Some(w) if w.try_focus() => self.focus_pending = false,
                Some(_) => ctx.request_repaint_after(std::time::Duration::from_millis(50)),
                None => self.focus_pending = false,
            }
        }
        self.frame(ctx);
        if self.key_test.wants_listener(*self.screen() == Screen::KeyTest) {
            use raw_window_handle::HasWindowHandle as _;
            let id = frame.window_handle().ok().and_then(|h| crate::window::x11_window_id(h.as_raw()));
            let c = ctx.clone();
            self.key_test.start_listener(id, move || c.request_repaint());
        }
        self.apply_visibility(ctx);
        if self.steam_draws_inside {
            // Steam's menu updates only with our frames: keep presenting them, about 60 a second.
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        }
        if self.quit {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        let c = crate::theme::color::BG;
        [f32::from(c.r()) / 255.0, f32::from(c.g()) / 255.0, f32::from(c.b()) / 255.0, 1.0]
    }
}
