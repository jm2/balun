//! Top-level adaptive three-pane window and controller/GLib bridge.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{HashSet, VecDeque};
use std::net::IpAddr;
use std::rc::{Rc, Weak};
use std::sync::Arc;

use adw::prelude::*;
use balun::controller::{
    ApplicationSnapshot, ControllerCommand, ControllerHandle, ControllerRuntime, DiscoveryFailure,
    DiscoveryKind, DiscoveryState, DiscoveryStatus, ExactSearchOutcome, ExactTargetTracker,
    HostnameResolutionReceiver, OperationGeneration, RediscoveryQueue,
};
use balun::discovery::{
    DiscoveryEntry, ExactDiscoveryTarget, HostnameResolutionError, HostnameTarget,
};
use balun::discovery::{ObservationGeneration, TypedSubnetScope};
use balun::localization::device_dialogs::{
    self, FindNotices, ForgetLabels, RememberLabels, forget_description,
};
use balun::localization::subnet_search::SubnetNotices;
use balun::playback::{PlaybackInitializationError, PlaybackRuntime};
use balun::settings::RememberedTarget;

use super::channel_sidebar::ChannelStep;
use super::objects::DeviceRowObject;
use super::settings_session::SettingsSession;
use super::shortcuts::Platform;
use super::subnet_search_dialog::PendingConfirmation;
use super::{
    channel_sidebar, device_sidebar, exact_discovery_dialog, player_view, subnet_search_dialog,
};

const DEVICE_SIDEBAR_MIN_WIDTH: f64 = 160.0;
const DEVICE_SIDEBAR_MAX_WIDTH: f64 = 220.0;
const CHANNEL_SIDEBAR_MIN_WIDTH: f64 = 240.0;
const CHANNEL_SIDEBAR_MAX_WIDTH: f64 = 360.0;
const COLLAPSE_DEVICE_SIDEBAR_AT: f64 = 1_000.0;
const COLLAPSE_CHANNEL_SIDEBAR_AT: f64 = 700.0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ResponsiveLayoutState {
    medium_width: bool,
    compact_width: bool,
    fullscreen: bool,
    outer_show_content: bool,
    inner_show_content: bool,
    outer_content_can_pop: bool,
    inner_content_can_pop: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ResponsiveLayoutDecision {
    outer_collapsed: bool,
    inner_collapsed: bool,
    outer_show_content: bool,
    inner_show_content: bool,
    outer_content_can_pop: bool,
    inner_content_can_pop: bool,
}

impl ResponsiveLayoutDecision {
    const fn devices_presented(self) -> bool {
        !self.outer_collapsed || !self.outer_show_content
    }
}

impl ResponsiveLayoutState {
    const fn decision(self) -> ResponsiveLayoutDecision {
        ResponsiveLayoutDecision {
            // libadwaita applies only the last matching breakpoint, so the
            // compact one replaces the medium one instead of adding to it.
            outer_collapsed: self.medium_width || self.compact_width || self.fullscreen,
            inner_collapsed: self.compact_width || self.fullscreen,
            outer_show_content: self.fullscreen || self.outer_show_content,
            inner_show_content: self.fullscreen || self.inner_show_content,
            outer_content_can_pop: !self.fullscreen && self.outer_content_can_pop,
            inner_content_can_pop: !self.fullscreen && self.inner_content_can_pop,
        }
    }

    /// Where a newly accepted selection leaves the user. Playback has stopped,
    /// so leave the player for the channel list. A different device shows its
    /// channels. A reload or refresh selects the same device again, and must
    /// not undo the user going Back to Devices. No device always returns
    /// there, since tapping a row that has just gone shows Channels first.
    fn after_selection(
        mut self,
        previous: Option<balun::domain::DeviceId>,
        current: Option<balun::domain::DeviceId>,
    ) -> Self {
        self.inner_show_content = false;
        if current.is_none() || current != previous {
            self.outer_show_content = current.is_some();
        }
        self
    }

    /// The page before the one shown, or `None` on the first page.
    #[cfg(any(target_os = "android", test))]
    fn previous_page(mut self) -> Option<Self> {
        let shown = self.decision();
        if shown.inner_collapsed && shown.outer_show_content && shown.inner_show_content {
            self.inner_show_content = false;
        } else if shown.outer_collapsed && shown.outer_show_content {
            self.outer_show_content = false;
        } else {
            return None;
        }
        Some(self)
    }
}

#[derive(Clone)]
struct ResponsiveLayout {
    state: Rc<Cell<ResponsiveLayoutState>>,
    outer: adw::NavigationSplitView,
    outer_content: adw::NavigationPage,
    inner: adw::NavigationSplitView,
    inner_content: adw::NavigationPage,
    player_view: Weak<player_view::PlayerView>,
}

#[derive(Clone)]
struct PlayerNavigation {
    state: Weak<Cell<ResponsiveLayoutState>>,
    inner: gtk::glib::WeakRef<adw::NavigationSplitView>,
}

impl PlayerNavigation {
    fn show_player(&self) {
        let Some(state) = self.state.upgrade() else {
            return;
        };
        let mut current = state.get();
        current.inner_show_content = true;
        state.set(current);
        if let Some(inner) = self.inner.upgrade() {
            inner.set_show_content(true);
        }
    }
}

impl ResponsiveLayout {
    fn new(
        outer: &adw::NavigationSplitView,
        outer_content: &adw::NavigationPage,
        inner: &adw::NavigationSplitView,
        inner_content: &adw::NavigationPage,
        player_view: &Rc<player_view::PlayerView>,
    ) -> Self {
        let layout = Self {
            state: Rc::new(Cell::new(ResponsiveLayoutState {
                medium_width: false,
                compact_width: false,
                fullscreen: false,
                outer_show_content: outer.shows_content(),
                inner_show_content: inner.shows_content(),
                outer_content_can_pop: outer_content.can_pop(),
                inner_content_can_pop: inner_content.can_pop(),
            })),
            outer: outer.clone(),
            outer_content: outer_content.clone(),
            inner: inner.clone(),
            inner_content: inner_content.clone(),
            player_view: Rc::downgrade(player_view),
        };

        // Native back buttons, shortcuts, mouse buttons, and swipe gestures
        // update show-content directly. Retain those user choices without
        // allowing fullscreen's forced player-only presentation to replace
        // the values that must be restored on exit.
        {
            let state = Rc::downgrade(&layout.state);
            layout.outer.connect_show_content_notify(move |outer| {
                let Some(state) = state.upgrade() else {
                    return;
                };
                let mut current = state.get();
                if !current.fullscreen {
                    current.outer_show_content = outer.shows_content();
                    state.set(current);
                }
            });
        }
        {
            let state = Rc::downgrade(&layout.state);
            layout.inner.connect_show_content_notify(move |inner| {
                let Some(state) = state.upgrade() else {
                    return;
                };
                let mut current = state.get();
                if !current.fullscreen {
                    current.inner_show_content = inner.shows_content();
                    state.set(current);
                }
            });
        }

        layout
    }

    fn set_medium_width(&self, active: bool) {
        let mut state = self.state.get();
        state.medium_width = active;
        self.state.set(state);
        self.apply();
    }

    fn set_compact_width(&self, active: bool) {
        let mut state = self.state.get();
        state.compact_width = active;
        self.state.set(state);
        self.apply();
    }

    fn set_device_selected(&self, selected: bool) {
        let mut state = self.state.get();
        state.outer_show_content = selected;
        self.state.set(state);
        self.apply();
    }

    fn follow_selection(
        &self,
        previous: Option<balun::domain::DeviceId>,
        current: Option<balun::domain::DeviceId>,
    ) {
        self.state
            .set(self.state.get().after_selection(previous, current));
        self.apply();
    }

    fn show_channels(&self) {
        let mut state = self.state.get();
        state.outer_show_content = true;
        state.inner_show_content = false;
        self.state.set(state);
        self.apply();
    }

    fn player_navigation(&self) -> PlayerNavigation {
        PlayerNavigation {
            state: Rc::downgrade(&self.state),
            inner: self.inner.downgrade(),
        }
    }

    fn set_fullscreen(&self, fullscreen: bool) {
        let mut state = self.state.get();
        if fullscreen && !state.fullscreen {
            // Retain the exact navigation pages visible when the compositor
            // confirms entry. Snapshot changes may still replace the outer
            // preference while fullscreen, and will be applied on exit.
            state.outer_show_content = self.outer.shows_content();
            state.inner_show_content = self.inner.shows_content();
            state.outer_content_can_pop = self.outer_content.can_pop();
            state.inner_content_can_pop = self.inner_content.can_pop();
        }
        state.fullscreen = fullscreen;
        self.state.set(state);
        if let Some(player_view) = self.player_view.upgrade() {
            player_view.apply_fullscreen_presentation(fullscreen);
        }
        self.apply();
    }

    fn is_fullscreen(&self) -> bool {
        self.state.get().fullscreen
    }

    fn devices_presented(&self) -> bool {
        self.state.get().decision().devices_presented()
    }

    fn apply(&self) {
        let decision = self.state.get().decision();
        self.outer.set_collapsed(decision.outer_collapsed);
        self.inner.set_collapsed(decision.inner_collapsed);
        self.outer.set_show_content(decision.outer_show_content);
        self.inner.set_show_content(decision.inner_show_content);
        self.outer_content
            .set_can_pop(decision.outer_content_can_pop);
        self.inner_content
            .set_can_pop(decision.inner_content_can_pop);
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum WindowKeyAction {
    ToggleFullscreen,
    ExitFullscreen,
    FocusSearch,
    RefreshDevices,
    Ignore,
}

fn window_key_action(
    key: gtk::gdk::Key,
    modifiers: gtk::gdk::ModifierType,
    fullscreen: bool,
    dialog_open: bool,
    platform: Platform,
) -> WindowKeyAction {
    use gtk::gdk::{Key, ModifierType};

    // AdwDialogs live inside the window tree and let unhandled keys bubble
    // here; window shortcuts must not act behind a modal.
    if dialog_open {
        return WindowKeyAction::Ignore;
    }

    // Filter out ambient lock/legacy modifier bits (Caps Lock, Num Lock, etc.)
    // and accept only the exact modifiers each binding names.
    let significant = modifiers
        & (ModifierType::SHIFT_MASK
            | ModifierType::CONTROL_MASK
            | ModifierType::ALT_MASK
            | ModifierType::SUPER_MASK
            | ModifierType::HYPER_MASK
            | ModifierType::META_MASK);

    if significant.is_empty() {
        if key == Key::F11 {
            return WindowKeyAction::ToggleFullscreen;
        }
        if key == Key::Escape && fullscreen {
            return WindowKeyAction::ExitFullscreen;
        }
        if key == Key::F5 {
            return WindowKeyAction::RefreshDevices;
        }
    } else if significant == platform.command_modifier() {
        if key == Key::f || key == Key::F {
            return WindowKeyAction::FocusSearch;
        }
        if key == Key::r || key == Key::R {
            return WindowKeyAction::RefreshDevices;
        }
        if platform == Platform::MacOs
            && [Key::Return, Key::KP_Enter, Key::ISO_Enter].contains(&key)
        {
            return WindowKeyAction::ToggleFullscreen;
        }
    } else if platform == Platform::MacOs
        && significant == ModifierType::CONTROL_MASK | ModifierType::META_MASK
        && (key == Key::f || key == Key::F)
    {
        // macOS's own Enter Full Screen shortcut, Control+Command+F.
        return WindowKeyAction::ToggleFullscreen;
    }

    WindowKeyAction::Ignore
}

const fn shortcut_target_available(visible: bool, sensitive: bool) -> bool {
    visible && sensitive
}

const fn refresh_shortcut_available(
    visible: bool,
    sensitive: bool,
    devices_presented: bool,
) -> bool {
    shortcut_target_available(visible, sensitive) && devices_presented
}

/// Build Balun's single application window.
pub(crate) fn build(
    application: &adw::Application,
    controller: ControllerRuntime,
    playback: Result<PlaybackRuntime, PlaybackInitializationError>,
    settings: SettingsSession,
    shutdown_failed: Rc<Cell<bool>>,
) -> adw::ApplicationWindow {
    let navigation = balun::localization::controls::NavigationLabels::current();
    let settings = Rc::new(settings);
    let window_state = settings.window();
    let device_sidebar = device_sidebar::build();
    let channel_sidebar = channel_sidebar::build();
    let player_view = Rc::new(player_view::build(playback));
    player_view.connect_stop_control();
    player_view.connect_audio_controls();
    player_view.connect_session_state();

    let device_page = adw::NavigationPage::new(device_sidebar.root(), &navigation.devices);
    let channel_page = adw::NavigationPage::new(channel_sidebar.root(), &navigation.channels);
    let player_page = adw::NavigationPage::new(player_view.root(), &navigation.live_tv);

    let channel_and_player = adw::NavigationSplitView::builder()
        .sidebar(&channel_page)
        .content(&player_page)
        .min_sidebar_width(CHANNEL_SIDEBAR_MIN_WIDTH)
        .max_sidebar_width(CHANNEL_SIDEBAR_MAX_WIDTH)
        .sidebar_width_fraction(0.30)
        .sidebar_width_unit(adw::LengthUnit::Sp)
        .build();
    let channel_and_player_page =
        adw::NavigationPage::new(&channel_and_player, &navigation.channels_and_live_tv);

    let device_and_content = adw::NavigationSplitView::builder()
        .sidebar(&device_page)
        .content(&channel_and_player_page)
        .min_sidebar_width(DEVICE_SIDEBAR_MIN_WIDTH)
        .max_sidebar_width(DEVICE_SIDEBAR_MAX_WIDTH)
        .sidebar_width_fraction(0.18)
        .sidebar_width_unit(adw::LengthUnit::Sp)
        .build();

    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&device_and_content));
    connect_settings_notice(&settings, &toasts);
    let window = adw::ApplicationWindow::builder()
        .application(application)
        .title("Balun")
        .default_width(i32::try_from(window_state.width()).unwrap_or(i32::MAX))
        .default_height(i32::try_from(window_state.height()).unwrap_or(i32::MAX))
        .content(&toasts)
        .build();
    if window_state.maximized() {
        window.maximize();
    }
    player_view.connect_idle_inhibition(&window);
    let layout = ResponsiveLayout::new(
        &device_and_content,
        &channel_and_player_page,
        &channel_and_player,
        &player_page,
        &player_view,
    );

    let medium_breakpoint = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        COLLAPSE_DEVICE_SIDEBAR_AT,
        adw::LengthUnit::Sp,
    ));
    {
        let layout = layout.clone();
        medium_breakpoint.connect_apply(move |_| layout.set_medium_width(true));
    }
    {
        let layout = layout.clone();
        medium_breakpoint.connect_unapply(move |_| layout.set_medium_width(false));
    }
    window.add_breakpoint(medium_breakpoint);

    let compact_breakpoint = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        COLLAPSE_CHANNEL_SIDEBAR_AT,
        adw::LengthUnit::Sp,
    ));
    {
        let layout = layout.clone();
        compact_breakpoint.connect_apply(move |_| layout.set_compact_width(true));
    }
    {
        let layout = layout.clone();
        compact_breakpoint.connect_unapply(move |_| layout.set_compact_width(false));
    }
    window.add_breakpoint(compact_breakpoint);

    let handle = controller.handle();
    let mut snapshots = handle.subscribe();
    let initial = Arc::clone(&snapshots.borrow_and_update());
    device_sidebar.apply_snapshot(&initial);
    channel_sidebar.apply_snapshot(&initial);
    layout.set_device_selected(initial.selected_device().is_some());
    let accepted = Rc::new(RefCell::new(initial));
    let exact_tracker = Rc::new(RefCell::new(ExactTargetTracker::new()));
    let remembered = settings.remembered_targets();
    let rediscovery = Rc::new(RefCell::new(RediscoveryQueue::new(
        remembered.iter().filter_map(|target| match target {
            RememberedTarget::Address(address) => Some(*address),
            RememberedTarget::Hostname(_) => None,
        }),
    )));
    let wiring = Rc::new(RediscoveryWiring {
        settings: Rc::clone(&settings),
        exact_tracker: Rc::clone(&exact_tracker),
        rediscovery: Rc::clone(&rediscovery),
        hostnames: Rc::new(RefCell::new(HostnameProbes::default())),
        controller: handle.clone(),
        accepted: Rc::clone(&accepted),
        toasts: toasts.downgrade(),
    });

    let subnet = Rc::new(SubnetSearch::default());
    connect_refresh(&device_sidebar, &handle, &accepted);
    connect_exact_discovery(&window, &device_sidebar, &handle, &exact_tracker, &wiring);
    connect_subnet_search(&window, &device_sidebar, &wiring, &subnet);
    connect_cancel_discovery(&device_sidebar, &handle, &wiring);
    connect_device_selection(&device_sidebar, &handle, &accepted, &player_view, &layout);
    connect_lineup_reload(&channel_sidebar, &handle, &accepted, &player_view);
    connect_device_menu(&device_sidebar, &wiring);
    connect_channel_activation(
        &channel_sidebar,
        &handle,
        &player_view,
        layout.player_navigation(),
        &accepted,
    );
    connect_channel_steps(
        application,
        &window,
        &channel_sidebar,
        &handle,
        &player_view,
        layout.player_navigation(),
        &accepted,
    );
    connect_window_shortcuts(
        &window,
        &player_view,
        &layout,
        Some(device_sidebar.refresh_button().clone()),
        Some(channel_sidebar.search_entry().clone()),
    );
    #[cfg(target_os = "android")]
    let back_layout = layout.clone();
    spawn_snapshot_reducer(
        snapshots,
        Rc::clone(&accepted),
        device_sidebar,
        channel_sidebar,
        layout,
        Rc::downgrade(&player_view),
        SnapshotReactions {
            rediscovery: Rc::clone(&wiring),
            subnet: Rc::clone(&subnet),
        },
    );
    // One bounded local discovery runs at launch so the sidebar fills without
    // a click; nothing rescans on its own afterwards. The remembered queue is
    // told to await that operation before any name is resolved, so a name
    // that resolves before the Refreshing snapshot lands cannot supersede it;
    // remembered addresses and names are probed once the lane settles, and a
    // remembered name is resolved again before it is probed. If the launch
    // refresh cannot be queued, the remembered probes start immediately.
    let launch_generation = accepted.borrow().discovery().generation();
    if handle
        .try_send(ControllerCommand::RefreshLocalDiscovery)
        .is_ok()
    {
        rediscovery.borrow_mut().await_operation(launch_generation);
    } else {
        advance_rediscovery(&wiring, accepted.borrow().discovery());
    }
    wiring
        .hostnames
        .borrow_mut()
        .unresolved
        .extend(remembered.into_iter().filter_map(|target| match target {
            RememberedTarget::Hostname(host) => Some(host),
            RememberedTarget::Address(_) => None,
        }));
    submit_unresolved_hostnames(&wiring);
    #[cfg(target_os = "android")]
    connect_back(&window, &back_layout);
    #[cfg(target_os = "android")]
    add_stop_playback_action(&window, &player_view);
    connect_joined_shutdown(&window, controller, player_view, settings, shutdown_failed);

    window
}

/// Set while the app's Quit closes the window, so its request is not a Back press.
#[cfg(target_os = "android")]
static QUITTING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Close `window` for the app's Quit. GTK emits the close request inside
/// `close()`, so the flag covers that request alone: if an open dialog takes
/// it instead, the next Back still steps back.
#[cfg(target_os = "android")]
pub(crate) fn close_to_quit(window: &gtk::Window) {
    QUITTING.store(true, std::sync::atomic::Ordering::Relaxed);
    window.close();
    QUITTING.store(false, std::sync::atomic::Ordering::Relaxed);
}

/// GTK turns Android's Back into a request to close the window. Close a menu,
/// leave fullscreen or go back a page first; libadwaita has already closed any
/// dialog. Runs before the shutdown handler, so connect it earlier.
#[cfg(target_os = "android")]
fn connect_back(window: &adw::ApplicationWindow, layout: &ResponsiveLayout) {
    let layout = layout.clone();
    window.connect_close_request(move |window| {
        // An insensitive window is already shutting down.
        if !window.is_sensitive() || QUITTING.load(std::sync::atomic::Ordering::Relaxed) {
            return gtk::glib::Propagation::Proceed;
        }
        if let Some(popover) = open_popover(window.upcast_ref()) {
            popover.popdown();
        } else if window.is_fullscreen() {
            window.unfullscreen();
        } else if let Some(previous) = layout.state.get().previous_page() {
            layout.state.set(previous);
            layout.apply();
        } else {
            return gtk::glib::Propagation::Proceed;
        }
        gtk::glib::Propagation::Stop
    });
}

/// The first open popover under `widget`. Popovers are children of the widget
/// they point at, and Back reaches only the window.
#[cfg(target_os = "android")]
fn open_popover(widget: &gtk::Widget) -> Option<gtk::Popover> {
    let mut child = widget.first_child();
    while let Some(widget) = child {
        if widget.is_visible() {
            if let Some(popover) = widget.downcast_ref::<gtk::Popover>() {
                return Some(popover.clone());
            }
            if let Some(popover) = open_popover(&widget) {
                return Some(popover);
            }
        }
        child = widget.next_sibling();
    }
    None
}

/// The action that Android's media controls stop playback with.
#[cfg(target_os = "android")]
fn add_stop_playback_action(
    window: &adw::ApplicationWindow,
    player_view: &Rc<player_view::PlayerView>,
) {
    let player_view = Rc::downgrade(player_view);
    window.add_action_entries([
        gtk::gio::ActionEntry::builder(crate::android::STOP_PLAYBACK)
            .activate(move |_: &adw::ApplicationWindow, _, _| {
                if let Some(player_view) = player_view.upgrade() {
                    let _ = player_view.stop();
                }
            })
            .build(),
    ]);
}

/// Show one toast when this session's preferences cannot be loaded or saved.
/// Console diagnostics alone are invisible in Windows GUI builds.
fn connect_settings_notice(settings: &SettingsSession, toasts: &adw::ToastOverlay) {
    let Some(unavailable) = settings.take_unavailable_notice() else {
        return;
    };
    let toasts = toasts.downgrade();
    gtk::glib::MainContext::default().spawn_local(async move {
        if unavailable.await
            && let Some(toasts) = toasts.upgrade()
        {
            toasts.add_toast(
                adw::Toast::builder()
                    .title(balun::localization::settings_unavailable_notice())
                    .use_markup(false)
                    .build(),
            );
        }
    });
}

fn connect_channel_activation(
    sidebar: &channel_sidebar::ChannelSidebar,
    controller: &ControllerHandle,
    player_view: &Rc<player_view::PlayerView>,
    navigation: PlayerNavigation,
    accepted: &Rc<RefCell<Arc<ApplicationSnapshot>>>,
) {
    let controller = controller.clone();
    let player_view = Rc::clone(player_view);
    let accepted = Rc::clone(accepted);
    sidebar.connect_channel_activated(move |selection| {
        // Name the device and channel from the accepted snapshot so progress
        // and failure copy can say which tuner and channel they mean.
        let context =
            player_view::TuneContext::from_snapshot(&accepted.borrow(), selection.channel_key());
        // Present the connecting, video, or failure state on compact layouts
        // instead of leaving the player hidden behind the channel list.
        navigation.show_player();
        player_view.activate_channel(&controller, selection, context);
    });
}

/// Channel up/down: each step moves the channel list's highlight at once,
/// and the player tunes only the channel the steps stop on.
fn connect_channel_steps(
    application: &adw::Application,
    window: &adw::ApplicationWindow,
    sidebar: &channel_sidebar::ChannelSidebar,
    controller: &ControllerHandle,
    player_view: &Rc<player_view::PlayerView>,
    navigation: PlayerNavigation,
    accepted: &Rc<RefCell<Arc<ApplicationSnapshot>>>,
) {
    // Like a click on a row, a stepped-to channel presents the player on
    // compact layouts once the steps settle, whether it is tuned or kept.
    player_view.connect_channel_step_settled(move || navigation.show_player());
    for step in [ChannelStep::Next, ChannelStep::Previous] {
        let action = sidebar.step_action(step);
        let window_weak = window.downgrade();
        let sidebar = sidebar.clone();
        let controller = controller.clone();
        let player_view = Rc::downgrade(player_view);
        let accepted = Rc::clone(accepted);
        action.connect_activate(move |_, _| {
            // Window shortcuts never act behind an open dialog.
            if window_weak
                .upgrade()
                .is_none_or(|window| window.visible_dialog().is_some())
            {
                return;
            }
            let Some(player_view) = player_view.upgrade() else {
                return;
            };
            let Some(selection) = sidebar.step_selection(step) else {
                return;
            };
            let context = player_view::TuneContext::from_snapshot(
                &accepted.borrow(),
                selection.channel_key(),
            );
            player_view.step_channel(&controller, selection, context);
        });
        window.add_action(action);
        application.set_accels_for_action(
            &format!("win.{}", step.action_name()),
            step.accelerators(Platform::CURRENT),
        );
    }
}

fn connect_window_shortcuts(
    window: &adw::ApplicationWindow,
    player_view: &Rc<player_view::PlayerView>,
    layout: &ResponsiveLayout,
    refresh_button: Option<gtk::Button>,
    search_entry: Option<gtk::SearchEntry>,
) {
    let window_weak = window.downgrade();
    player_view.fullscreen_button().connect_clicked(move |_| {
        let Some(window) = window_weak.upgrade() else {
            return;
        };
        if window.is_fullscreen() {
            window.unfullscreen();
        } else {
            window.fullscreen();
        }
    });

    let previous_focus: Rc<RefCell<Option<gtk::glib::WeakRef<gtk::Widget>>>> =
        Rc::new(RefCell::new(None));
    let previous_focus_for_keys = Rc::clone(&previous_focus);

    let key_controller = gtk::EventControllerKey::new();
    key_controller.set_propagation_phase(gtk::PropagationPhase::Bubble);
    let window_weak = window.downgrade();
    let layout_for_keys = layout.clone();
    key_controller.connect_key_pressed(move |_, key, _keycode, modifiers| {
        let Some(window) = window_weak.upgrade() else {
            return gtk::glib::Propagation::Proceed;
        };
        let dialog_open = window.visible_dialog().is_some();
        match window_key_action(
            key,
            modifiers,
            window.is_fullscreen(),
            dialog_open,
            Platform::CURRENT,
        ) {
            WindowKeyAction::ToggleFullscreen => {
                if window.is_fullscreen() {
                    window.unfullscreen();
                } else {
                    window.fullscreen();
                }
                gtk::glib::Propagation::Stop
            }
            WindowKeyAction::ExitFullscreen => {
                window.unfullscreen();
                gtk::glib::Propagation::Stop
            }
            WindowKeyAction::FocusSearch => {
                let Some(search_entry) = search_entry.as_ref() else {
                    return gtk::glib::Propagation::Stop;
                };
                if !shortcut_target_available(
                    search_entry.is_visible(),
                    search_entry.is_sensitive(),
                ) {
                    return gtk::glib::Propagation::Stop;
                }
                if window.is_fullscreen() {
                    previous_focus_for_keys
                        .replace(Some(search_entry.upcast_ref::<gtk::Widget>().downgrade()));
                    window.unfullscreen();
                }
                layout_for_keys.show_channels();
                let _ = search_entry.grab_focus();
                gtk::glib::Propagation::Stop
            }
            WindowKeyAction::RefreshDevices => {
                if let Some(refresh_button) = refresh_button.as_ref()
                    && refresh_shortcut_available(
                        refresh_button.is_visible(),
                        refresh_button.is_sensitive(),
                        layout_for_keys.devices_presented(),
                    )
                {
                    refresh_button.emit_clicked();
                }
                gtk::glib::Propagation::Stop
            }
            WindowKeyAction::Ignore => gtk::glib::Propagation::Proceed,
        }
    });
    window.add_controller(key_controller);
    let confirmed_layout = layout.clone();
    let player_view = Rc::downgrade(player_view);
    window.connect_fullscreened_notify(move |window| {
        let fullscreen = window.is_fullscreen();
        let entering = fullscreen && !confirmed_layout.is_fullscreen();
        let leaving = !fullscreen && confirmed_layout.is_fullscreen();
        if entering {
            previous_focus.replace(
                gtk::prelude::GtkWindowExt::focus(window).map(|widget| widget.downgrade()),
            );
        }
        confirmed_layout.set_fullscreen(fullscreen);
        if entering {
            if let Some(player_view) = player_view.upgrade() {
                let _ = player_view.fullscreen_button().grab_focus();
            }
        } else if leaving
            && let Some(widget) = previous_focus
                .borrow_mut()
                .take()
                .and_then(|focus| focus.upgrade())
        {
            let _ = widget.grab_focus();
        }
    });

    // Initialize copy/layout from the actual window property, not a request.
    layout.set_fullscreen(window.is_fullscreen());
}

fn connect_refresh(
    sidebar: &device_sidebar::DeviceSidebar,
    controller: &ControllerHandle,
    accepted: &Rc<RefCell<Arc<ApplicationSnapshot>>>,
) {
    let controller = controller.clone();
    let accepted = Rc::clone(accepted);
    let cancel_discovery_button = sidebar.cancel_discovery_button().clone();
    let exact_discovery_button = sidebar.exact_discovery_button().clone();
    let subnet_search_button = sidebar.subnet_search_button().clone();
    sidebar.refresh_button().connect_clicked(move |button| {
        // Close the tiny interval before the Refreshing snapshot arrives so a
        // fast double-click cannot enqueue redundant supersessions. Local,
        // exact, and subnet discovery share one supersedable lane, so every
        // start control closes together; the next snapshot reopens them.
        button.set_sensitive(false);
        exact_discovery_button.set_sensitive(false);
        subnet_search_button.set_sensitive(false);
        match controller.try_send(ControllerCommand::RefreshLocalDiscovery) {
            Ok(()) => {
                cancel_discovery_button.set_visible(true);
                cancel_discovery_button.set_sensitive(true);
            }
            Err(_) => {
                button.set_sensitive(true);
                exact_discovery_button.set_sensitive(true);
                subnet_search_button
                    .set_sensitive(device_sidebar::subnet_search_sensitive(&accepted.borrow()));
            }
        }
    });
}

/// The subnet flow's main-context state: whether a dialog is open, the
/// confirmation that an observation change must invalidate, and a confirmed
/// search sent to the controller but not yet seen admitted.
#[derive(Default)]
struct SubnetSearch {
    dialog_open: Cell<bool>,
    confirmation: RefCell<Option<Rc<PendingConfirmation>>>,
    sent: Cell<Option<SentSearch>>,
}

/// A confirmed search handed to the controller: its subnet, the discovery
/// generation published before it was sent, and the observation generation
/// it was confirmed under.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct SentSearch {
    prefix: TypedSubnetScope,
    discovery: OperationGeneration,
    observation: ObservationGeneration,
}

/// What became of a sent search.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SentOutcome {
    /// The controller admitted it; its subnet is worth remembering.
    Admitted(TypedSubnetScope),
    /// Observation left the confirmed generation before admission was seen.
    Expired,
    /// The controller refused it and published why.
    Refused,
}

/// Settle `sent` against a newer publication, or `None` while undecided.
/// A later subnet state other than a refusal comes only from an admitted
/// search, even when publications coalesced past its start; otherwise a
/// later observation generation voids it, and a refusal is its outcome.
fn settle_sent(sent: SentSearch, snapshot: &ApplicationSnapshot) -> Option<SentOutcome> {
    let discovery = snapshot.discovery();
    let later = snapshot.discovery_generation() > sent.discovery
        && discovery.kind() == DiscoveryKind::Subnet;
    let refused = matches!(
        discovery.status(),
        DiscoveryStatus::Failed(
            DiscoveryFailure::SubnetUnavailable | DiscoveryFailure::SubnetConfirmationStale,
        )
    );
    if later && !refused {
        return Some(SentOutcome::Admitted(sent.prefix));
    }
    if !snapshot.observation().is_ready_for(sent.observation) {
        return Some(SentOutcome::Expired);
    }
    later.then_some(SentOutcome::Refused)
}

impl SubnetSearch {
    /// Invalidate and close an open confirmation whose generation is no
    /// longer the healthy one; returns whether one was closed.
    fn observe(&self, snapshot: &ApplicationSnapshot) -> bool {
        let stale = self
            .confirmation
            .borrow()
            .as_ref()
            .is_some_and(|pending| !pending.observe(snapshot.observation()));
        if stale {
            // Release the borrow first: closing runs the dialog's `closed`
            // handler, which clears this slot too.
            let pending = self.confirmation.borrow_mut().take();
            if let Some(pending) = pending {
                pending.close();
            }
        }
        stale
    }

    /// Settle a sent search once a publication decides it.
    fn settle(&self, snapshot: &ApplicationSnapshot) -> Option<SentOutcome> {
        let outcome = settle_sent(self.sent.get()?, snapshot)?;
        self.sent.set(None);
        Some(outcome)
    }
}

/// Subnet search: enter a subnet, then confirm its exact scope and budget
/// under the observation generation current when the confirmation opens.
/// The entered text is remembered as a convenience; it never authorizes.
fn connect_subnet_search(
    window: &adw::ApplicationWindow,
    sidebar: &device_sidebar::DeviceSidebar,
    wiring: &Rc<RediscoveryWiring>,
    subnet: &Rc<SubnetSearch>,
) {
    let window = window.downgrade();
    let wiring = Rc::clone(wiring);
    let subnet = Rc::clone(subnet);
    let buttons = SubnetButtons {
        subnet: sidebar.subnet_search_button().clone(),
        exact: sidebar.exact_discovery_button().clone(),
        refresh: sidebar.refresh_button().clone(),
        cancel: sidebar.cancel_discovery_button().clone(),
    };
    sidebar.subnet_search_button().connect_clicked(move |_| {
        if subnet.dialog_open.replace(true) {
            return;
        }
        let Some(parent) = window.upgrade() else {
            subnet.dialog_open.set(false);
            return;
        };
        let confirm = {
            let wiring = Rc::clone(&wiring);
            let subnet = Rc::clone(&subnet);
            let buttons = buttons.clone();
            let parent = parent.downgrade();
            move |scope: TypedSubnetScope| {
                let Some(parent) = parent.upgrade() else {
                    return;
                };
                present_subnet_confirmation(&parent, scope, &wiring, &subnet, &buttons);
            }
        };
        let forget = {
            let wiring = Rc::clone(&wiring);
            move || wiring.forget_subnet()
        };
        let closed = {
            let subnet = Rc::clone(&subnet);
            move || subnet.dialog_open.set(false)
        };
        subnet_search_dialog::present_entry(
            &parent,
            wiring.settings.subnet_prefix(),
            confirm,
            forget,
            closed,
        );
    });
}

#[derive(Clone)]
struct SubnetButtons {
    subnet: gtk::Button,
    exact: gtk::Button,
    refresh: gtk::Button,
    cancel: gtk::Button,
}

/// Open the confirmation only while a healthy baseline is published, bound
/// to that generation; the controller still checks it at admission.
fn present_subnet_confirmation(
    parent: &adw::ApplicationWindow,
    scope: TypedSubnetScope,
    wiring: &Rc<RediscoveryWiring>,
    subnet: &Rc<SubnetSearch>,
    buttons: &SubnetButtons,
) {
    let Some(generation) = wiring.accepted.borrow().observation().generation() else {
        wiring.toast(&balun::localization::subnet_search::SubnetEntryLabels::current().unavailable);
        return;
    };
    subnet.dialog_open.set(true);
    let controller = wiring.controller.clone();
    let toasts = Rc::clone(wiring);
    let buttons = buttons.clone();
    let sending = Rc::clone(subnet);
    let closed = Rc::clone(subnet);
    let pending = subnet_search_dialog::present_confirmation(
        parent,
        scope,
        generation,
        move |consent| {
            // One lane: close every start control until the next snapshot.
            buttons.subnet.set_sensitive(false);
            buttons.exact.set_sensitive(false);
            buttons.refresh.set_sensitive(false);
            let notices = SubnetNotices::current();
            let discovery = toasts.accepted.borrow().discovery_generation();
            if controller.try_search_subnet(consent).is_ok() {
                // The subnet is remembered once the search is seen admitted.
                sending.sent.set(Some(SentSearch {
                    prefix: scope,
                    discovery,
                    observation: generation,
                }));
                buttons.cancel.set_visible(true);
                buttons.cancel.set_sensitive(true);
                toasts.toast(&notices.searching);
            } else {
                buttons.exact.set_sensitive(true);
                buttons.refresh.set_sensitive(true);
                buttons
                    .subnet
                    .set_sensitive(device_sidebar::subnet_search_sensitive(
                        &toasts.accepted.borrow(),
                    ));
                toasts.toast(&notices.busy);
            }
        },
        move || {
            closed.confirmation.borrow_mut().take();
            closed.dialog_open.set(false);
        },
    );
    *subnet.confirmation.borrow_mut() = Some(pending);
}

fn connect_exact_discovery(
    window: &adw::ApplicationWindow,
    sidebar: &device_sidebar::DeviceSidebar,
    controller: &ControllerHandle,
    exact_tracker: &Rc<RefCell<ExactTargetTracker>>,
    wiring: &Rc<RediscoveryWiring>,
) {
    let controller = controller.clone();
    let exact_tracker = Rc::clone(exact_tracker);
    let wiring = Rc::clone(wiring);
    let cancel_discovery_button = sidebar.cancel_discovery_button().clone();
    let dialog_open = Rc::new(Cell::new(false));
    let refresh_button = sidebar.refresh_button().clone();
    let subnet_search_button = sidebar.subnet_search_button().clone();
    let window = window.downgrade();

    sidebar
        .exact_discovery_button()
        .connect_clicked(move |button| {
            if dialog_open.replace(true) {
                return;
            }
            let Some(window) = window.upgrade() else {
                dialog_open.set(false);
                return;
            };

            let admitted_controller = controller.clone();
            let admitted_tracker = Rc::clone(&exact_tracker);
            let admitted_wiring = Rc::clone(&wiring);
            let admitted_cancel_button = cancel_discovery_button.clone();
            let admitted_exact_button = button.clone();
            let admitted_refresh_button = refresh_button.clone();
            let admitted_subnet_button = subnet_search_button.clone();
            let closed_dialog_open = Rc::clone(&dialog_open);
            exact_discovery_dialog::present(
                &window,
                move |entry| {
                    let target = match entry {
                        DiscoveryEntry::Address(target) => target,
                        DiscoveryEntry::Hostname(host) => {
                            // A name is resolved on the controller runtime and
                            // its addresses join the paced probe queue.
                            resolve_hostname_into_queue(Rc::clone(&admitted_wiring), host);
                            return;
                        }
                    };
                    // Local, exact, and subnet discovery share one
                    // supersedable lane. Disable every start action before
                    // the Refreshing publication closes the small
                    // re-admission interval.
                    admitted_exact_button.set_sensitive(false);
                    admitted_refresh_button.set_sensitive(false);
                    admitted_subnet_button.set_sensitive(false);
                    match admitted_controller.try_discover_exact(target) {
                        Ok(ticket) => {
                            // Remember the address only once this search
                            // reports a valid reply from it.
                            admitted_tracker.borrow_mut().admit(target, ticket);
                            admitted_cancel_button.set_visible(true);
                            admitted_cancel_button.set_sensitive(true);
                            admitted_wiring.toast(&FindNotices::current().searching);
                        }
                        Err(_) => {
                            admitted_exact_button.set_sensitive(true);
                            admitted_refresh_button.set_sensitive(true);
                            admitted_subnet_button.set_sensitive(
                                device_sidebar::subnet_search_sensitive(
                                    &admitted_wiring.accepted.borrow(),
                                ),
                            );
                            admitted_wiring.toast(&FindNotices::current().busy_address);
                        }
                    }
                },
                move || closed_dialog_open.set(false),
            );
        });
}

fn connect_cancel_discovery(
    sidebar: &device_sidebar::DeviceSidebar,
    controller: &ControllerHandle,
    wiring: &Rc<RediscoveryWiring>,
) {
    let controller = controller.clone();
    let wiring = Rc::clone(wiring);
    sidebar
        .cancel_discovery_button()
        .connect_clicked(move |button| {
            button.set_sensitive(false);
            // Stop also drains any launch probes still waiting for the lane,
            // including remembered names not yet handed to the controller.
            wiring.rediscovery.borrow_mut().cancel();
            {
                let mut hostnames = wiring.hostnames.borrow_mut();
                hostnames.unresolved.clear();
                // Lookups already admitted are invalidated too.
                hostnames.epoch += 1;
            }
            if controller
                .try_send(ControllerCommand::CancelDiscovery)
                .is_err()
            {
                button.set_sensitive(true);
            }
        });
}

fn connect_device_selection(
    sidebar: &device_sidebar::DeviceSidebar,
    controller: &ControllerHandle,
    accepted: &Rc<RefCell<Arc<ApplicationSnapshot>>>,
    player_view: &Rc<player_view::PlayerView>,
    layout: &ResponsiveLayout,
) {
    let applying_snapshot = sidebar.snapshot_application_flag();
    let accepted = Rc::clone(accepted);
    let controller = controller.clone();
    let selection = sidebar.selection().clone();
    let accepted_for_activated = Rc::clone(&accepted);
    let layout_for_activated = layout.clone();
    sidebar.connect_device_activated(move |position| {
        let target_device = selection
            .item(position)
            .and_then(|item| item.downcast::<DeviceRowObject>().ok())
            .and_then(|row| row.device_id());
        let authoritative = accepted_for_activated.borrow().selected_device();
        if target_device.is_some() && target_device == authoritative {
            // The row activated is already the admitted, authoritative device.
            // Selection change notification will not fire, so restore the
            // channel lineup view directly.
            layout_for_activated.set_device_selected(true);
            layout_for_activated.show_channels();
        } else {
            // Selecting a different device triggers selection-notify, which
            // gates channel navigation on controller admission.
            selection.set_selected(position);
        }
    });
    let player_view = Rc::downgrade(player_view);
    let layout_for_notify = layout.clone();
    sidebar
        .selection()
        .connect_selected_notify(move |selection| {
            if applying_snapshot.get() {
                return;
            }

            let selected_device = selection
                .selected_item()
                .and_then(|item| item.downcast::<DeviceRowObject>().ok())
                .and_then(|row| row.device_id());
            let authoritative_device = accepted.borrow().selected_device();
            // Every user-originated change is a superseding intent. In
            // particular, returning to the last published selection must not
            // be suppressed: a different selection command can still be
            // queued or in flight on the controller thread.
            let command = selection_command(selected_device);
            match controller.try_send(command) {
                Ok(()) => {
                    // Release the old tuner immediately after the superseding
                    // intent is admitted; do not wait for a lineup worker to
                    // cancel and publish the next selection generation.
                    if let Some(player_view) = player_view.upgrade() {
                        let _ = player_view.stop();
                    }
                    if selected_device.is_some() {
                        layout_for_notify.set_device_selected(true);
                        layout_for_notify.show_channels();
                    }
                }
                Err(_) => {
                    restore_device_selection(selection, authoritative_device, &applying_snapshot);
                }
            }
        });
}

/// Reload the selected tuner directly, including an exact-address-only tuner
/// that local broadcast discovery cannot reach. Admission releases playback
/// before the replacement lineup is fetched.
fn connect_lineup_reload(
    sidebar: &channel_sidebar::ChannelSidebar,
    controller: &ControllerHandle,
    accepted: &Rc<RefCell<Arc<ApplicationSnapshot>>>,
    player_view: &Rc<player_view::PlayerView>,
) {
    let controller = controller.clone();
    let accepted = Rc::clone(accepted);
    let player_view = Rc::downgrade(player_view);
    sidebar.reload_button().connect_clicked(move |button| {
        let Some(device) = accepted.borrow().selected_device() else {
            return;
        };
        button.set_sensitive(false);
        if controller
            .try_send(ControllerCommand::SelectDevice(device))
            .is_ok()
        {
            if let Some(player_view) = player_view.upgrade() {
                let _ = player_view.stop();
            }
        } else {
            button.set_sensitive(true);
        }
    });
}

fn selection_command(selected_device: Option<balun::domain::DeviceId>) -> ControllerCommand {
    selected_device.map_or(
        ControllerCommand::ClearSelection,
        ControllerCommand::SelectDevice,
    )
}

fn restore_device_selection(
    selection: &gtk::SingleSelection,
    device_id: Option<balun::domain::DeviceId>,
    applying_snapshot: &Rc<Cell<bool>>,
) {
    let selected_position = device_id.and_then(|device_id| {
        let model = selection.model()?;
        (0..model.n_items()).find(|position| {
            model
                .item(*position)
                .and_then(|item| item.downcast::<DeviceRowObject>().ok())
                .and_then(|row| row.device_id())
                == Some(device_id)
        })
    });
    let previous = applying_snapshot.replace(true);
    selection.set_selected(selected_position.unwrap_or(gtk::INVALID_LIST_POSITION));
    applying_snapshot.set(previous);
}

/// Main-context state the snapshot reducer needs to remember reachable
/// addresses and names and to pace queued probes.
struct RediscoveryWiring {
    settings: Rc<SettingsSession>,
    exact_tracker: Rc<RefCell<ExactTargetTracker>>,
    rediscovery: Rc<RefCell<RediscoveryQueue>>,
    hostnames: Rc<RefCell<HostnameProbes>>,
    controller: ControllerHandle,
    accepted: Rc<RefCell<Arc<ApplicationSnapshot>>>,
    toasts: gtk::glib::WeakRef<adw::ToastOverlay>,
}

/// Which queued addresses came from which user-entered hostname, so the
/// name (not its transient address) is remembered once one of them answers,
/// and every address a name resolved to this session, so a right-click on
/// the device it reached can forget the name.
#[derive(Default)]
struct HostnameProbes {
    /// Names admitted for resolution, including names remembered at launch.
    /// Forget revokes this authority even while a lookup is still in flight.
    rememberable: HashSet<HostnameTarget>,
    /// Remembered names not yet handed to the controller for resolution.
    /// The command queue is bounded, so they are submitted a few at a time
    /// and the remainder waits for the next accepted snapshot.
    unresolved: VecDeque<HostnameTarget>,
    /// Bumped by Stop. A lookup admitted under an older epoch discards
    /// its result, so no probe follows a cancellation.
    epoch: u64,
    resolved: HashSet<(ExactDiscoveryTarget, HostnameTarget)>,
}

impl HostnameProbes {
    /// Preserve a remembered name after transient resolver saturation, but
    /// never restore authority revoked by Stop or Forget while retrying.
    fn defer_busy(&mut self, host: HostnameTarget, epoch: u64) -> bool {
        if self.epoch != epoch || !self.rememberable.contains(&host) {
            return false;
        }
        if !self.unresolved.contains(&host) {
            self.unresolved.push_back(host);
        }
        true
    }
}

impl RediscoveryWiring {
    /// Remember an admitted search's subnet as editable text for the next.
    fn remember_subnet(&self, prefix: TypedSubnetScope) {
        if let Some(pending_save) = self.settings.set_subnet_prefix(Some(prefix)) {
            self.settings.save(pending_save);
        }
    }

    /// Forget the remembered subnet; it never held any authority.
    fn forget_subnet(&self) {
        let notices = SubnetNotices::current();
        match self.settings.set_subnet_prefix(None) {
            Some(pending_save) => {
                self.settings.save(pending_save);
                self.toast(&notices.forgotten);
            }
            None => self.toast(&notices.forgotten_session),
        }
    }

    fn remember(&self, target: RememberedTarget) {
        if let Some(pending_save) = self.settings.remember_target(target) {
            // The session's writer runs the flushing write off the main
            // context, one save at a time, so snapshot reduction never
            // stalls and no older document can land after this one.
            self.settings.save(pending_save);
        }
    }

    /// Every address the listed device has been reached at, preferred
    /// first; empty once it is no longer listed.
    fn listed_addresses(&self, device_id: balun::domain::DeviceId) -> Vec<IpAddr> {
        self.accepted
            .borrow()
            .devices()
            .iter()
            .find(|device| device.device_id() == device_id)
            .map(device_addresses)
            .unwrap_or_default()
    }

    /// The remembered entries a device reached at `addresses` stands for.
    fn forgettable(&self, addresses: &[IpAddr]) -> Vec<RememberedTarget> {
        forgettable_targets(
            &self.settings.remembered_targets(),
            addresses,
            &self.hostnames.borrow().resolved,
        )
    }

    /// Remember a listed device's current address as a manual Find would,
    /// and say whether it was saved or kept for this session only, as Forget
    /// does. Discovery may have changed the device since its menu opened.
    fn remember_listed_device(&self, device_id: balun::domain::DeviceId) {
        let labels = RememberLabels::current();
        let addresses = self.listed_addresses(device_id);
        if !self.forgettable(&addresses).is_empty() {
            self.toast(&labels.remembered);
            return;
        }
        let Some(target) = rememberable_address(&addresses) else {
            self.toast(&labels.unavailable);
            return;
        };
        match self
            .settings
            .remember_target(RememberedTarget::Address(target))
        {
            Some(pending_save) => {
                self.settings.save(pending_save);
                self.toast(&labels.remembered);
            }
            None => self.toast(&labels.remembered_session),
        }
    }

    /// Drop remembered entries from the settings document and from the
    /// launch probe queue, so a probe still queued or in flight cannot
    /// remember them again. The writer logs a failed save, as it does for
    /// Remember, so the notice claims nothing about the file.
    fn forget(&self, targets: &[RememberedTarget]) {
        {
            let mut hostnames = self.hostnames.borrow_mut();
            let mut rediscovery = self.rediscovery.borrow_mut();
            for target in targets {
                match target {
                    RememberedTarget::Address(address) => rediscovery.forget(*address),
                    RememberedTarget::Hostname(host) => {
                        hostnames.rememberable.remove(host);
                        hostnames.unresolved.retain(|queued| queued != host);
                        for (address, _) in hostnames
                            .resolved
                            .iter()
                            .filter(|(_, resolved)| resolved == host)
                        {
                            rediscovery.forget(*address);
                        }
                    }
                }
            }
        }
        // Every entry is dropped; only the last staged document needs saving.
        let mut pending_save = None;
        for target in targets {
            if let Some(save) = self.settings.forget_target(target) {
                pending_save = Some(save);
            }
        }
        match pending_save {
            Some(pending_save) => {
                self.settings.save(pending_save);
                self.toast(&ForgetLabels::current().forgotten);
            }
            None => self.toast(&ForgetLabels::current().forgotten_session),
        }
    }

    fn toast(&self, text: &str) {
        if let Some(toasts) = self.toasts.upgrade() {
            toasts.add_toast(adw::Toast::builder().title(text).use_markup(false).build());
        }
    }
}

/// Offer to forget the remembered address or name behind a right-clicked
/// device row, confirmed first, or to remember a device that has none. The
/// row is unchanged either way.
fn connect_device_menu(sidebar: &device_sidebar::DeviceSidebar, wiring: &Rc<RediscoveryWiring>) {
    let selection = sidebar.selection().clone();
    let wiring = Rc::clone(wiring);
    sidebar.connect_device_context(move |position, row, x, y| {
        let Some(model_row) = selection.item(position).and_downcast::<DeviceRowObject>() else {
            return;
        };
        let Some(device_id) = model_row.device_id() else {
            return;
        };
        let addresses = wiring.listed_addresses(device_id);
        if addresses.is_empty() {
            return;
        }
        let targets = wiring.forgettable(&addresses);
        if !targets.is_empty() {
            let (parent, title, wiring) = (row.clone(), model_row.title(), Rc::clone(&wiring));
            present_device_menu(row, x, y, &ForgetLabels::current().menu, move || {
                present_forget_dialog(&parent, &title, targets.clone(), Rc::clone(&wiring));
            });
            return;
        }
        if rememberable_address(&addresses).is_none() {
            wiring.toast(&RememberLabels::current().unavailable);
            return;
        }
        let wiring = Rc::clone(&wiring);
        present_device_menu(row, x, y, &RememberLabels::current().menu, move || {
            wiring.remember_listed_device(device_id);
        });
    });
}

/// Every address a listed device has been reached at, preferred first.
fn device_addresses(device: &balun::controller::DeviceSummary) -> Vec<IpAddr> {
    let mut addresses = vec![device.preferred_locator().ip()];
    for locator in device.locators() {
        if !addresses.contains(&locator.ip()) {
            addresses.push(locator.ip());
        }
    }
    addresses
}

/// The remembered entries a device reached at `addresses` stands for: each
/// of those addresses and every name that resolved to one of them this
/// session.
fn forgettable_targets(
    remembered: &[RememberedTarget],
    addresses: &[IpAddr],
    resolved: &HashSet<(ExactDiscoveryTarget, HostnameTarget)>,
) -> Vec<RememberedTarget> {
    remembered
        .iter()
        .filter(|target| match target {
            RememberedTarget::Address(target) => addresses.contains(&target.ip_addr()),
            RememberedTarget::Hostname(host) => resolved
                .iter()
                .any(|(resolved, name)| addresses.contains(&resolved.ip_addr()) && name == host),
        })
        .cloned()
        .collect()
}

/// The address to remember for a device with no remembered entry: the first
/// of its addresses, preferred first, that Find device by address accepts.
fn rememberable_address(addresses: &[IpAddr]) -> Option<ExactDiscoveryTarget> {
    addresses
        .iter()
        .find_map(|address| ExactDiscoveryTarget::from_ip(*address).ok())
}

const FORGET_CANCEL_RESPONSE: &str = "cancel";
const FORGET_RESPONSE: &str = "forget";

/// Pop a one-item context menu at the click point; it unparents itself once
/// closed so a recycled row keeps nothing behind.
#[allow(clippy::cast_possible_truncation)]
fn present_device_menu(
    row: &gtk::Widget,
    x: f64,
    y: f64,
    label: &str,
    activate: impl Fn() + 'static,
) {
    let item = gtk::Button::builder()
        .label(label)
        .css_classes(["flat"])
        .build();
    let popover = gtk::Popover::builder()
        .child(&item)
        .has_arrow(false)
        .position(gtk::PositionType::Bottom)
        .build();
    popover.set_parent(row);
    popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(
        x.round() as i32,
        y.round() as i32,
        1,
        1,
    )));
    popover.connect_closed(|popover| {
        let popover = popover.clone();
        gtk::glib::idle_add_local_once(move || popover.unparent());
    });
    item.connect_clicked(move |button| {
        if let Some(popover) = button
            .ancestor(gtk::Popover::static_type())
            .and_downcast::<gtk::Popover>()
        {
            popover.popdown();
        }
        activate();
    });
    popover.popup();
}

/// Confirm before forgetting; Cancel is the default and closing declines.
fn present_forget_dialog(
    parent: &gtk::Widget,
    title: &str,
    targets: Vec<RememberedTarget>,
    wiring: Rc<RediscoveryWiring>,
) {
    let labels = ForgetLabels::current();
    let dialog = adw::AlertDialog::builder()
        .heading(&*labels.heading)
        .heading_use_markup(false)
        .body(&*forget_description(title))
        .body_use_markup(false)
        .close_response(FORGET_CANCEL_RESPONSE)
        .default_response(FORGET_CANCEL_RESPONSE)
        .build();
    dialog.add_response(FORGET_CANCEL_RESPONSE, &labels.cancel);
    dialog.add_response(FORGET_RESPONSE, &labels.forget);
    dialog.set_response_appearance(FORGET_RESPONSE, adw::ResponseAppearance::Destructive);
    dialog.connect_response(Some(FORGET_RESPONSE), move |_, _| wiring.forget(&targets));
    dialog.present(Some(parent));
}

/// Feed one discovery state to the probe queue: remember every admitted name
/// behind a successful address, then send the next target if the lane is idle.
/// Numeric launch targets are already remembered; resolved addresses must
/// never become new permanent targets.
fn advance_rediscovery(wiring: &Rc<RediscoveryWiring>, discovery: DiscoveryState) {
    submit_unresolved_hostnames(wiring);
    let step = wiring.rediscovery.borrow_mut().advance(discovery);
    if let Some(target) = step.reachable {
        let mut hosts = {
            let hostnames = wiring.hostnames.borrow();
            hostnames
                .resolved
                .iter()
                .filter(|(address, host)| {
                    *address == target && hostnames.rememberable.contains(host)
                })
                .map(|(_, host)| host.clone())
                .collect::<Vec<_>>()
        };
        hosts.sort();
        for host in hosts {
            wiring.remember(RememberedTarget::Hostname(host));
        }
    }
    if let Some(target) = step.send
        && wiring
            .controller
            .try_send(ControllerCommand::DiscoverExact(target))
            .is_err()
    {
        wiring.rediscovery.borrow_mut().send_failed(target);
    }
}

/// Resolve `host` on the controller runtime and queue its addresses. A
/// user-entered name is remembered only after one of them answers; a
/// remembered name is already known, so a failure only shows a notice.
fn resolve_hostname_into_queue(wiring: Rc<RediscoveryWiring>, host: HostnameTarget) {
    let receiver = match wiring.controller.try_resolve_hostname(host.clone()) {
        Ok(receiver) => receiver,
        Err(_) => {
            wiring.toast(&FindNotices::current().busy_name);
            return;
        }
    };
    await_resolution(wiring, host, receiver, false);
}

/// Hand remembered names to the controller until its command queue is full;
/// whatever remains is retried from the next accepted snapshot, so a long
/// remembered list never drops a name at launch.
fn submit_unresolved_hostnames(wiring: &Rc<RediscoveryWiring>) {
    loop {
        let Some(host) = wiring.hostnames.borrow_mut().unresolved.pop_front() else {
            return;
        };
        match wiring.controller.try_resolve_hostname(host.clone()) {
            Ok(receiver) => await_resolution(Rc::clone(wiring), host, receiver, true),
            Err(_) => {
                wiring.hostnames.borrow_mut().unresolved.push_front(host);
                return;
            }
        }
    }
}

fn await_resolution(
    wiring: Rc<RediscoveryWiring>,
    host: HostnameTarget,
    receiver: HostnameResolutionReceiver,
    retry_busy: bool,
) {
    wiring
        .hostnames
        .borrow_mut()
        .rememberable
        .insert(host.clone());
    let epoch = wiring.hostnames.borrow().epoch;
    gtk::glib::MainContext::default().spawn_local(async move {
        let outcome = receiver.receive().await;
        if wiring.hostnames.borrow().epoch != epoch
            || !wiring.hostnames.borrow().rememberable.contains(&host)
        {
            // Stop or Forget invalidated this lookup; its addresses are not probed.
            return;
        }
        match outcome {
            Err(HostnameResolutionError::Busy) if retry_busy => {
                // At most the bounded remembered list waits here. A busy
                // result must not immediately resubmit itself: OS workers
                // may stay stuck even after their async timeout expires.
                gtk::glib::timeout_future_seconds(1).await;
                let retry = wiring.hostnames.borrow_mut().defer_busy(host, epoch);
                if retry {
                    let discovery = wiring.accepted.borrow().discovery();
                    advance_rediscovery(&wiring, discovery);
                }
            }
            Ok(addresses) => {
                {
                    let mut hostnames = wiring.hostnames.borrow_mut();
                    for address in &addresses {
                        hostnames.resolved.insert((*address, host.clone()));
                    }
                }
                wiring.rediscovery.borrow_mut().enqueue(addresses);
                let discovery = wiring.accepted.borrow().discovery();
                advance_rediscovery(&wiring, discovery);
            }
            Err(error) => {
                wiring.toast(&device_dialogs::resolution_failure(error));
                // A finished resolution is the other moment queue capacity
                // becomes available, so take the same step as a success:
                // submit deferred names and resend a target whose send
                // failed once the lane is idle.
                let discovery = wiring.accepted.borrow().discovery();
                advance_rediscovery(&wiring, discovery);
            }
        }
    });
}

/// The toast for an exact-address search that settled without a reply.
fn exact_settlement_failure_toast(discovery: DiscoveryState) -> Option<Cow<'static, str>> {
    device_dialogs::find_failure(discovery.kind(), discovery.status())
}

/// Main-context reactions the reducer runs after accepting a snapshot.
struct SnapshotReactions {
    rediscovery: Rc<RediscoveryWiring>,
    subnet: Rc<SubnetSearch>,
}

fn spawn_snapshot_reducer(
    mut snapshots: tokio::sync::watch::Receiver<Arc<ApplicationSnapshot>>,
    accepted: Rc<RefCell<Arc<ApplicationSnapshot>>>,
    device_sidebar: device_sidebar::DeviceSidebar,
    channel_sidebar: channel_sidebar::ChannelSidebar,
    layout: ResponsiveLayout,
    player_view: Weak<player_view::PlayerView>,
    reactions: SnapshotReactions,
) {
    let SnapshotReactions {
        rediscovery,
        subnet,
    } = reactions;
    gtk::glib::MainContext::default().spawn_local(async move {
        while snapshots.changed().await.is_ok() {
            let candidate = Arc::clone(&snapshots.borrow_and_update());
            let (can_replace, selection_changed, previous_device) = {
                let current = accepted.borrow();
                (
                    candidate.can_replace(&current),
                    candidate.selection_generation() > current.selection_generation(),
                    current.selected_device(),
                )
            };
            if !can_replace {
                continue;
            }

            if selection_changed && let Some(player_view) = player_view.upgrade() {
                let _ = player_view.stop();
            }

            if selection_changed {
                layout.follow_selection(previous_device, candidate.selected_device());
            }

            // A confirmation shown under an earlier observation generation
            // closes before anything else can act on this publication.
            if subnet.observe(&candidate) {
                rediscovery.toast(&SubnetNotices::current().confirmation_expired);
            }
            match subnet.settle(&candidate) {
                Some(SentOutcome::Admitted(prefix)) => rediscovery.remember_subnet(prefix),
                Some(SentOutcome::Expired) => {
                    rediscovery.toast(&SubnetNotices::current().confirmation_expired);
                }
                Some(SentOutcome::Refused) | None => {}
            }
            device_sidebar.apply_snapshot(&candidate);
            channel_sidebar.apply_snapshot(&candidate);
            let discovery = candidate.discovery();
            let exact_searches = candidate.exact_searches();
            accepted.replace(candidate);

            let outcome = rediscovery
                .exact_tracker
                .borrow_mut()
                .observe(discovery, exact_searches);
            match outcome {
                ExactSearchOutcome::Pending => {}
                ExactSearchOutcome::Reachable(target) => {
                    rediscovery.remember(RememberedTarget::Address(target));
                    rediscovery.toast(&FindNotices::current().found);
                }
                ExactSearchOutcome::Settled => {
                    if let Some(copy) = exact_settlement_failure_toast(discovery) {
                        rediscovery.toast(&copy);
                    }
                }
                ExactSearchOutcome::Superseded => {
                    rediscovery.toast(&FindNotices::current().replaced);
                }
            }
            advance_rediscovery(&rediscovery, discovery);
        }

        // The controller watch can also close because its actor failed. Its
        // independent GStreamer owner must not keep a tuner open afterward.
        if let Some(player_view) = player_view.upgrade() {
            let _ = player_view.stop();
        }
    });
}

fn connect_joined_shutdown(
    window: &adw::ApplicationWindow,
    controller: ControllerRuntime,
    player_view: Rc<player_view::PlayerView>,
    settings: Rc<SettingsSession>,
    shutdown_failed: Rc<Cell<bool>>,
) {
    let controller = Rc::new(RefCell::new(Some(controller)));
    let player_view = Rc::new(RefCell::new(Some(player_view)));
    let shutdown_started = Rc::new(Cell::new(false));
    let shutdown_complete = Rc::new(Cell::new(false));

    let shut_down = Rc::new({
        let shutdown_complete = Rc::clone(&shutdown_complete);
        move |window: &adw::ApplicationWindow| {
            // Capture geometry while the window is still mapped and interactive.
            // The durable write queues on the settings writer behind any save
            // still in flight, so its file flushes never stall the main loop.
            if let Some(pending_save) = settings.stage_window(window) {
                settings.save(pending_save);
            }
            window.set_sensitive(false);
            let controller = controller.borrow_mut().take();
            let retained_player_view = player_view.borrow_mut().take();
            if let Some(controller) = &controller {
                controller.begin_shutdown();
            }
            if retained_player_view
                .as_ref()
                .is_some_and(|player_view| player_view.shut_down().is_err())
            {
                shutdown_failed.set(true);
                eprintln!("Balun playback shutdown failed");
            }

            let shutdown_complete = Rc::clone(&shutdown_complete);
            let shutdown_failed = Rc::clone(&shutdown_failed);
            let settings = Rc::clone(&settings);
            #[cfg(target_os = "android")]
            let application = window.application();
            let window = window.downgrade();
            gtk::glib::MainContext::default().spawn_local(async move {
                // Retain GTK and playback ownership on this local future while
                // only the controller join moves to the blocking worker. The
                // window waits at most two seconds for settings, then closes
                // after the controller join. Latest preferences may be unsaved.
                let _retained_player_view = retained_player_view;
                let worker = gtk::gio::spawn_blocking(move || {
                    controller.map_or(Ok(()), ControllerRuntime::join)
                });
                settings.close().await;
                match worker.await {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => {
                        shutdown_failed.set(true);
                        eprintln!("Balun controller shutdown failed: {error}");
                    }
                    Err(_) => {
                        shutdown_failed.set(true);
                        eprintln!("Balun controller shutdown worker panicked");
                    }
                }
                shutdown_complete.set(true);
                if let Some(window) = window.upgrade() {
                    window.close();
                }
                // GTK keeps an Android app running without windows.
                #[cfg(target_os = "android")]
                if let Some(application) = application {
                    application.quit();
                }
            });
        }
    });

    // Android finishes the activity itself when the user swipes Balun away or
    // closes its window. GTK then force-closes it without a close request.
    #[cfg(target_os = "android")]
    {
        let shut_down = Rc::clone(&shut_down);
        let shutdown_started = Rc::clone(&shutdown_started);
        let weak_window = window.downgrade();
        window.connect_local("force-close", false, move |_| {
            if let Some(window) = weak_window.upgrade()
                && !shutdown_started.replace(true)
            {
                shut_down(&window);
            }
            None
        });
    }

    window.connect_close_request(move |window| {
        if shutdown_complete.get() {
            return gtk::glib::Propagation::Proceed;
        }
        if !shutdown_started.replace(true) {
            shut_down(window);
        }
        gtk::glib::Propagation::Stop
    });
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::thread;
    use std::time::{Duration, Instant};

    use balun::controller::{
        DiscoveryFailure, DiscoveryFuture, DiscoveryService, DiscoveryStatus, SelectedLineupStatus,
    };
    use balun::discovery::{
        DiscoveryClient, DiscoveryError, DiscoveryMethod, DiscoveryObservation, DiscoveryReport,
        ExactDiscoveryTarget, ProbeConfig,
    };
    use balun::domain::DeviceId;
    use balun::hdhr::protocol::{
        DEVICE_TYPE_TUNER, DISCOVERY_UDP_PORT, FRAME_OVERHEAD, MAX_PACKET_SIZE, TAG_BASE_URL,
        TAG_DEVICE_ID, TAG_DEVICE_TYPE, TAG_LINEUP_URL, TAG_TUNER_COUNT, TYPE_DISCOVER_REPLY,
        TYPE_DISCOVER_REQUEST,
    };
    use tokio_util::sync::CancellationToken;

    use super::*;

    use balun::settings::{DEFAULT_WINDOW_HEIGHT, DEFAULT_WINDOW_WIDTH};

    struct PacketFreeDiscovery;

    impl DiscoveryService for PacketFreeDiscovery {
        fn discover_local(&self, _: CancellationToken) -> DiscoveryFuture {
            Box::pin(async { Ok(DiscoveryReport::default()) })
        }

        fn discover_exact(
            &self,
            _: ExactDiscoveryTarget,
            _: Option<DeviceId>,
            _: CancellationToken,
        ) -> DiscoveryFuture {
            Box::pin(async { Ok(DiscoveryReport::default()) })
        }
        fn discover_subnet(
            &self,
            _permit: balun::discovery::SubnetScanPermit,
            _cancellation: CancellationToken,
        ) -> balun::controller::SubnetDiscoveryFuture {
            Box::pin(std::future::ready(Err(DiscoveryFailure::SubnetUnavailable)))
        }
    }

    fn hostname_wiring(
        settings: Rc<SettingsSession>,
        names: &[HostnameTarget],
        addresses: &[ExactDiscoveryTarget],
    ) -> (ControllerRuntime, Rc<RediscoveryWiring>) {
        let controller = ControllerRuntime::start(PacketFreeDiscovery).unwrap();
        let handle = controller.handle();
        let initial = Arc::clone(&handle.subscribe().borrow());
        let mut hostnames = HostnameProbes::default();
        for name in names {
            hostnames.rememberable.insert(name.clone());
            for address in addresses {
                hostnames.resolved.insert((*address, name.clone()));
            }
        }
        let wiring = Rc::new(RediscoveryWiring {
            settings,
            exact_tracker: Rc::new(RefCell::new(ExactTargetTracker::new())),
            rediscovery: Rc::new(RefCell::new(RediscoveryQueue::new(
                addresses.iter().copied(),
            ))),
            hostnames: Rc::new(RefCell::new(hostnames)),
            controller: handle,
            accepted: Rc::new(RefCell::new(initial)),
            toasts: gtk::glib::WeakRef::new(),
        });
        (controller, wiring)
    }

    fn settle_hostname_probes(wiring: &Rc<RediscoveryWiring>, count: u64) {
        use balun::controller::OperationGeneration;
        advance_rediscovery(wiring, DiscoveryState::idle(OperationGeneration::new(0)));
        for generation in 1..=count {
            advance_rediscovery(
                wiring,
                DiscoveryState::ready_for(
                    OperationGeneration::new(generation),
                    DiscoveryKind::Exact,
                    1,
                ),
            );
        }
    }

    #[test]
    fn busy_remembered_names_survive_saturation_but_not_stop_or_forget() {
        let names: Vec<_> = (0..8)
            .map(|index| HostnameTarget::parse(&format!("tuner-{index}.example")).unwrap())
            .collect();
        let mut probes = HostnameProbes {
            rememberable: names.iter().cloned().collect(),
            ..HostnameProbes::default()
        };
        // The first four slots are occupied; every other remembered name
        // returns Busy. Repeated retry notifications must not duplicate it.
        for _ in 0..2 {
            for host in &names[4..] {
                assert!(probes.defer_busy(host.clone(), 0));
            }
        }
        assert_eq!(
            probes.unresolved.iter().collect::<Vec<_>>(),
            names[4..].iter().collect::<Vec<_>>()
        );
        probes.unresolved.clear();
        probes.rememberable.remove(&names[4]);
        assert!(!probes.defer_busy(names[4].clone(), 0));
        probes.epoch += 1;
        assert!(!probes.defer_busy(names[5].clone(), 0));
        assert!(probes.unresolved.is_empty());
    }

    #[test]
    fn hostname_rediscovery_and_multiple_replies_persist_only_names() {
        use balun::settings::{Settings, SettingsStore};
        for startup in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let store = SettingsStore::new(directory.path().join("settings"));
            let name = HostnameTarget::parse("tuner.example").unwrap();
            let addresses = [
                ExactDiscoveryTarget::parse("192.0.2.1").unwrap(),
                ExactDiscoveryTarget::parse("192.0.2.2").unwrap(),
            ];
            let mut initial = Settings::default();
            if startup {
                initial.remember_target(RememberedTarget::Hostname(name.clone()));
            }
            store.save(&initial).unwrap();
            gtk::glib::MainContext::new().block_on(async {
                let settings = Rc::new(SettingsSession::open_async(Some(store.clone())).await);
                let (_controller, wiring) =
                    hostname_wiring(settings.clone(), std::slice::from_ref(&name), &addresses);
                settle_hostname_probes(&wiring, 2);
                settings.close().await;
                assert_eq!(
                    store.load().unwrap().unwrap().remembered_targets(),
                    &[RememberedTarget::Hostname(name.clone())]
                );
            });
        }
    }

    #[test]
    fn aliases_sharing_an_address_are_both_remembered_and_forget_revokes_pending_names() {
        let settings = Rc::new(SettingsSession::open(None));
        let names = [
            HostnameTarget::parse("one.example").unwrap(),
            HostnameTarget::parse("two.example").unwrap(),
        ];
        let address = ExactDiscoveryTarget::parse("192.0.2.1").unwrap();
        let (_controller, wiring) = hostname_wiring(settings.clone(), &names, &[address]);
        settle_hostname_probes(&wiring, 1);
        assert_eq!(
            settings.remembered_targets(),
            names
                .iter()
                .cloned()
                .map(RememberedTarget::Hostname)
                .collect::<Vec<_>>()
        );
        wiring.forget(&[RememberedTarget::Hostname(names[0].clone())]);
        assert!(!wiring.hostnames.borrow().rememberable.contains(&names[0]));
        assert_eq!(
            settings.remembered_targets(),
            vec![RememberedTarget::Hostname(names[1].clone())]
        );
    }

    #[test]
    fn startup_resolution_does_not_evict_names_from_a_full_settings_document() {
        let settings = Rc::new(SettingsSession::open(None));
        let names = (0..balun::settings::MAX_REMEMBERED_TARGETS)
            .map(|i| HostnameTarget::parse(&format!("tuner-{i}.example")).unwrap())
            .collect::<Vec<_>>();
        for name in &names {
            let _ = settings.remember_target(RememberedTarget::Hostname(name.clone()));
        }
        let address = ExactDiscoveryTarget::parse("192.0.2.1").unwrap();
        let (_controller, wiring) = hostname_wiring(settings.clone(), &names[..1], &[address]);
        settle_hostname_probes(&wiring, 1);
        let remembered = settings.remembered_targets();
        assert_eq!(remembered.len(), names.len());
        assert!(
            names
                .iter()
                .all(|name| remembered.contains(&RememberedTarget::Hostname(name.clone())))
        );
    }

    #[test]
    fn forgettable_targets_match_the_address_and_the_names_resolved_to_it() {
        let address = ExactDiscoveryTarget::parse("192.0.2.20").expect("address");
        let other = ExactDiscoveryTarget::parse("192.0.2.21").expect("address");
        let name = HostnameTarget::parse("tuner.example").expect("name");
        let stale = HostnameTarget::parse("old.example").expect("name");
        let remembered = vec![
            RememberedTarget::Address(other),
            RememberedTarget::Address(address),
            RememberedTarget::Hostname(name.clone()),
            RememberedTarget::Hostname(stale.clone()),
        ];
        let resolved = HashSet::from([(address, name.clone()), (other, stale)]);

        assert_eq!(
            forgettable_targets(&remembered, &[address.ip_addr()], &resolved),
            vec![
                RememberedTarget::Address(address),
                RememberedTarget::Hostname(name),
            ]
        );
        assert_eq!(
            forgettable_targets(
                &remembered,
                &[other.ip_addr(), address.ip_addr()],
                &resolved
            ),
            remembered,
            "every address the device was reached at counts"
        );
        assert!(
            forgettable_targets(&remembered, &["192.0.2.99".parse().expect("ip")], &resolved)
                .is_empty()
        );
    }

    #[test]
    fn rememberable_address_is_the_first_one_find_by_address_accepts() {
        let pick = |addresses: &[&str]| {
            let addresses = addresses
                .iter()
                .map(|address| address.parse().expect("ip"))
                .collect::<Vec<IpAddr>>();
            rememberable_address(&addresses).map(|target| target.ip_addr().to_string())
        };
        // Local broadcast and typed-subnet devices answer at an IPv4 address.
        assert_eq!(pick(&["192.168.1.20"]).as_deref(), Some("192.168.1.20"));
        assert_eq!(pick(&["10.0.2.30"]).as_deref(), Some("10.0.2.30"));
        // Link-local IPv6 needs a scope that a remembered address cannot keep.
        assert_eq!(pick(&["fe80::20"]), None);
        assert_eq!(
            pick(&["fe80::20", "192.168.1.20"]).as_deref(),
            Some("192.168.1.20")
        );
        // Otherwise the preferred usable address wins, IPv6 included.
        assert_eq!(
            pick(&["fe80::20", "2001:db8::20", "192.168.1.20"]).as_deref(),
            Some("2001:db8::20")
        );
        assert_eq!(pick(&["127.0.0.1", "ff02::1", "::ffff:192.0.2.20"]), None);
        assert_eq!(pick(&[]), None);
    }

    #[test]
    fn remembering_a_device_offers_forget_and_forgetting_offers_remember_again() {
        use balun::controller::{DeviceSummary, SelectedLineupState, SnapshotRevision};
        use balun::domain::DeviceId;

        let device_id = DeviceId::new(0x105A_1232).unwrap();
        let listed = |locators: &[&str]| {
            let locators = locators
                .iter()
                .map(|locator| locator.parse().unwrap())
                .collect::<Vec<SocketAddr>>();
            let device = DeviceSummary::new(
                device_id,
                None,
                None,
                Some(2),
                locators[0],
                locators.clone(),
            )
            .unwrap();
            let generation = OperationGeneration::INITIAL;
            Arc::new(
                ApplicationSnapshot::new(
                    SnapshotRevision::new(1),
                    generation,
                    generation,
                    DiscoveryState::idle(generation),
                    [device],
                    None,
                    SelectedLineupState::unselected(generation),
                )
                .unwrap(),
            )
        };
        let remembered =
            RememberedTarget::Address(ExactDiscoveryTarget::parse("192.168.1.20").unwrap());
        let directory = tempfile::tempdir().unwrap();
        let store = balun::settings::SettingsStore::new(directory.path().join("settings"));
        gtk::glib::MainContext::new().block_on(async {
            let settings = Rc::new(SettingsSession::open_async(Some(store.clone())).await);
            let (_controller, wiring) = hostname_wiring(settings.clone(), &[], &[]);
            // Remember rechecks the device: gone, or left with only link-local IPv6.
            wiring.remember_listed_device(device_id);
            *wiring.accepted.borrow_mut() = listed(&["[fe80::20]:65001"]);
            wiring.remember_listed_device(device_id);
            assert!(settings.remembered_targets().is_empty());

            *wiring.accepted.borrow_mut() = listed(&["[fe80::20]:65001", "192.168.1.20:65001"]);
            let addresses = wiring.listed_addresses(device_id);
            assert!(
                wiring.forgettable(&addresses).is_empty(),
                "the menu offers Remember"
            );
            wiring.remember_listed_device(device_id);
            assert_eq!(
                wiring.forgettable(&addresses),
                std::slice::from_ref(&remembered)
            );
            settings.drain().await;
            assert_eq!(
                store.load().unwrap().unwrap().remembered_targets(),
                std::slice::from_ref(&remembered),
                "saved like a manual Find"
            );
            wiring.forget(&wiring.forgettable(&addresses));
            assert!(
                wiring.forgettable(&addresses).is_empty(),
                "the menu offers Remember again"
            );
            settings.close().await;
        });

        // Read-only settings keep the address for this session only.
        let settings = Rc::new(SettingsSession::open(None));
        let (_controller, wiring) = hostname_wiring(settings.clone(), &[], &[]);
        *wiring.accepted.borrow_mut() = listed(&["192.168.1.20:65001"]);
        wiring.remember_listed_device(device_id);
        assert_eq!(settings.remembered_targets(), [remembered]);
    }

    #[test]
    fn exact_address_settlement_has_bounded_failure_feedback() {
        let generation = balun::controller::OperationGeneration::new(2);
        assert_eq!(
            exact_settlement_failure_toast(DiscoveryState::exact_no_response(generation, 0))
                .as_deref(),
            Some("No valid HDHomeRun reply was received from the entered address.")
        );
        assert_eq!(
            exact_settlement_failure_toast(DiscoveryState::failed_for(
                generation,
                DiscoveryKind::Exact,
                DiscoveryFailure::Network,
            ))
            .as_deref(),
            Some("The exact-address device search failed.")
        );
        assert_eq!(
            exact_settlement_failure_toast(DiscoveryState::failed_for(
                generation,
                DiscoveryKind::Exact,
                DiscoveryFailure::ExactTargetLimitReached,
            ))
            .as_deref(),
            Some("The device address limit was reached for this session.")
        );
        assert_eq!(
            exact_settlement_failure_toast(DiscoveryState::idle_for(
                generation,
                DiscoveryKind::Exact,
            ))
            .as_deref(),
            Some("The exact-address device search was stopped.")
        );
        assert_eq!(
            exact_settlement_failure_toast(DiscoveryState::ready_for(
                generation,
                DiscoveryKind::Exact,
                0,
            )),
            None
        );
        assert_eq!(
            exact_settlement_failure_toast(DiscoveryState::ready_for(
                generation,
                DiscoveryKind::Local,
                0,
            ))
            .as_deref(),
            Some("The exact-address device search was replaced before it completed.")
        );
    }

    #[test]
    fn window_keyboard_contract_filters_modifiers_and_ambient_locks() {
        use gtk::gdk::{Key, ModifierType};

        for platform in [Platform::MacOs, Platform::Other] {
            let act = |key, modifiers, fullscreen| {
                window_key_action(key, modifiers, fullscreen, false, platform)
            };
            let command = platform.command_modifier();

            assert_eq!(
                act(Key::F11, ModifierType::empty(), false),
                WindowKeyAction::ToggleFullscreen
            );
            assert_eq!(
                act(Key::F11, ModifierType::LOCK_MASK, true),
                WindowKeyAction::ToggleFullscreen
            );
            let ambient_mod2 = ModifierType::from_bits_retain(1 << 4);
            assert_eq!(
                act(Key::F11, ambient_mod2, false),
                WindowKeyAction::ToggleFullscreen
            );
            assert_eq!(
                act(Key::Escape, ModifierType::empty(), true),
                WindowKeyAction::ExitFullscreen
            );
            assert_eq!(
                act(Key::Escape, ModifierType::LOCK_MASK, true),
                WindowKeyAction::ExitFullscreen
            );

            // F5 refreshes devices
            assert_eq!(
                act(Key::F5, ModifierType::empty(), false),
                WindowKeyAction::RefreshDevices
            );
            assert_eq!(
                act(Key::F5, ModifierType::LOCK_MASK, false),
                WindowKeyAction::RefreshDevices
            );

            // Command (macOS) or Control with F focuses search
            for key in [Key::f, Key::F] {
                assert_eq!(act(key, command, false), WindowKeyAction::FocusSearch);
            }
            assert_eq!(
                act(Key::f, command | ModifierType::LOCK_MASK, true),
                WindowKeyAction::FocusSearch
            );

            // Command (macOS) or Control with R refreshes devices
            for key in [Key::r, Key::R] {
                assert_eq!(act(key, command, false), WindowKeyAction::RefreshDevices);
            }
            assert_eq!(
                act(Key::r, command | ModifierType::LOCK_MASK, false),
                WindowKeyAction::RefreshDevices
            );

            // Modified F11, Escape, F5 are ignored
            for modifiers in [
                ModifierType::SHIFT_MASK,
                ModifierType::CONTROL_MASK,
                ModifierType::ALT_MASK,
                ModifierType::SUPER_MASK,
                ModifierType::HYPER_MASK,
                ModifierType::META_MASK,
            ] {
                assert_eq!(act(Key::F11, modifiers, false), WindowKeyAction::Ignore);
                assert_eq!(act(Key::Escape, modifiers, true), WindowKeyAction::Ignore);
                assert_eq!(act(Key::F5, modifiers, false), WindowKeyAction::Ignore);
            }

            // Additional modifiers with the command modifier are ignored
            assert_eq!(
                act(Key::f, command | ModifierType::SHIFT_MASK, false),
                WindowKeyAction::Ignore
            );
            assert_eq!(
                act(Key::r, command | ModifierType::ALT_MASK, false),
                WindowKeyAction::Ignore
            );

            assert_eq!(
                act(Key::Escape, ModifierType::empty(), false),
                WindowKeyAction::Ignore
            );
            assert_eq!(
                act(Key::F10, ModifierType::empty(), true),
                WindowKeyAction::Ignore
            );

            // Only the platform's command modifier binds search and refresh:
            // GTK reports Command as Meta, so Control alone does nothing on
            // macOS, and Meta alone does nothing elsewhere.
            let other = match platform {
                Platform::MacOs => ModifierType::CONTROL_MASK,
                Platform::Other => ModifierType::META_MASK,
            };
            assert_eq!(act(Key::f, other, false), WindowKeyAction::Ignore);
            assert_eq!(act(Key::r, other, false), WindowKeyAction::Ignore);
        }
    }

    #[test]
    fn macos_also_toggles_fullscreen_with_its_own_shortcuts() {
        use gtk::gdk::{Key, ModifierType};

        let control_command = ModifierType::CONTROL_MASK | ModifierType::META_MASK;
        for fullscreen in [false, true] {
            let macos = |key, modifiers| {
                window_key_action(key, modifiers, fullscreen, false, Platform::MacOs)
            };
            let other = |key, modifiers| {
                window_key_action(key, modifiers, fullscreen, false, Platform::Other)
            };
            // Control+Command+F, macOS's Enter Full Screen shortcut.
            for key in [Key::f, Key::F] {
                assert_eq!(
                    macos(key, control_command),
                    WindowKeyAction::ToggleFullscreen
                );
                assert_eq!(
                    macos(key, control_command | ModifierType::LOCK_MASK),
                    WindowKeyAction::ToggleFullscreen
                );
            }
            // Command+Return, from the main keyboard or the keypad.
            for key in [Key::Return, Key::KP_Enter, Key::ISO_Enter] {
                assert_eq!(
                    macos(key, ModifierType::META_MASK),
                    WindowKeyAction::ToggleFullscreen
                );
                assert_eq!(macos(key, ModifierType::empty()), WindowKeyAction::Ignore);
                assert_eq!(
                    macos(key, ModifierType::META_MASK | ModifierType::SHIFT_MASK),
                    WindowKeyAction::Ignore
                );
                assert_eq!(
                    macos(key, ModifierType::CONTROL_MASK),
                    WindowKeyAction::Ignore
                );
                // Elsewhere Return keeps its ordinary meaning.
                for modifiers in [
                    ModifierType::empty(),
                    ModifierType::CONTROL_MASK,
                    ModifierType::META_MASK,
                ] {
                    assert_eq!(other(key, modifiers), WindowKeyAction::Ignore);
                }
            }
            assert_eq!(
                macos(Key::f, control_command | ModifierType::SHIFT_MASK),
                WindowKeyAction::Ignore
            );
            assert_eq!(macos(Key::r, control_command), WindowKeyAction::Ignore);
            assert_eq!(other(Key::f, control_command), WindowKeyAction::Ignore);
        }
    }

    #[test]
    fn window_shortcuts_never_act_behind_an_open_dialog() {
        use gtk::gdk::{Key, ModifierType};

        for platform in [Platform::MacOs, Platform::Other] {
            let command = platform.command_modifier();
            let mut cases = vec![
                (Key::F11, ModifierType::empty(), false),
                (Key::F11, ModifierType::empty(), true),
                (Key::Escape, ModifierType::empty(), true),
                (Key::F5, ModifierType::empty(), false),
                (Key::f, command, false),
                (Key::r, command, true),
            ];
            if platform == Platform::MacOs {
                cases.push((Key::f, ModifierType::CONTROL_MASK | command, false));
                cases.push((Key::Return, command, true));
            }
            for (key, modifiers, fullscreen) in cases {
                assert_ne!(
                    window_key_action(key, modifiers, fullscreen, false, platform),
                    WindowKeyAction::Ignore
                );
                assert_eq!(
                    window_key_action(key, modifiers, fullscreen, true, platform),
                    WindowKeyAction::Ignore,
                    "{key:?} must not act behind a dialog on {platform:?}"
                );
            }
        }
    }

    #[test]
    fn shortcuts_only_activate_visible_sensitive_targets() {
        assert!(shortcut_target_available(true, true));
        assert!(!shortcut_target_available(false, true));
        assert!(!shortcut_target_available(true, false));
        assert!(!shortcut_target_available(false, false));

        assert!(refresh_shortcut_available(true, true, true));
        assert!(!refresh_shortcut_available(true, true, false));
        assert!(!refresh_shortcut_available(false, true, true));
        assert!(!refresh_shortcut_available(true, false, true));
    }

    #[test]
    fn refresh_page_availability_follows_responsive_navigation() {
        let mut state = ResponsiveLayoutState {
            medium_width: false,
            compact_width: false,
            fullscreen: false,
            outer_show_content: true,
            inner_show_content: true,
            outer_content_can_pop: true,
            inner_content_can_pop: true,
        };
        assert!(state.decision().devices_presented());
        state.medium_width = true;
        assert!(!state.decision().devices_presented());
        state.outer_show_content = false;
        assert!(state.decision().devices_presented());
        state.fullscreen = true;
        assert!(!state.decision().devices_presented());
    }

    #[test]
    fn android_back_steps_through_the_collapsed_pages() {
        let player = ResponsiveLayoutState {
            medium_width: false,
            compact_width: true,
            fullscreen: false,
            outer_show_content: true,
            inner_show_content: true,
            outer_content_can_pop: true,
            inner_content_can_pop: true,
        };
        let pages = |state: ResponsiveLayoutState| {
            std::iter::successors(Some(state), |state| state.previous_page())
                .map(|state| (state.outer_show_content, state.inner_show_content))
                .collect::<Vec<_>>()
        };
        // Player, channels, devices; then Back closes the window.
        assert_eq!(pages(player), [(true, true), (true, false), (false, false)]);
        // Channels and player share a page, and wide windows show everything.
        let medium = ResponsiveLayoutState {
            medium_width: true,
            compact_width: false,
            ..player
        };
        assert_eq!(pages(medium), [(true, true), (false, true)]);
        let wide = ResponsiveLayoutState {
            medium_width: false,
            ..medium
        };
        assert_eq!(pages(wide), [(true, true)]);
    }

    #[test]
    fn only_a_different_or_missing_device_changes_the_page() {
        let first = balun::domain::DeviceId::new(0x105A_1232);
        let second = balun::domain::DeviceId::new(0x105A_1243);
        assert!(first.is_ok() && second.is_ok());
        let (first, second) = (first.ok(), second.ok());
        let page_after = |shows_channels, previous, current| {
            let state = ResponsiveLayoutState {
                medium_width: true,
                compact_width: true,
                fullscreen: false,
                outer_show_content: shows_channels,
                inner_show_content: true,
                outer_content_can_pop: true,
                inner_content_can_pop: true,
            }
            .after_selection(previous, current);
            assert!(!state.inner_show_content);
            state.outer_show_content
        };

        // The same device again keeps whichever page the user is on.
        assert!(!page_after(false, first, first));
        assert!(page_after(true, first, first));
        // A different device shows its channels; losing it returns to Devices.
        assert!(page_after(false, None, first));
        assert!(page_after(false, first, second));
        assert!(!page_after(true, first, None));
        // Tapping a row whose device has just gone shows Channels, then
        // resolves to no device without any device having been accepted.
        assert!(!page_after(true, None, None));
    }

    #[test]
    fn compact_width_alone_collapses_both_sidebars() {
        let state = ResponsiveLayoutState {
            medium_width: false,
            compact_width: true,
            fullscreen: false,
            outer_show_content: false,
            inner_show_content: false,
            outer_content_can_pop: true,
            inner_content_can_pop: true,
        };
        let decision = state.decision();
        assert!(decision.outer_collapsed);
        assert!(decision.inner_collapsed);
        assert!(decision.devices_presented());
    }

    #[test]
    fn fullscreen_layout_forces_player_then_restores_responsive_preferences() {
        let mut state = ResponsiveLayoutState {
            medium_width: false,
            compact_width: false,
            fullscreen: false,
            outer_show_content: true,
            inner_show_content: false,
            outer_content_can_pop: true,
            inner_content_can_pop: true,
        };
        assert_eq!(
            state.decision(),
            ResponsiveLayoutDecision {
                outer_collapsed: false,
                inner_collapsed: false,
                outer_show_content: true,
                inner_show_content: false,
                outer_content_can_pop: true,
                inner_content_can_pop: true,
            }
        );

        state.medium_width = true;
        state.compact_width = true;
        assert_eq!(
            state.decision(),
            ResponsiveLayoutDecision {
                outer_collapsed: true,
                inner_collapsed: true,
                outer_show_content: true,
                inner_show_content: false,
                outer_content_can_pop: true,
                inner_content_can_pop: true,
            }
        );

        state.medium_width = false;
        state.compact_width = false;
        state.fullscreen = true;
        assert_eq!(
            state.decision(),
            ResponsiveLayoutDecision {
                outer_collapsed: true,
                inner_collapsed: true,
                outer_show_content: true,
                inner_show_content: true,
                outer_content_can_pop: false,
                inner_content_can_pop: false,
            }
        );

        // A selection clear while fullscreen is retained but cannot reveal a
        // sidebar until the compositor confirms exit.
        state.outer_show_content = false;
        assert!(state.decision().outer_show_content);
        state.fullscreen = false;
        assert_eq!(
            state.decision(),
            ResponsiveLayoutDecision {
                outer_collapsed: false,
                inner_collapsed: false,
                outer_show_content: false,
                inner_show_content: false,
                outer_content_can_pop: true,
                inner_content_can_pop: true,
            }
        );
    }

    /// Run through `scripts/test-desktop-lifecycle.sh`; ordinary unit jobs
    /// compile but skip this compositor-dependent Wayland contract.
    #[test]
    #[ignore = "requires the isolated Wayland compositor and D-Bus session supplied by scripts/test-desktop-lifecycle.sh"]
    fn wayland_fullscreen_round_trip_protects_and_restores_navigation() {
        assert_eq!(
            std::env::var("GDK_BACKEND").as_deref(),
            Ok("wayland"),
            "this smoke must exercise GTK's Wayland backend"
        );

        let application = adw::Application::builder()
            .application_id("io.github.jm2.Balun.FullscreenSmoke")
            .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
            .build();
        let completed = Rc::new(Cell::new(false));
        let failure = Rc::new(RefCell::new(None::<String>));
        let activated = Rc::new(Cell::new(false));

        {
            let completed = Rc::clone(&completed);
            let failure = Rc::clone(&failure);
            let activated = Rc::clone(&activated);
            application.connect_activate(move |application| {
                if activated.replace(true) {
                    return;
                }
                gtk::Settings::default()
                    .expect("fullscreen smoke requires display settings")
                    .set_gtk_enable_animations(false);

                let channel_focus = gtk::Button::with_label("Channels");
                let channel_page = adw::NavigationPage::new(&channel_focus, "Channels");
                let player_view = Rc::new(player_view::build(Err(
                    PlaybackInitializationError::InitializationFailed,
                )));
                let player_page = adw::NavigationPage::new(player_view.root(), "Live TV");
                let inner = adw::NavigationSplitView::builder()
                    .sidebar(&channel_page)
                    .content(&player_page)
                    .build();
                let outer_content =
                    adw::NavigationPage::new(&inner, "Channels and live TV");
                let device_page =
                    adw::NavigationPage::new(&gtk::Label::new(Some("Devices")), "Devices");
                let outer = adw::NavigationSplitView::builder()
                    .sidebar(&device_page)
                    .content(&outer_content)
                    .build();
                outer.set_show_content(true);
                inner.set_show_content(false);
                outer_content.set_can_pop(false);
                player_page.set_can_pop(true);

                let window = adw::ApplicationWindow::builder()
                    .application(application)
                    .title("Balun fullscreen round-trip proof")
                    .default_width(640)
                    .default_height(480)
                    .content(&outer)
                    .build();
                let layout = ResponsiveLayout::new(
                    &outer,
                    &outer_content,
                    &inner,
                    &player_page,
                    &player_view,
                );
                layout.set_compact_width(true);
                connect_window_shortcuts(&window, &player_view, &layout, None, None);

                let phase = Rc::new(Cell::new(0_u8));
                let start = {
                    let application = application.clone();
                    let failure = Rc::clone(&failure);
                    let phase = Rc::clone(&phase);
                    let layout = layout.clone();
                    let inner = inner.clone();
                    let channel_focus = channel_focus.clone();
                    let player_view = Rc::clone(&player_view);
                    let window = window.downgrade();
                    Rc::new(move || {
                        if phase.replace(1) != 0 {
                            return;
                        }
                        eprintln!("[balun] fullscreen smoke: prepare normal navigation");
                        let Some(window) = window.upgrade() else {
                            failure.replace(Some(
                                "fullscreen smoke window disappeared before entry".into(),
                            ));
                            application.quit();
                            return;
                        };
                        let navigation = layout.player_navigation();
                        navigation.show_player();
                        if !inner.shows_content() {
                            failure.replace(Some(
                                "compact channel activation did not present the player".into(),
                            ));
                            application.quit();
                            return;
                        }
                        layout.show_channels();
                        if inner.shows_content() {
                            failure.replace(Some(
                                "authoritative device selection did not restore Channels".into(),
                            ));
                            application.quit();
                            return;
                        }
                        navigation.show_player();
                        if !inner.shows_content() {
                            failure.replace(Some(
                                "activation after device selection did not restore the player"
                                    .into(),
                            ));
                            application.quit();
                            return;
                        }

                        // Exercise the same native property change emitted by
                        // Back/pop, then prove it updates the retained reducer
                        // preference before fullscreen forces the player.
                        inner.set_show_content(false);
                        layout.set_medium_width(false);
                        if inner.shows_content() || layout.state.get().inner_show_content {
                            failure.replace(Some(
                                "native Back/pop was not retained outside fullscreen".into(),
                            ));
                            application.quit();
                            return;
                        }
                        if !channel_focus.grab_focus()
                            || gtk::prelude::GtkWindowExt::focus(&window).as_ref()
                                != Some(channel_focus.upcast_ref())
                        {
                            failure.replace(Some(
                                "channel focus could not be established before fullscreen".into(),
                            ));
                            application.quit();
                            return;
                        }
                        player_view.fullscreen_button().emit_clicked();
                    }) as Rc<dyn Fn()>
                };

                {
                    let application = application.clone();
                    let completed = Rc::clone(&completed);
                    let failure = Rc::clone(&failure);
                    let phase = Rc::clone(&phase);
                    let start = Rc::clone(&start);
                    let layout = layout.clone();
                    let outer = outer.clone();
                    let outer_content = outer_content.clone();
                    let inner = inner.clone();
                    let player_page = player_page.clone();
                    let player_view = Rc::clone(&player_view);
                    let channel_focus = channel_focus.clone();
                    window.connect_fullscreened_notify(move |window| {
                        eprintln!(
                            "[balun] fullscreen smoke: notify phase={} fullscreen={}",
                            phase.get(),
                            window.is_fullscreen()
                        );
                        match (phase.get(), window.is_fullscreen()) {
                            (0, false) => {
                                let start = Rc::clone(&start);
                                gtk::glib::idle_add_local_once(move || start());
                            }
                            (1, true) => {
                                if !layout.is_fullscreen()
                                    || !outer.is_collapsed()
                                    || !inner.is_collapsed()
                                    || !outer.shows_content()
                                    || !inner.shows_content()
                                    || outer_content.can_pop()
                                    || player_page.can_pop()
                                    || gtk::prelude::GtkWindowExt::focus(window).as_ref()
                                        != Some(player_view.fullscreen_button().upcast_ref())
                                {
                                    failure.replace(Some(
                                        "confirmed fullscreen did not protect navigation and focus the exit control".into(),
                                    ));
                                    let application = application.clone();
                                    gtk::glib::idle_add_local_once(move || application.quit());
                                    return;
                                }
                                phase.set(2);
                                let fullscreen_button =
                                    player_view.fullscreen_button().clone();
                                gtk::glib::idle_add_local_once(move || {
                                    eprintln!(
                                        "[balun] fullscreen smoke: request confirmed exit"
                                    );
                                    fullscreen_button.emit_clicked();
                                });
                            }
                            (2, false) => {
                                // Still compact, so both sidebars stay collapsed.
                                if layout.is_fullscreen()
                                    || !outer.is_collapsed()
                                    || !outer.shows_content()
                                    || !inner.is_collapsed()
                                    || inner.shows_content()
                                    || outer_content.can_pop()
                                    || !player_page.can_pop()
                                    || gtk::prelude::GtkWindowExt::focus(window).as_ref()
                                        != Some(channel_focus.upcast_ref())
                                {
                                    failure.replace(Some(
                                        "fullscreen exit did not restore navigation and focus exactly".into(),
                                    ));
                                    let application = application.clone();
                                    gtk::glib::idle_add_local_once(move || application.quit());
                                    return;
                                }
                                phase.set(3);
                                completed.set(true);
                                let application = application.clone();
                                let window = window.downgrade();
                                gtk::glib::idle_add_local_once(move || {
                                    eprintln!(
                                        "[balun] fullscreen smoke: close after confirmed exit"
                                    );
                                    if let Some(window) = window.upgrade() {
                                        window.close();
                                    }
                                    gtk::glib::idle_add_local_once(move || application.quit());
                                });
                            }
                            _ => {}
                        }
                    });
                }

                {
                    let start = Rc::clone(&start);
                    let window_weak = window.downgrade();
                    window.connect_map(move |_| {
                        let start = Rc::clone(&start);
                        let window_weak = window_weak.clone();
                        gtk::glib::idle_add_local_once(move || {
                            let Some(window) = window_weak.upgrade() else {
                                return;
                            };
                            if window.is_fullscreen() {
                                // Normalize kiosk-style compositor policy
                                // before proving a complete enter/exit cycle.
                                window.unfullscreen();
                            } else {
                                start();
                            }
                        });
                    });
                }

                {
                    let application = application.clone();
                    let completed = Rc::clone(&completed);
                    let failure = Rc::clone(&failure);
                    gtk::glib::timeout_add_local_once(Duration::from_secs(10), move || {
                        if !completed.get() && failure.borrow().is_none() {
                            failure.replace(Some(
                                "Wayland compositor did not confirm the fullscreen round trip"
                                    .into(),
                            ));
                            application.quit();
                        }
                    });
                }

                window.present();
            });
        }

        let exit_code = application.run_with_args(&["balun-fullscreen-smoke"]);
        assert_eq!(exit_code, gtk::glib::ExitCode::SUCCESS);
        assert!(
            failure.borrow().is_none(),
            "{}",
            failure.borrow().as_deref().unwrap_or_default()
        );
        assert!(completed.get(), "fullscreen smoke did not complete");
    }

    /// The window's invalidation path, with the confirmation's real
    /// `closed` handler clearing the same slot while it closes the dialog.
    #[test]
    #[ignore = "requires the isolated display supplied by scripts/test-desktop-lifecycle.sh"]
    fn a_network_change_closes_the_open_subnet_confirmation_once() {
        use balun::discovery::{ObservationGeneration, ObservationState};

        adw::init().expect("initialize libadwaita for the subnet confirmation test");
        let window = adw::ApplicationWindow::builder()
            .default_width(640)
            .default_height(480)
            .build();
        window.present();
        let context = gtk::glib::MainContext::default();
        while context.pending() {
            context.iteration(false);
        }
        let subnet = Rc::new(SubnetSearch::default());
        subnet.dialog_open.set(true);
        let closed = Rc::clone(&subnet);
        let pending = subnet_search_dialog::present_confirmation(
            &window,
            "192.168.2.0/23".parse().unwrap(),
            ObservationGeneration::FIRST,
            |_| panic!("a closed confirmation cannot consent"),
            move || {
                closed.confirmation.borrow_mut().take();
                closed.dialog_open.set(false);
            },
        );
        *subnet.confirmation.borrow_mut() = Some(pending);

        let ready = ApplicationSnapshot::initial()
            .with_observation(ObservationState::Ready(ObservationGeneration::FIRST));
        assert!(
            !subnet.observe(&ready),
            "the shown generation is still live"
        );
        assert!(subnet.confirmation.borrow().is_some());
        assert!(
            subnet.observe(&ApplicationSnapshot::initial()),
            "a change closes it"
        );
        assert!(subnet.confirmation.borrow().is_none());
        assert!(!subnet.dialog_open.get());
        assert!(!subnet.observe(&ready), "nothing is left to close");
    }

    #[test]
    fn a_sent_subnet_search_is_remembered_only_once_seen_admitted() {
        use balun::controller::{DiscoveryState, SelectedLineupState, SnapshotRevision};
        use balun::discovery::ObservationState;

        let prefix: TypedSubnetScope = "192.168.2.0/23".parse().unwrap();
        let observation = ObservationGeneration::new(3).unwrap();
        let sent = SentSearch {
            prefix,
            discovery: OperationGeneration::new(4),
            observation,
        };
        let snapshot = |generation, discovery, state| {
            ApplicationSnapshot::new(
                SnapshotRevision::new(9),
                OperationGeneration::new(generation),
                OperationGeneration::INITIAL,
                discovery,
                [],
                None,
                SelectedLineupState::unselected(OperationGeneration::INITIAL),
            )
            .unwrap()
            .with_observation(state)
        };
        let ready = ObservationState::Ready(observation);
        let subnet = |generation, status: fn(OperationGeneration) -> DiscoveryState| {
            status(OperationGeneration::new(generation))
        };

        // Not yet processed: an earlier generation decides nothing.
        let earlier = snapshot(
            4,
            DiscoveryState::refreshing(OperationGeneration::new(4)),
            ready,
        );
        assert_eq!(settle_sent(sent, &earlier), None);
        // Only the sent search publishes a running subnet search later on.
        let running = snapshot(
            5,
            subnet(5, |generation| {
                DiscoveryState::refreshing_for(generation, DiscoveryKind::Subnet)
            }),
            ready,
        );
        assert_eq!(
            settle_sent(sent, &running),
            Some(SentOutcome::Admitted(prefix))
        );
        // A coalesced publication may show its outcome instead.
        let finished = snapshot(
            5,
            subnet(5, |generation| {
                DiscoveryState::ready_for(generation, DiscoveryKind::Subnet, 0)
            }),
            ready,
        );
        assert_eq!(
            settle_sent(sent, &finished),
            Some(SentOutcome::Admitted(prefix))
        );
        let refused = snapshot(
            5,
            subnet(5, |generation| {
                DiscoveryState::failed_for(
                    generation,
                    DiscoveryKind::Subnet,
                    DiscoveryFailure::SubnetConfirmationStale,
                )
            }),
            ready,
        );
        assert_eq!(settle_sent(sent, &refused), Some(SentOutcome::Refused));
        // A later observation generation voids it, even beside a running
        // probe that kept its own generation.
        let changed = ObservationState::Ready(ObservationGeneration::new(4).unwrap());
        let voided = snapshot(
            4,
            DiscoveryState::refreshing(OperationGeneration::new(4)),
            changed,
        );
        assert_eq!(settle_sent(sent, &voided), Some(SentOutcome::Expired));
        assert_eq!(
            settle_sent(sent, &snapshot(5, running.discovery(), changed)),
            Some(SentOutcome::Admitted(prefix)),
            "admission seen first wins"
        );
        // Coalesced past its start: the admitted search was revoked.
        let revoked = snapshot(
            6,
            subnet(6, |generation| {
                DiscoveryState::failed_for(
                    generation,
                    DiscoveryKind::Subnet,
                    DiscoveryFailure::NetworkChanged,
                )
            }),
            changed,
        );
        assert_eq!(
            settle_sent(sent, &revoked),
            Some(SentOutcome::Admitted(prefix))
        );
        // A refusal under a later observation generation reads as expired.
        assert_eq!(
            settle_sent(sent, &snapshot(5, refused.discovery(), changed)),
            Some(SentOutcome::Expired)
        );

        let flow = SubnetSearch::default();
        assert_eq!(flow.settle(&running), None, "nothing was sent");
        flow.sent.set(Some(sent));
        assert_eq!(flow.settle(&earlier), None);
        assert_eq!(flow.settle(&running), Some(SentOutcome::Admitted(prefix)));
        assert_eq!(flow.settle(&running), None, "settled once");
    }

    #[test]
    fn user_selection_changes_always_map_to_superseding_commands() {
        let device_id = balun::domain::DeviceId::new(0x105A_1232).unwrap();

        assert_eq!(
            selection_command(Some(device_id)),
            ControllerCommand::SelectDevice(device_id)
        );
        assert_eq!(selection_command(None), ControllerCommand::ClearSelection);
    }

    /// Checksum-valid synthetic identity of the loopback discovery responder.
    const WINDOW_SMOKE_DEVICE_ID: u32 = 0x105A_1232;
    /// Checksum-valid second synthetic identity for the device-change lane.
    const WINDOW_SMOKE_SECOND_DEVICE_ID: u32 = 0x205B_0144;
    /// Synthetic discovery source of the unreachable second device.
    const WINDOW_SMOKE_SECOND_SOURCE_PORT: u16 = 65_002;
    /// Bound for the whole phase-driven window release flow.
    const WINDOW_SMOKE_PHASE_BOUND: Duration = Duration::from_secs(45);
    /// Outer watchdog bound; the lifecycle script still enforces its own.
    const WINDOW_SMOKE_WATCHDOG: Duration = Duration::from_secs(50);

    fn window_smoke_device_id() -> DeviceId {
        DeviceId::new(WINDOW_SMOKE_DEVICE_ID)
            .expect("the loopback responder identity is checksum-valid")
    }

    fn window_smoke_second_device_id() -> DeviceId {
        DeviceId::new(WINDOW_SMOKE_SECOND_DEVICE_ID)
            .expect("the second synthetic identity is checksum-valid")
    }

    fn window_smoke_probe_config() -> ProbeConfig {
        ProbeConfig::new(1, Duration::from_millis(200), 16, 4)
            .expect("the fixed window-smoke probe budget is valid")
    }

    fn window_smoke_discovery_failure(error: DiscoveryError) -> DiscoveryFailure {
        match error {
            DiscoveryError::Interfaces(_) => DiscoveryFailure::InterfaceEnumeration,
            DiscoveryError::Io { .. } | DiscoveryError::ShortSend { .. } => {
                DiscoveryFailure::Network
            }
            DiscoveryError::InvalidEndpoint { .. }
            | DiscoveryError::Task(_)
            | DiscoveryError::Cancelled
            | DiscoveryError::Protocol(_) => DiscoveryFailure::Internal,
        }
    }

    fn window_smoke_second_observation() -> DiscoveryObservation {
        DiscoveryObservation {
            device_id: window_smoke_second_device_id(),
            source: SocketAddr::new(
                IpAddr::V4(Ipv4Addr::LOCALHOST),
                WINDOW_SMOKE_SECOND_SOURCE_PORT,
            ),
            method: DiscoveryMethod::Targeted,
            interface: None,
            device_types: vec![DEVICE_TYPE_TUNER],
            tuner_count: Some(1),
            advertised_base_url: None,
            advertised_lineup_url: None,
        }
    }

    /// Stateful discovery lane behind the window smoke: odd refreshes run the
    /// real targeted probe against the loopback responder and retain one
    /// hand-built observation for the second synthetic device; the second
    /// refresh reports the device gone (the mutation lane).
    struct WindowSmokeDiscovery {
        target: SocketAddr,
        refresh_calls: Arc<AtomicUsize>,
    }

    impl DiscoveryService for WindowSmokeDiscovery {
        fn discover_local(&self, cancellation: CancellationToken) -> DiscoveryFuture {
            let client = DiscoveryClient::new(window_smoke_probe_config());
            let target = self.target;
            let refresh_calls = Arc::clone(&self.refresh_calls);
            Box::pin(async move {
                let call = refresh_calls.fetch_add(1, Ordering::SeqCst) + 1;
                if call.is_multiple_of(2) {
                    return Ok::<_, DiscoveryFailure>(DiscoveryReport::default());
                }
                let mut report = client
                    .discover_target(target, None, &cancellation)
                    .await
                    .map_err(window_smoke_discovery_failure)?;
                report.observations.push(window_smoke_second_observation());
                Ok(report)
            })
        }

        fn discover_exact(
            &self,
            _target: ExactDiscoveryTarget,
            _expected_device: Option<DeviceId>,
            _cancellation: CancellationToken,
        ) -> DiscoveryFuture {
            // The window smoke never issues exact-address discovery; like the
            // packet-free application smoke, answer with an empty report.
            Box::pin(async { Ok::<_, DiscoveryFailure>(DiscoveryReport::default()) })
        }
        fn discover_subnet(
            &self,
            _permit: balun::discovery::SubnetScanPermit,
            _cancellation: CancellationToken,
        ) -> balun::controller::SubnetDiscoveryFuture {
            Box::pin(std::future::ready(Err(DiscoveryFailure::SubnetUnavailable)))
        }
    }

    /// Loopback UDP responder impersonating one HDHomeRun tuner on the fixed
    /// discovery port. It advertises production-shaped port-80 metadata URLs;
    /// nothing serves them, so a real selection settles `Unreachable` without
    /// ever contacting a tuner.
    struct WindowSmokeResponder {
        target: SocketAddr,
        stop: Arc<AtomicBool>,
        worker: Option<thread::JoinHandle<()>>,
    }

    impl WindowSmokeResponder {
        fn start() -> Self {
            let target = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), DISCOVERY_UDP_PORT);
            let socket = UdpSocket::bind(target).expect("bind the loopback discovery responder");
            let stop = Arc::new(AtomicBool::new(false));
            let reply = encode_window_smoke_discover_reply();
            let worker_stop = Arc::clone(&stop);
            let worker = thread::spawn(move || {
                let _ = socket.set_read_timeout(Some(Duration::from_millis(50)));
                let mut buffer = [0_u8; MAX_PACKET_SIZE];
                while !worker_stop.load(Ordering::Acquire) {
                    match socket.recv_from(&mut buffer) {
                        Ok((received, peer)) => {
                            if received >= 2
                                && u16::from_be_bytes([buffer[0], buffer[1]])
                                    == TYPE_DISCOVER_REQUEST
                            {
                                let _ = socket.send_to(&reply, peer);
                            }
                        }
                        Err(error)
                            if matches!(
                                error.kind(),
                                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                            ) => {}
                        Err(_) => return,
                    }
                }
            });
            Self {
                target,
                stop,
                worker: Some(worker),
            }
        }
    }

    impl Drop for WindowSmokeResponder {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
        }
    }

    fn encode_window_smoke_discover_reply() -> Vec<u8> {
        let mut payload = Vec::new();
        push_window_smoke_tlv(
            &mut payload,
            TAG_DEVICE_TYPE,
            &DEVICE_TYPE_TUNER.to_be_bytes(),
        );
        push_window_smoke_tlv(
            &mut payload,
            TAG_DEVICE_ID,
            &WINDOW_SMOKE_DEVICE_ID.to_be_bytes(),
        );
        push_window_smoke_tlv(&mut payload, TAG_TUNER_COUNT, &[2]);
        push_window_smoke_tlv(&mut payload, TAG_BASE_URL, b"http://127.0.0.1:80");
        push_window_smoke_tlv(
            &mut payload,
            TAG_LINEUP_URL,
            b"http://127.0.0.1:80/lineup.json",
        );

        let payload_length = u16::try_from(payload.len())
            .expect("the smoke discovery payload stays far below the u16 maximum");
        let mut frame = Vec::with_capacity(payload.len() + FRAME_OVERHEAD);
        frame.extend_from_slice(&TYPE_DISCOVER_REPLY.to_be_bytes());
        frame.extend_from_slice(&payload_length.to_be_bytes());
        frame.extend_from_slice(&payload);
        let crc = crc32fast::hash(&frame);
        frame.extend_from_slice(&crc.to_le_bytes());
        frame
    }

    fn push_window_smoke_tlv(payload: &mut Vec<u8>, tag: u8, value: &[u8]) {
        payload.push(tag);
        if value.len() < 0x80 {
            payload.push(value.len() as u8);
        } else {
            payload.push(0x80 | (value.len() & 0x7F) as u8);
            payload.push((value.len() >> 7) as u8);
        }
        payload.extend_from_slice(value);
    }

    fn device_row_position(selection: &gtk::SingleSelection, wanted: DeviceId) -> Option<u32> {
        let model = selection.model()?;
        (0..model.n_items()).find(|position| {
            model
                .item(*position)
                .and_then(|item| item.downcast::<DeviceRowObject>().ok())
                .and_then(|row| row.device_id())
                == Some(wanted)
        })
    }

    fn fail_window_smoke(
        failure: &Rc<RefCell<Option<String>>>,
        application: &adw::Application,
        text: String,
    ) {
        if failure.borrow().is_none() {
            failure.replace(Some(text));
        }
        application.quit();
    }

    /// Run through `scripts/test-desktop-lifecycle.sh`; ordinary unit jobs
    /// compile but skip this compositor-dependent Wayland contract.
    ///
    /// Crate-boundary note: the loopback fake *stream* device is a lib-test
    /// module, and the bin target enforces the production metadata-port
    /// policy whose loopback exemption compiles only into lib test builds, so
    /// this bin-side window proof cannot open a real tuner or host active
    /// playback. It instead drives the production window wiring end to end
    /// against the real controller and a real targeted discovery probe, and
    /// observes `PlayerView`'s own test-only stop counter directly: the
    /// sidebar-signal stop-on-admission for a user device change, the snapshot
    /// reducer's accepted-generation stop for the mutation that makes the
    /// selected device vanish, and the joined close shutdown of the controller
    /// and the playback session. The real-tuner release proofs for these same
    /// window stop paths (a live tuner observed `Closed` on device change,
    /// mutation, and close) live in `playback::fake_device_e2e`, and the
    /// sidebar admission stop itself is separately covered by the widget
    /// tests in this crate.
    #[test]
    #[ignore = "requires the isolated Wayland compositor and D-Bus session supplied by scripts/test-desktop-lifecycle.sh"]
    fn fake_device_window_releases_tuners_on_device_change_mutation_and_close() {
        assert_eq!(
            std::env::var("GDK_BACKEND").as_deref(),
            Ok("wayland"),
            "this smoke must exercise GTK's Wayland backend"
        );

        let responder = Rc::new(WindowSmokeResponder::start());
        let refresh_calls = Arc::new(AtomicUsize::new(0));
        let controller = ControllerRuntime::start(WindowSmokeDiscovery {
            target: responder.target,
            refresh_calls: Arc::clone(&refresh_calls),
        })
        .expect("start the window smoke controller against the loopback responder");

        let application = adw::Application::builder()
            .application_id("io.github.jm2.Balun.FakeDeviceWindowSmoke")
            .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
            .build();
        let completed = Rc::new(Cell::new(false));
        let failure = Rc::new(RefCell::new(None::<String>));
        let shutdown_failed = Rc::new(Cell::new(false));
        let setup = Rc::new(RefCell::new(Some((Rc::clone(&responder), controller))));
        let activated = Rc::new(Cell::new(false));

        {
            let completed = Rc::clone(&completed);
            let failure = Rc::clone(&failure);
            let shutdown_failed = Rc::clone(&shutdown_failed);
            let setup = Rc::clone(&setup);
            let activated = Rc::clone(&activated);
            application.connect_activate(move |application| {
                if activated.replace(true) {
                    return;
                }
                gtk::Settings::default()
                    .expect("window release smoke requires display settings")
                    .set_gtk_enable_animations(false);

                let Some((_responder, controller)) = setup.borrow_mut().take() else {
                    fail_window_smoke(
                        &failure,
                        application,
                        "the window release smoke lost its controller setup".into(),
                    );
                    return;
                };
                let playback = match PlaybackRuntime::initialize() {
                    Ok(playback) => playback,
                    Err(_) => {
                        fail_window_smoke(
                            &failure,
                            application,
                            "the lifecycle harness must provide the playback runtime".into(),
                        );
                        return;
                    }
                };
                if !playback.capabilities().is_foundation_ready() {
                    fail_window_smoke(
                        &failure,
                        application,
                        "the lifecycle harness must install the complete playback foundation"
                            .into(),
                    );
                    return;
                }

                // Mirror build()'s production wiring while retaining the
                // panes the phase driver must reach as a user would.
                let device_sidebar = device_sidebar::build();
                let channel_sidebar = channel_sidebar::build();
                let player_view = Rc::new(player_view::build(Ok(playback)));
                player_view.connect_stop_control();
                player_view.connect_audio_controls();
                player_view.connect_session_state();

                let device_page = adw::NavigationPage::new(device_sidebar.root(), "Devices");
                let channel_page = adw::NavigationPage::new(channel_sidebar.root(), "Channels");
                let player_page = adw::NavigationPage::new(player_view.root(), "Live TV");
                let channel_and_player = adw::NavigationSplitView::builder()
                    .sidebar(&channel_page)
                    .content(&player_page)
                    .min_sidebar_width(CHANNEL_SIDEBAR_MIN_WIDTH)
                    .max_sidebar_width(CHANNEL_SIDEBAR_MAX_WIDTH)
                    .sidebar_width_fraction(0.30)
                    .sidebar_width_unit(adw::LengthUnit::Sp)
                    .build();
                let channel_and_player_page =
                    adw::NavigationPage::new(&channel_and_player, "Channels and live TV");
                let device_and_content = adw::NavigationSplitView::builder()
                    .sidebar(&device_page)
                    .content(&channel_and_player_page)
                    .min_sidebar_width(DEVICE_SIDEBAR_MIN_WIDTH)
                    .max_sidebar_width(DEVICE_SIDEBAR_MAX_WIDTH)
                    .sidebar_width_fraction(0.18)
                    .sidebar_width_unit(adw::LengthUnit::Sp)
                    .build();
                let window = adw::ApplicationWindow::builder()
                    .application(application)
                    .title("Balun")
                    .default_width(i32::try_from(DEFAULT_WINDOW_WIDTH).expect("fits i32"))
                    .default_height(i32::try_from(DEFAULT_WINDOW_HEIGHT).expect("fits i32"))
                    .content(&device_and_content)
                    .build();
                let layout = ResponsiveLayout::new(
                    &device_and_content,
                    &channel_and_player_page,
                    &channel_and_player,
                    &player_page,
                    &player_view,
                );
                let medium_breakpoint = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
                    adw::BreakpointConditionLengthType::MaxWidth,
                    COLLAPSE_DEVICE_SIDEBAR_AT,
                    adw::LengthUnit::Sp,
                ));
                {
                    let layout = layout.clone();
                    medium_breakpoint.connect_apply(move |_| layout.set_medium_width(true));
                }
                {
                    let layout = layout.clone();
                    medium_breakpoint.connect_unapply(move |_| layout.set_medium_width(false));
                }
                window.add_breakpoint(medium_breakpoint);
                let compact_breakpoint =
                    adw::Breakpoint::new(adw::BreakpointCondition::new_length(
                        adw::BreakpointConditionLengthType::MaxWidth,
                        COLLAPSE_CHANNEL_SIDEBAR_AT,
                        adw::LengthUnit::Sp,
                    ));
                {
                    let layout = layout.clone();
                    compact_breakpoint.connect_apply(move |_| layout.set_compact_width(true));
                }
                {
                    let layout = layout.clone();
                    compact_breakpoint.connect_unapply(move |_| {
                        layout.set_compact_width(false);
                    });
                }
                window.add_breakpoint(compact_breakpoint);

                let handle = controller.handle();
                let mut reducer_snapshots = handle.subscribe();
                let initial = Arc::clone(&reducer_snapshots.borrow_and_update());
                device_sidebar.apply_snapshot(&initial);
                channel_sidebar.apply_snapshot(&initial);
                layout.set_device_selected(initial.selected_device().is_some());
                let accepted = Rc::new(RefCell::new(initial));
                let poll_snapshots = handle.subscribe();
                let settings = Rc::new(SettingsSession::open(None));
                let exact_tracker = Rc::new(RefCell::new(ExactTargetTracker::new()));
                let rediscovery = Rc::new(RefCell::new(RediscoveryQueue::new([])));
                let toasts = adw::ToastOverlay::new();
                let wiring = Rc::new(RediscoveryWiring {
                    settings: Rc::clone(&settings),
                    exact_tracker: Rc::clone(&exact_tracker),
                    rediscovery: Rc::clone(&rediscovery),
                    hostnames: Rc::new(RefCell::new(HostnameProbes::default())),
                    controller: handle.clone(),
                    accepted: Rc::clone(&accepted),
                    toasts: toasts.downgrade(),
                });

                connect_refresh(&device_sidebar, &handle, &accepted);
                connect_exact_discovery(&window, &device_sidebar, &handle, &exact_tracker, &wiring);
                connect_cancel_discovery(&device_sidebar, &handle, &wiring);
                connect_device_selection(
                    &device_sidebar,
                    &handle,
                    &accepted,
                    &player_view,
                    &layout,
                );
                connect_channel_activation(
                    &channel_sidebar,
                    &handle,
                    &player_view,
                    layout.player_navigation(),
                    &accepted,
                );
                connect_lineup_reload(&channel_sidebar, &handle, &accepted, &player_view);
                let reload_button = channel_sidebar.reload_button().clone();
                connect_window_shortcuts(
                    &window,
                    &player_view,
                    &layout,
                    Some(device_sidebar.refresh_button().clone()),
                    Some(channel_sidebar.search_entry().clone()),
                );
                spawn_snapshot_reducer(
                    reducer_snapshots,
                    Rc::clone(&accepted),
                    device_sidebar.clone(),
                    channel_sidebar,
                    layout,
                    Rc::downgrade(&player_view),
                    SnapshotReactions {
                        rediscovery: Rc::clone(&wiring),
                        subnet: Rc::default(),
                    },
                );
                connect_joined_shutdown(
                    &window,
                    controller,
                    Rc::clone(&player_view),
                    settings,
                    Rc::clone(&shutdown_failed),
                );

                // Phase-driven state machine mirroring the fullscreen smoke:
                // bounded phases advance from real controller publications,
                // with a deadline watchdog and a fixed-copy failure channel.
                // The stop gates compare `PlayerView::stop` invocations
                // against a baseline taken while the snapshot reducer has
                // settled on the observed revision, so each cleanup path must
                // itself raise the count: the sidebar admission stop for the
                // user device change and the reducer's accepted-generation
                // stop for the mutation.
                let phase = Rc::new(Cell::new(0_u8));
                let device_selection = device_sidebar.selection().clone();
                let outer = device_and_content.clone();
                let player_status = Rc::clone(&player_view);
                let driver_handle = handle.clone();
                let refresh_state = Arc::clone(&refresh_calls);
                let driver_completed = Rc::clone(&completed);
                let driver_failure = Rc::clone(&failure);
                let driver_application = application.clone();
                let window_weak = window.downgrade();
                let accepted_generation = Rc::clone(&accepted);
                let stop_baseline = Rc::new(Cell::new(0_u32));
                let reload_generation = Cell::new(None);
                let deadline = Instant::now() + WINDOW_SMOKE_PHASE_BOUND;
                gtk::glib::timeout_add_local(Duration::from_millis(50), move || {
                    if driver_completed.get() || driver_failure.borrow().is_some() {
                        return gtk::glib::ControlFlow::Continue;
                    }
                    if Instant::now() > deadline {
                        fail_window_smoke(
                            &driver_failure,
                            &driver_application,
                            "the window release phases did not advance within their bound".into(),
                        );
                        return gtk::glib::ControlFlow::Continue;
                    }
                    let snapshot = Arc::clone(&poll_snapshots.borrow());
                    let reducer_generation = accepted_generation.borrow().selection_generation();
                    let stop_calls = player_status.stop_call_count();
                    let row_count = device_selection
                        .model()
                        .map(|model| model.n_items())
                        .unwrap_or(0);
                    match phase.get() {
                        // Fullscreen forces the player page, so going Back to
                        // Devices could not be tested there.
                        0 if window_weak.upgrade().is_some_and(|w| w.is_fullscreen()) => {
                            fail_window_smoke(
                                &driver_failure,
                                &driver_application,
                                "the window smoke needs a compositor that keeps windows windowed"
                                    .into(),
                            );
                        }
                        0 => {
                            if driver_handle
                                .try_send(ControllerCommand::RefreshLocalDiscovery)
                                .is_err()
                            {
                                fail_window_smoke(
                                    &driver_failure,
                                    &driver_application,
                                    "the window smoke could not admit its first local refresh"
                                        .into(),
                                );
                                return gtk::glib::ControlFlow::Continue;
                            }
                            phase.set(1);
                        }
                        1 if row_count == 2
                            && snapshot.devices().len() == 2
                            && snapshot.discovery().status() == DiscoveryStatus::Ready =>
                        {
                            match device_row_position(&device_selection, window_smoke_device_id()) {
                                Some(position) => device_selection.set_selected(position),
                                None => fail_window_smoke(
                                    &driver_failure,
                                    &driver_application,
                                    "the discovered loopback device row is missing".into(),
                                ),
                            }
                            phase.set(2);
                        }
                        2 if snapshot.selected_device() == Some(window_smoke_device_id())
                            && matches!(
                                snapshot.selected_lineup().status(),
                                SelectedLineupStatus::Failed(_)
                            )
                            && reducer_generation == snapshot.selection_generation() =>
                        {
                            if !reload_button.is_sensitive() {
                                fail_window_smoke(
                                    &driver_failure,
                                    &driver_application,
                                    "a failed lineup must allow Reload channels".into(),
                                );
                                return gtk::glib::ControlFlow::Continue;
                            }
                            if !outer.shows_content() {
                                fail_window_smoke(
                                    &driver_failure,
                                    &driver_application,
                                    "selecting a device must show its channels".into(),
                                );
                                return gtk::glib::ControlFlow::Continue;
                            }
                            // Go Back to Devices. Reloading the same device
                            // must not undo that.
                            outer.set_show_content(false);
                            stop_baseline.set(stop_calls);
                            reload_generation.set(Some(snapshot.selection_generation()));
                            reload_button.emit_clicked();
                            if reload_button.is_sensitive()
                                || player_status.stop_call_count() <= stop_calls
                            {
                                fail_window_smoke(
                                    &driver_failure,
                                    &driver_application,
                                    "reload admission must disable the action and stop playback"
                                        .into(),
                                );
                                return gtk::glib::ControlFlow::Continue;
                            }
                            phase.set(6);
                        }
                        6 if snapshot.selected_device() == Some(window_smoke_device_id())
                            && matches!(
                                snapshot.selected_lineup().status(),
                                SelectedLineupStatus::Failed(_)
                            )
                            && Some(snapshot.selection_generation()) != reload_generation.get()
                            && reducer_generation == snapshot.selection_generation()
                            && reload_button.is_sensitive() =>
                        {
                            if outer.shows_content() {
                                fail_window_smoke(
                                    &driver_failure,
                                    &driver_application,
                                    "reloading the same device undid Back to Devices".into(),
                                );
                                return gtk::glib::ControlFlow::Continue;
                            }
                            if refresh_state.load(Ordering::SeqCst) != 1 {
                                fail_window_smoke(
                                    &driver_failure,
                                    &driver_application,
                                    "reloading a lineup must not require broadcast discovery"
                                        .into(),
                                );
                                return gtk::glib::ControlFlow::Continue;
                            }
                            if player_status.playback_status().label() != "Stopped" {
                                fail_window_smoke(
                                    &driver_failure,
                                    &driver_application,
                                    "the idle player left its stopped presentation".into(),
                                );
                                return gtk::glib::ControlFlow::Continue;
                            }
                            // User device change: the sidebar signal's
                            // stop-on-admission fires here, and only the
                            // device change can raise the count past this
                            // reducer-settled baseline.
                            stop_baseline.set(stop_calls);
                            match device_row_position(
                                &device_selection,
                                window_smoke_second_device_id(),
                            ) {
                                Some(position) => device_selection.set_selected(position),
                                None => fail_window_smoke(
                                    &driver_failure,
                                    &driver_application,
                                    "the second synthetic device row is missing".into(),
                                ),
                            }
                            phase.set(3);
                        }
                        3 if snapshot.selected_device()
                            == Some(window_smoke_second_device_id())
                            && matches!(
                                snapshot.selected_lineup().status(),
                                SelectedLineupStatus::Failed(_)
                            )
                            && reducer_generation == snapshot.selection_generation()
                            && stop_calls > stop_baseline.get() =>
                        {
                            if !outer.shows_content() {
                                fail_window_smoke(
                                    &driver_failure,
                                    &driver_application,
                                    "selecting another device must show its channels".into(),
                                );
                                return gtk::glib::ControlFlow::Continue;
                            }
                            // The admission stop (and any fail-safe repeat for
                            // the new selection generation) has fired. Baseline
                            // again with the reducer settled, so only the
                            // mutation's accepted-generation stop can raise it.
                            stop_baseline.set(stop_calls);
                            if driver_handle
                                .try_send(ControllerCommand::RefreshLocalDiscovery)
                                .is_err()
                            {
                                fail_window_smoke(
                                    &driver_failure,
                                    &driver_application,
                                    "the window smoke could not admit its mutation refresh".into(),
                                );
                                return gtk::glib::ControlFlow::Continue;
                            }
                            phase.set(4);
                        }
                        4 if row_count == 0
                            && snapshot.devices().is_empty()
                            && snapshot.selected_device().is_none()
                            && snapshot.selected_lineup().status()
                                == SelectedLineupStatus::Unselected
                            && refresh_state.load(Ordering::SeqCst) == 2
                            && stop_calls > stop_baseline.get() =>
                        {
                            if outer.shows_content() {
                                fail_window_smoke(
                                    &driver_failure,
                                    &driver_application,
                                    "losing the selected device must return to Devices".into(),
                                );
                                return gtk::glib::ControlFlow::Continue;
                            }
                            if player_status.playback_status().label() != "Stopped" {
                                fail_window_smoke(
                                    &driver_failure,
                                    &driver_application,
                                    "the mutation did not settle the player presentation".into(),
                                );
                                return gtk::glib::ControlFlow::Continue;
                            }
                            let Some(window) = window_weak.upgrade() else {
                                fail_window_smoke(
                                    &driver_failure,
                                    &driver_application,
                                    "the window release smoke window disappeared before close"
                                        .into(),
                                );
                                return gtk::glib::ControlFlow::Continue;
                            };
                            // Joined close: the controller and playback
                            // session settle together here.
                            driver_completed.set(true);
                            window.close();
                            phase.set(5);
                        }
                        _ => {}
                    }
                    gtk::glib::ControlFlow::Continue
                });

                {
                    let completed = Rc::clone(&completed);
                    let failure = Rc::clone(&failure);
                    let application = application.clone();
                    gtk::glib::timeout_add_local_once(WINDOW_SMOKE_WATCHDOG, move || {
                        if !completed.get() && failure.borrow().is_none() {
                            failure.replace(Some(
                                "the window release smoke did not complete within its bound".into(),
                            ));
                            application.quit();
                        }
                    });
                }

                window.present();
            });
        }

        let exit_code = application.run_with_args(&["balun-fake-device-window-smoke"]);
        assert_eq!(exit_code, gtk::glib::ExitCode::SUCCESS);
        let failure_text = failure.borrow().clone();
        assert!(
            failure_text.is_none(),
            "{}",
            failure_text.unwrap_or_default()
        );
        assert!(
            completed.get(),
            "the window release smoke did not reach its close phase"
        );
        assert!(
            !shutdown_failed.get(),
            "joined controller and playback shutdown must succeed"
        );
    }
}
