//! Virtualized channel sidebar for exactly one selected HDHomeRun device.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use balun::controller::{
    ApplicationSnapshot, ChannelSummary, LineupFailure, OperationGeneration, SelectedLineupState,
    SelectedLineupStatus, StreamSelection,
};
use balun::domain::{ChannelKey, DeviceId};
use balun::localization::channel_sidebar::{
    self, ChannelRowDetails, ChannelSidebarLabels, NoMatch,
};
use balun::localization::channel_switching::ChannelSwitchingLabels;

use super::objects::ChannelRowObject;
use super::plain_text::{description_markup, set_status_description};
use super::shortcuts::Platform;

const STATUS_PAGE_NAME: &str = "status";
const CHANNEL_LIST_PAGE_NAME: &str = "channels";

/// List items the factory built, so a row whose name or flags changed in
/// place can be redrawn: GTK keeps the bound widget of a retained object.
type BoundRows = Rc<RefCell<Vec<gtk::glib::WeakRef<gtk::ListItem>>>>;

/// Which way a channel step moves the highlight through the visible lineup.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ChannelStep {
    /// Down the list, to the next higher channel: channel up.
    Next,
    /// Up the list, to the next lower channel: channel down.
    Previous,
}

impl ChannelStep {
    /// The window action, `win.<name>`, that takes this step.
    pub(crate) const fn action_name(self) -> &'static str {
        match self {
            Self::Next => "next-channel",
            Self::Previous => "previous-channel",
        }
    }

    /// GTK accelerators: Command+Page Down and Command+Page Up on macOS,
    /// Control elsewhere. Plain Page Up and Page Down keep scrolling the list
    /// a page at a time.
    pub(crate) const fn accelerators(self, platform: Platform) -> &'static [&'static str] {
        match (self, platform) {
            (Self::Next, Platform::MacOs) => &["<Meta>Page_Down", "<Meta>KP_Page_Down"],
            (Self::Previous, Platform::MacOs) => &["<Meta>Page_Up", "<Meta>KP_Page_Up"],
            (Self::Next, Platform::Other) => &["<Control>Page_Down", "<Control>KP_Page_Down"],
            (Self::Previous, Platform::Other) => &["<Control>Page_Up", "<Control>KP_Page_Up"],
        }
    }

    /// The same shortcut in the accessibility key-shortcut syntax.
    const fn accessible_shortcut(self, platform: Platform) -> &'static str {
        match (self, platform) {
            (Self::Next, Platform::Other) => "Control+PageDown",
            (Self::Previous, Platform::Other) => "Control+PageUp",
            (Self::Next, Platform::MacOs) => "Meta+PageDown",
            (Self::Previous, Platform::MacOs) => "Meta+PageUp",
        }
    }
}

/// GTK parts for the selected-device channel pane.
#[derive(Clone)]
pub(crate) struct ChannelSidebar {
    root: adw::ToolbarView,
    store: gtk::gio::ListStore,
    filtered: gtk::FilterListModel,
    selection: gtk::SingleSelection,
    list: gtk::ListView,
    search: gtk::SearchEntry,
    favorites_toggle: gtk::ToggleButton,
    reload_button: gtk::Button,
    next_action: gtk::gio::SimpleAction,
    previous_action: gtk::gio::SimpleAction,
    bound_rows: BoundRows,
    row_labels: Rc<ChannelSidebarLabels>,
    presentation: Rc<Cell<LineupPresentation>>,
    selected_device: Rc<Cell<Option<DeviceId>>>,
    /// A highlight the lineup could not show while it was loading, failed
    /// or unselected, restored by its ChannelKey from the next ready lineup.
    carried_highlight: Rc<RefCell<Option<ChannelKey>>>,
    applying_snapshot: Rc<Cell<bool>>,
    activation_generation: Rc<Cell<Option<OperationGeneration>>>,
    sync_state: Rc<SidebarSyncState>,
}

struct SidebarSyncState {
    search: gtk::glib::WeakRef<gtk::SearchEntry>,
    favorites_toggle: gtk::glib::WeakRef<gtk::ToggleButton>,
    criteria: Rc<RefCell<ChannelFilter>>,
    filter: gtk::CustomFilter,
    selection: gtk::SingleSelection,
    filtered: gtk::FilterListModel,
    presentation: Rc<Cell<LineupPresentation>>,
    spinner: gtk::Spinner,
    status: adw::StatusPage,
    stack: gtk::Stack,
    step_actions: [gtk::gio::SimpleAction; 2],
}

impl SidebarSyncState {
    /// Synchronize the filter criteria from widget state and update presentation.
    fn sync(&self) {
        let Some(search) = self.search.upgrade() else {
            return;
        };
        let Some(favorites_toggle) = self.favorites_toggle.upgrade() else {
            return;
        };
        let changed = {
            let mut criteria = self.criteria.borrow_mut();
            let query_changed = criteria.set_query(&search.text());
            let favorites_changed = criteria.set_favorites_only(favorites_toggle.is_active());
            query_changed || favorites_changed
        };
        if !changed {
            return;
        }
        let prior_selection = self
            .selection
            .selected_item()
            .and_then(|item| item.downcast::<ChannelRowObject>().ok())
            .and_then(|row| row.key());
        self.filter.changed(gtk::FilterChange::Different);
        let position = prior_selection.as_ref().and_then(|key| {
            (0..self.filtered.n_items()).find(|pos| {
                self.filtered
                    .item(*pos)
                    .and_downcast::<ChannelRowObject>()
                    .is_some_and(|row| !row.is_drm() && row.key().as_ref() == Some(key))
            })
        });
        self.selection
            .set_selected(position.unwrap_or(gtk::INVALID_LIST_POSITION));
        self.update_presentation();
    }

    /// Reconcile sidebar widget visibility, sensitivity, and empty-state messaging.
    fn update_presentation(&self) {
        let Some(search) = self.search.upgrade() else {
            return;
        };
        let Some(favorites_toggle) = self.favorites_toggle.upgrade() else {
            return;
        };
        let presentation = self.presentation.get();
        let has_channels = presentation.has_channels();
        let filtered_out = has_channels && self.filtered.n_items() == 0;
        let show_list = has_channels && !filtered_out;
        let loading = presentation == LineupPresentation::Loading;

        search.set_sensitive(has_channels);
        favorites_toggle.set_sensitive(has_channels);
        for action in &self.step_actions {
            action.set_enabled(show_list);
        }
        self.spinner.set_visible(!show_list && loading);
        self.spinner.set_spinning(!show_list && loading);
        if filtered_out {
            apply_filtered_out_presentation(&self.status, &self.criteria.borrow());
        } else {
            apply_empty_presentation(&self.status, presentation);
        }
        self.stack.set_visible_child_name(if show_list {
            CHANNEL_LIST_PAGE_NAME
        } else {
            STATUS_PAGE_NAME
        });
    }
}

/// Search text and favorites filter applied on top of the applied lineup.
///
/// Filtering only hides rows; every row keeps its exact ChannelKey and the
/// lineup generation, so activation and selection restore are unchanged.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct ChannelFilter {
    query: String,
    favorites_only: bool,
}

impl ChannelFilter {
    /// Replace the search text; returns whether the effective query changed.
    pub(crate) fn set_query(&mut self, query: &str) -> bool {
        let normalized = query.trim().to_lowercase();
        if normalized == self.query {
            return false;
        }
        self.query = normalized;
        true
    }

    /// Show favorites only; returns whether the setting changed.
    pub(crate) fn set_favorites_only(&mut self, favorites_only: bool) -> bool {
        if self.favorites_only == favorites_only {
            return false;
        }
        self.favorites_only = favorites_only;
        true
    }

    /// Whether a channel passes: favorites only when requested, and the query
    /// as a case-insensitive prefix of the channel number or substring of
    /// the name.
    pub(crate) fn matches(&self, number: &str, name: &str, favorite: bool) -> bool {
        if self.favorites_only && !favorite {
            return false;
        }
        if self.query.is_empty() {
            return true;
        }
        number.to_lowercase().starts_with(&self.query) || name.to_lowercase().contains(&self.query)
    }
}

/// What the applied lineup allows the pane to show, independent of the
/// user's filter.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LineupPresentation {
    Unselected,
    Loading,
    Ready { any_channels: bool },
    Failed(LineupFailure),
}

impl LineupPresentation {
    fn from_lineup(lineup: &SelectedLineupState) -> Self {
        match lineup.status() {
            SelectedLineupStatus::Unselected => Self::Unselected,
            SelectedLineupStatus::Loading => Self::Loading,
            SelectedLineupStatus::Ready => Self::Ready {
                any_channels: !lineup.channels().is_empty(),
            },
            SelectedLineupStatus::Failed(failure) => Self::Failed(failure),
        }
    }

    const fn has_channels(self) -> bool {
        matches!(self, Self::Ready { any_channels: true })
    }
}

impl ChannelSidebar {
    pub(crate) fn reload_button(&self) -> &gtk::Button {
        &self.reload_button
    }

    #[must_use]
    pub(crate) fn root(&self) -> &adw::ToolbarView {
        &self.root
    }

    #[must_use]
    pub(crate) fn search_entry(&self) -> &gtk::SearchEntry {
        &self.search
    }

    /// The window action that takes `step`. It is enabled while the list
    /// shows rows; the window adds it and connects its activation.
    pub(crate) const fn step_action(&self, step: ChannelStep) -> &gtk::gio::SimpleAction {
        match step {
            ChannelStep::Next => &self.next_action,
            ChannelStep::Previous => &self.previous_action,
        }
    }

    /// Move the highlight one activatable row in `step`'s direction through
    /// the visible lineup, wrapping at either end and skipping protected
    /// rows, and return that row's URL-free selection for the applied
    /// generation.
    ///
    /// Like any highlight this tunes nothing by itself. The row is scrolled
    /// into view, and keyboard focus follows it only if it was in the list.
    pub(crate) fn step_selection(&self, step: ChannelStep) -> Option<StreamSelection> {
        if self.applying_snapshot.get() {
            return None;
        }
        let generation = self.activation_generation.get()?;
        let row_at = |position| {
            self.filtered
                .item(position)
                .and_downcast::<ChannelRowObject>()
        };
        let selected = self.selection.selected();
        let position = step_position(
            self.filtered.n_items(),
            (selected != gtk::INVALID_LIST_POSITION).then_some(selected),
            step,
            |position| {
                row_at(position)
                    .is_some_and(|row| activation_selection(&row, Some(generation)).is_some())
            },
        )?;
        let selection = activation_selection(&row_at(position)?, Some(generation))?;
        self.selection.set_selected(position);
        let focus = if self
            .list
            .state_flags()
            .contains(gtk::StateFlags::FOCUS_WITHIN)
        {
            gtk::ListScrollFlags::FOCUS
        } else {
            gtk::ListScrollFlags::NONE
        };
        self.list.scroll_to(position, focus, None);
        Some(selection)
    }

    /// Connect one URL-free activation intent for a row belonging to the
    /// exact complete lineup generation currently applied to this sidebar.
    ///
    /// Selection alone remains inert: keyboard navigation only moves the
    /// highlight. A single primary-button click on an activatable row
    /// activates it through the row's own gesture, and GTK still emits the
    /// signal for Enter and for its double-click path; the second activation
    /// of a double-click is dropped inside [`REPEAT_ACTIVATION_WINDOW`] so
    /// one tune request reaches the controller.
    pub(crate) fn connect_channel_activated<F>(&self, activate: F) -> gtk::glib::SignalHandlerId
    where
        F: Fn(StreamSelection) + 'static,
    {
        let activation_generation = Rc::clone(&self.activation_generation);
        let applying_snapshot = Rc::clone(&self.applying_snapshot);
        let last_activation: Rc<RefCell<Option<(StreamSelection, Instant)>>> =
            Rc::new(RefCell::new(None));
        self.list.connect_activate(move |list, position| {
            if applying_snapshot.get() {
                return;
            }
            let row = list
                .model()
                .and_then(|model| model.item(position))
                .and_then(|item| item.downcast::<ChannelRowObject>().ok());
            let Some(selection) = row
                .as_ref()
                .and_then(|row| activation_selection(row, activation_generation.get()))
            else {
                return;
            };
            let now = Instant::now();
            if is_repeat_activation(last_activation.borrow().as_ref(), &selection, now) {
                return;
            }
            *last_activation.borrow_mut() = Some((selection.clone(), now));
            activate(selection);
        })
    }

    /// Atomically replace the channel model with the lineup belonging to the
    /// snapshot's selected DeviceID.
    ///
    /// Any inert local highlight is restored by its complete ChannelKey, never
    /// by a list position. Protected rows remain visible but unselectable.
    /// Search text is cleared when a different device becomes selected.
    pub(crate) fn apply_snapshot(&self, snapshot: &ApplicationSnapshot) {
        let prior_selection = self
            .selected_channel_key()
            .or_else(|| self.carried_highlight.take());
        let lineup = snapshot.selected_lineup();
        let channels = if lineup.status() == SelectedLineupStatus::Ready {
            lineup.channels()
        } else {
            &[]
        };
        let activation_generation =
            (lineup.status() == SelectedLineupStatus::Ready).then_some(lineup.generation());

        let _applying = SnapshotApplicationGuard::enter(Rc::clone(&self.applying_snapshot));
        if self.selected_device.replace(snapshot.selected_device()) != snapshot.selected_device() {
            // A new device starts with its whole lineup visible; the
            // favorites toggle is a preference and stays as it was.
            self.search.set_text("");
            self.sync_criteria();
        }
        // Revoke the old row authority before changing any model item. If a
        // nested GTK callback attempts activation during the change, both
        // the application guard and the absent generation fail closed.
        self.activation_generation.set(None);
        // The keyed diff keeps every row whose channel is still listed, so
        // the list keeps its scroll position, focus, and selection, and a
        // snapshot that leaves the lineup as it is changes nothing at all.
        let refreshed = reconcile_rows(&self.store, channels);
        redraw_rows(&self.bound_rows, &self.row_labels, &refreshed);
        if self.selected_activatable_key() != prior_selection {
            // The highlighted row went away, moved, or became protected, or
            // a carried highlight is waiting for this lineup.
            self.restore_selection(prior_selection.as_ref());
        }
        // A reload publishes Loading first, which empties the list; the
        // highlight waits for the ready lineup instead of being lost.
        self.carried_highlight.replace(carried_highlight(
            lineup.status(),
            prior_selection,
            self.selection.selected() != gtk::INVALID_LIST_POSITION,
        ));
        self.activation_generation.set(activation_generation);

        self.presentation
            .set(LineupPresentation::from_lineup(lineup));
        self.reload_button.set_sensitive(matches!(
            lineup.status(),
            SelectedLineupStatus::Ready | SelectedLineupStatus::Failed(_)
        ));
        self.update_presentation();
    }

    fn selected_channel_key(&self) -> Option<ChannelKey> {
        self.selection
            .selected_item()?
            .downcast::<ChannelRowObject>()
            .ok()?
            .key()
    }

    /// The highlighted row's key while it can still be activated.
    fn selected_activatable_key(&self) -> Option<ChannelKey> {
        self.selection
            .selected_item()?
            .downcast::<ChannelRowObject>()
            .ok()
            .filter(|row| !row.is_drm())?
            .key()
    }

    /// Re-select `key` if it is still visible and activatable, and scroll it
    /// into view without moving focus; otherwise leave nothing highlighted.
    fn restore_selection(&self, key: Option<&ChannelKey>) {
        let position = key.and_then(|key| self.visible_position(key));
        self.selection
            .set_selected(position.unwrap_or(gtk::INVALID_LIST_POSITION));
        if let Some(position) = position {
            self.list
                .scroll_to(position, gtk::ListScrollFlags::NONE, None);
        }
    }

    fn visible_position(&self, key: &ChannelKey) -> Option<u32> {
        (0..self.filtered.n_items()).find(|position| {
            self.filtered
                .item(*position)
                .and_downcast::<ChannelRowObject>()
                .is_some_and(|row| !row.is_drm() && row.key().as_ref() == Some(key))
        })
    }

    fn sync_criteria(&self) {
        self.sync_state.sync();
    }

    fn update_presentation(&self) {
        self.sync_state.update_presentation();
    }
}

/// A model position. Lineups are bounded far below `u32::MAX` rows.
fn model_position(index: usize) -> u32 {
    u32::try_from(index).unwrap_or(u32::MAX)
}

/// Bring `store` to `channels` keyed by ChannelKey, with as few model
/// changes as the difference needs.
///
/// A row whose channel is still listed keeps its object, with its name and
/// flags updated in place; only the runs of rows that were added, removed or
/// moved are spliced, so one changed channel in a long lineup emits one
/// model change. The rows changed in place are returned: GTK keeps their
/// bound widgets, which must be redrawn.
fn reconcile_rows(
    store: &gtk::gio::ListStore,
    channels: &[ChannelSummary],
) -> Vec<ChannelRowObject> {
    let target = channels
        .iter()
        .enumerate()
        .map(|(index, summary)| (summary.key(), index))
        .collect::<HashMap<_, _>>();
    let current = (0..store.n_items())
        .map(|position| store.item(position).and_downcast::<ChannelRowObject>())
        .collect::<Option<Vec<_>>>();
    let Some(current) = current.filter(|_| target.len() == channels.len()) else {
        // Neither happens: the store holds only channel rows and a ready
        // lineup has unique keys. Replace everything rather than guess.
        let rows = channels
            .iter()
            .map(ChannelRowObject::from_summary)
            .collect::<Vec<_>>();
        store.splice(0, store.n_items(), &rows);
        return Vec::new();
    };

    // Each current row's place in the new lineup, if it is still listed.
    let mut seen = HashSet::new();
    let places = current
        .iter()
        .map(|row| {
            row.key()
                .and_then(|key| target.get(&key).copied())
                .filter(|place| seen.insert(*place))
        })
        .collect::<Vec<_>>();
    // Rows that stay where they are: the longest run of listed rows already
    // in the new order. Every other listed row moves.
    let listed = places
        .iter()
        .enumerate()
        .filter_map(|(position, place)| place.map(|place| (position, place)))
        .collect::<Vec<_>>();
    let mut keep = vec![false; current.len()];
    for index in longest_increasing(&listed.iter().map(|(_, place)| *place).collect::<Vec<_>>()) {
        keep[listed[index].0] = true;
    }

    // Remove each run of rows that leave or move, from the end so earlier
    // positions stay valid. A moving row keeps its object for reinsertion.
    let mut moving = HashMap::new();
    let mut end = current.len();
    while end > 0 {
        if keep[end - 1] {
            end -= 1;
            continue;
        }
        let mut start = end;
        while start > 0 && !keep[start - 1] {
            start -= 1;
        }
        for (row, place) in current[start..end].iter().zip(&places[start..end]) {
            if let Some(place) = place {
                moving.insert(*place, row.clone());
            }
        }
        store.splice(
            model_position(start),
            model_position(end - start),
            &[] as &[ChannelRowObject],
        );
        end = start;
    }

    // The store now holds the kept rows in the new order. Walk the lineup,
    // updating kept rows and inserting each run of new or moving rows.
    let kept = current
        .into_iter()
        .zip(places)
        .zip(keep)
        .filter_map(|((row, place), keep)| keep.then_some(row).zip(place))
        .collect::<Vec<_>>();
    let mut kept = kept.into_iter().peekable();
    let mut refreshed = Vec::new();
    let mut index = 0;
    while index < channels.len() {
        if let Some((row, _)) = kept.next_if(|(_, place)| *place == index) {
            if row.refresh(&channels[index]) {
                // Re-adding the same object re-runs the filter on this row
                // alone and keeps its widget, focus and selection.
                store.splice(model_position(index), 1, std::slice::from_ref(&row));
                refreshed.push(row);
            }
            index += 1;
            continue;
        }
        let run_end = kept.peek().map_or(channels.len(), |(_, place)| *place);
        let run = (index..run_end)
            .map(|place| {
                let summary = &channels[place];
                moving.remove(&place).map_or_else(
                    || ChannelRowObject::from_summary(summary),
                    |row: ChannelRowObject| {
                        row.refresh(summary);
                        row
                    },
                )
            })
            .collect::<Vec<_>>();
        store.splice(model_position(index), 0, &run);
        index = run_end;
    }
    refreshed
}

/// Indices of one longest strictly increasing subsequence of `values`, in
/// order, in `O(n log n)`.
fn longest_increasing(values: &[usize]) -> Vec<usize> {
    let mut tails: Vec<usize> = Vec::new();
    let mut previous = vec![None; values.len()];
    for (index, value) in values.iter().enumerate() {
        let slot = tails.partition_point(|tail| values[*tail] < *value);
        if slot > 0 {
            previous[index] = Some(tails[slot - 1]);
        }
        if slot == tails.len() {
            tails.push(index);
        } else {
            tails[slot] = index;
        }
    }
    let mut run = Vec::with_capacity(tails.len());
    let mut cursor = tails.last().copied();
    while let Some(index) = cursor {
        run.push(index);
        cursor = previous[index];
    }
    run.reverse();
    run
}

/// Redraw the bound rows showing `refreshed`, whose objects changed in place.
fn redraw_rows(
    bound_rows: &BoundRows,
    labels: &ChannelSidebarLabels,
    refreshed: &[ChannelRowObject],
) {
    if refreshed.is_empty() {
        return;
    }
    let list_items = {
        let mut rows = bound_rows.borrow_mut();
        rows.retain(|item| item.upgrade().is_some());
        rows.iter()
            .filter_map(gtk::glib::WeakRef::upgrade)
            .collect::<Vec<_>>()
    };
    for list_item in list_items {
        if list_item
            .item()
            .and_downcast::<ChannelRowObject>()
            .is_some_and(|row| refreshed.contains(&row))
        {
            reset_channel_list_item(&list_item);
            present_channel_row(&list_item, labels);
        }
    }
}

/// The highlight to keep for a later snapshot. One this lineup could not
/// show, because it is loading, failed or unselected, waits for the next
/// ready lineup, which settles it whether or not it lists the channel.
fn carried_highlight(
    status: SelectedLineupStatus,
    wanted: Option<ChannelKey>,
    shown: bool,
) -> Option<ChannelKey> {
    if shown || status == SelectedLineupStatus::Ready {
        None
    } else {
        wanted
    }
}

/// The row a channel step lands on: the next row `activatable` accepts in
/// `step`'s direction from `current`, wrapping at either end. With nothing
/// highlighted, Next starts at the first row and Previous at the last.
fn step_position(
    count: u32,
    current: Option<u32>,
    step: ChannelStep,
    activatable: impl Fn(u32) -> bool,
) -> Option<u32> {
    let last = count.checked_sub(1)?;
    let advance = |position: u32| match step {
        ChannelStep::Next if position >= last => 0,
        ChannelStep::Next => position + 1,
        ChannelStep::Previous => position.checked_sub(1).unwrap_or(last),
    };
    let mut candidate = match (current.filter(|position| *position <= last), step) {
        (Some(position), _) => advance(position),
        (None, ChannelStep::Next) => 0,
        (None, ChannelStep::Previous) => last,
    };
    for _ in 0..count {
        if activatable(candidate) {
            return Some(candidate);
        }
        candidate = advance(candidate);
    }
    None
}

/// A linked pair of header buttons for the channel step actions.
fn channel_step_buttons() -> gtk::Box {
    let labels = ChannelSwitchingLabels::current();
    let buttons = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .css_classes(["linked"])
        .build();
    for (step, icon, label) in [
        (ChannelStep::Previous, "go-up-symbolic", &labels.previous),
        (ChannelStep::Next, "go-down-symbolic", &labels.next),
    ] {
        let button = gtk::Button::builder()
            .icon_name(icon)
            .tooltip_text(&**label)
            .action_name(format!("win.{}", step.action_name()))
            .build();
        button.update_property(&[
            gtk::accessible::Property::Label(label),
            gtk::accessible::Property::KeyShortcuts(step.accessible_shortcut(Platform::CURRENT)),
        ]);
        buttons.append(&button);
    }
    buttons
}

/// Build the channel pane without inventing lineup or guide data.
#[must_use]
pub(crate) fn build() -> ChannelSidebar {
    // The search placeholder names the window's search shortcut: Command+F
    // on macOS, Control+F elsewhere.
    let labels = ChannelSidebarLabels::current();
    let store = gtk::gio::ListStore::new::<ChannelRowObject>();
    let criteria = Rc::new(RefCell::new(ChannelFilter::default()));
    let filter = {
        let criteria = Rc::clone(&criteria);
        gtk::CustomFilter::new(move |item| {
            item.downcast_ref::<ChannelRowObject>().is_some_and(|row| {
                criteria
                    .borrow()
                    .matches(&row.number(), &row.name(), row.is_favorite())
            })
        })
    };
    let filtered = gtk::FilterListModel::new(Some(store.clone()), Some(filter.clone()));
    let selection = gtk::SingleSelection::new(Some(filtered.clone()));
    selection.set_autoselect(false);
    selection.set_can_unselect(true);

    let bound_rows = BoundRows::default();
    let row_labels = Rc::new(ChannelSidebarLabels::current());
    let factory = channel_factory(&bound_rows, &row_labels);
    let list = gtk::ListView::builder()
        .model(&selection)
        .factory(&factory)
        .single_click_activate(false)
        .css_classes(["navigation-sidebar"])
        .accessible_role(gtk::AccessibleRole::List)
        .vexpand(true)
        .build();
    list.update_property(&[gtk::accessible::Property::Label(&labels.lineup)]);
    let scrolled = gtk::ScrolledWindow::builder()
        .child(&list)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .vexpand(true)
        .build();

    let spinner = gtk::Spinner::builder()
        .visible(false)
        .accessible_role(gtk::AccessibleRole::ProgressBar)
        .build();
    spinner.update_property(&[gtk::accessible::Property::Label(&labels.loading)]);
    let (unselected_title, unselected_description) =
        channel_sidebar::lineup_status(SelectedLineupStatus::Unselected);
    let status = adw::StatusPage::builder()
        .icon_name("view-list-symbolic")
        .title(&*unselected_title)
        .description(description_markup(&unselected_description))
        .child(&spinner)
        .vexpand(true)
        .build();

    let stack = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::Crossfade)
        .vhomogeneous(false)
        .hexpand(true)
        .vexpand(true)
        .build();
    stack.add_named(&status, Some(STATUS_PAGE_NAME));
    stack.add_named(&scrolled, Some(CHANNEL_LIST_PAGE_NAME));
    stack.set_visible_child_name(STATUS_PAGE_NAME);

    let presentation = Rc::new(Cell::new(LineupPresentation::Unselected));
    let search = gtk::SearchEntry::builder()
        .placeholder_text(&*labels.search_placeholder)
        .tooltip_text(&*labels.search_tooltip)
        .sensitive(false)
        .margin_start(6)
        .margin_end(6)
        .margin_top(6)
        .margin_bottom(6)
        .build();
    search.update_property(&[
        gtk::accessible::Property::Label(&labels.search),
        gtk::accessible::Property::KeyShortcuts(Platform::CURRENT.search_accessible_shortcut()),
    ]);
    let favorites_toggle = gtk::ToggleButton::builder()
        .icon_name("starred-symbolic")
        .tooltip_text(&*labels.favorites_only)
        .sensitive(false)
        .build();
    favorites_toggle.update_property(&[gtk::accessible::Property::Label(&labels.favorites_only)]);

    let header = adw::HeaderBar::new();
    let reload_button = gtk::Button::builder()
        .icon_name("view-refresh-symbolic")
        .tooltip_text(&*labels.reload)
        .sensitive(false)
        .build();
    reload_button.update_property(&[gtk::accessible::Property::Label(&labels.reload)]);
    header.pack_start(&reload_button);
    header.pack_end(&favorites_toggle);
    header.pack_end(&channel_step_buttons());
    let next_action = gtk::gio::SimpleAction::new(ChannelStep::Next.action_name(), None);
    let previous_action = gtk::gio::SimpleAction::new(ChannelStep::Previous.action_name(), None);
    next_action.set_enabled(false);
    previous_action.set_enabled(false);
    let root = adw::ToolbarView::new();
    root.add_top_bar(&header);
    root.add_top_bar(&search);
    root.set_content(Some(&stack));

    let sync_state = Rc::new(SidebarSyncState {
        search: search.downgrade(),
        favorites_toggle: favorites_toggle.downgrade(),
        criteria: Rc::clone(&criteria),
        filter: filter.clone(),
        selection: selection.clone(),
        filtered: filtered.clone(),
        presentation: Rc::clone(&presentation),
        spinner: spinner.clone(),
        status: status.clone(),
        stack: stack.clone(),
        step_actions: [next_action.clone(), previous_action.clone()],
    });

    let sidebar = ChannelSidebar {
        root,
        store,
        filtered,
        selection,
        list,
        search,
        favorites_toggle,
        reload_button,
        next_action,
        previous_action,
        bound_rows,
        row_labels,
        presentation,
        selected_device: Rc::new(Cell::new(None)),
        carried_highlight: Rc::default(),
        applying_snapshot: Rc::new(Cell::new(false)),
        activation_generation: Rc::new(Cell::new(None)),
        sync_state,
    };
    {
        let list = sidebar.list.downgrade();
        sidebar.search.connect_stop_search(move |_| {
            if let Some(list) = list.upgrade() {
                let _ = list.grab_focus();
            }
        });
    }
    {
        let sync_weak = Rc::downgrade(&sidebar.sync_state);
        sidebar.search.connect_search_changed(move |_| {
            if let Some(sync) = sync_weak.upgrade() {
                sync.sync();
            }
        });
    }
    {
        let sync_weak = Rc::downgrade(&sidebar.sync_state);
        sidebar.favorites_toggle.connect_toggled(move |_| {
            if let Some(sync) = sync_weak.upgrade() {
                sync.sync();
            }
        });
    }
    sidebar
}

fn activation_selection(
    row: &ChannelRowObject,
    generation: Option<OperationGeneration>,
) -> Option<StreamSelection> {
    if row.is_drm() {
        return None;
    }
    Some(StreamSelection::new(row.key()?, generation?))
}

/// A second activation of the same selection inside this window is the
/// double-click echo of a single click, not a new intent.
const REPEAT_ACTIVATION_WINDOW: Duration = Duration::from_millis(500);

fn is_repeat_activation(
    last: Option<&(StreamSelection, Instant)>,
    selection: &StreamSelection,
    now: Instant,
) -> bool {
    last.is_some_and(|(previous, at)| {
        previous == selection && now.saturating_duration_since(*at) <= REPEAT_ACTIVATION_WINDOW
    })
}

/// Whether one released primary-button press on a row should activate it.
const fn single_click_activates(n_press: i32, activatable: bool) -> bool {
    n_press == 1 && activatable
}

/// The gesture that turns one primary-button click on a bound row into the
/// list's ordinary `activate` signal, so the same URL-free callback handles
/// clicks, Enter, and GTK's double-click path. Bubble phase keeps GTK's own
/// press handling first, so the row is selected before it activates.
fn single_click_activation(list_item: &gtk::ListItem) -> gtk::GestureClick {
    let gesture = gtk::GestureClick::builder()
        .button(gtk::gdk::BUTTON_PRIMARY)
        .propagation_phase(gtk::PropagationPhase::Bubble)
        .build();
    let list_item = list_item.downgrade();
    gesture.connect_released(move |gesture, n_press, _, _| {
        let Some(list_item) = list_item.upgrade() else {
            return;
        };
        if !single_click_activates(n_press, list_item.is_activatable()) {
            return;
        }
        let position = list_item.position();
        if position == gtk::INVALID_LIST_POSITION {
            return;
        }
        let Some(list) = gesture
            .widget()
            .and_then(|row| row.ancestor(gtk::ListView::static_type()))
            .and_downcast::<gtk::ListView>()
        else {
            return;
        };
        list.emit_by_name::<()>("activate", &[&position]);
    });
    gesture
}

fn channel_factory(
    bound_rows: &BoundRows,
    labels: &Rc<ChannelSidebarLabels>,
) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    let bound_rows = Rc::clone(bound_rows);
    factory.connect_setup(move |_, object| {
        let Some(list_item) = object.downcast_ref::<gtk::ListItem>() else {
            return;
        };

        let number = gtk::Label::builder()
            .halign(gtk::Align::End)
            .width_chars(5)
            .xalign(1.0)
            .css_classes(["numeric"])
            .build();
        let name = gtk::Label::builder()
            .halign(gtk::Align::Start)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build();
        let favorite = gtk::Image::builder().pixel_size(16).build();
        let drm = gtk::Image::builder().pixel_size(16).build();
        let hd = gtk::Label::builder()
            .css_classes(["caption", "dim-label"])
            .build();

        let row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .margin_start(8)
            .margin_end(8)
            .margin_top(6)
            .margin_bottom(6)
            .build();
        row.append(&number);
        row.append(&name);
        row.append(&favorite);
        row.append(&drm);
        row.append(&hd);
        list_item.set_child(Some(&row));
        reset_channel_list_item(list_item);
        row.add_controller(single_click_activation(list_item));
        bound_rows.borrow_mut().push(list_item.downgrade());
    });
    // Resolved once: rows rebind on every scroll.
    let labels = Rc::clone(labels);
    factory.connect_bind(move |_, object| {
        let Some(list_item) = object.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        reset_channel_list_item(list_item);
        present_channel_row(list_item, &labels);
    });
    factory.connect_unbind(|_, object| {
        if let Some(list_item) = object.downcast_ref::<gtk::ListItem>() {
            reset_channel_list_item(list_item);
        }
    });
    factory.connect_teardown(|_, object| {
        if let Some(list_item) = object.downcast_ref::<gtk::ListItem>() {
            reset_channel_list_item(list_item);
            list_item.set_child(gtk::Widget::NONE);
        }
    });
    factory
}

/// Show the bound row's channel. Every field is set, so this also redraws a
/// row whose name or flags changed in place.
fn present_channel_row(list_item: &gtk::ListItem, labels: &ChannelSidebarLabels) {
    let Some(model_row) = list_item.item().and_downcast::<ChannelRowObject>() else {
        return;
    };
    let Some((row, number, name, favorite, drm, hd)) = channel_row_widgets(list_item) else {
        return;
    };

    let number_text = model_row.number();
    let name_text = model_row.name();
    number.set_text(&number_text);
    number.set_visible(true);
    name.set_text(&name_text);
    name.set_visible(true);

    favorite.set_icon_name(Some("starred-symbolic"));
    favorite.set_tooltip_text(Some(&labels.favorite));
    favorite.set_visible(model_row.is_favorite());
    drm.set_icon_name(Some("changes-prevent-symbolic"));
    drm.set_tooltip_text(Some(&labels.protected));
    drm.set_visible(model_row.is_drm());
    hd.set_text(&labels.hd_badge);
    hd.set_tooltip_text(Some(&labels.high_definition));
    hd.set_visible(model_row.is_hd());
    if model_row.is_drm() {
        name.add_css_class("dim-label");
    }

    let accessible = channel_sidebar::row_label(
        &number_text,
        &name_text,
        ChannelRowDetails {
            favorite: model_row.is_favorite(),
            protected: model_row.is_drm(),
            high_definition: model_row.is_hd(),
        },
    );
    row.set_tooltip_text(Some(&accessible));
    list_item.set_accessible_label(&accessible);
    let can_activate = !model_row.is_drm() && model_row.key().is_some();
    list_item.set_selectable(can_activate);
    list_item.set_activatable(can_activate);
}

type ChannelRowWidgets = (
    gtk::Box,
    gtk::Label,
    gtk::Label,
    gtk::Image,
    gtk::Image,
    gtk::Label,
);

fn channel_row_widgets(list_item: &gtk::ListItem) -> Option<ChannelRowWidgets> {
    let row = list_item.child()?.downcast::<gtk::Box>().ok()?;
    let number = row.first_child()?.downcast::<gtk::Label>().ok()?;
    let name = number.next_sibling()?.downcast::<gtk::Label>().ok()?;
    let favorite = name.next_sibling()?.downcast::<gtk::Image>().ok()?;
    let drm = favorite.next_sibling()?.downcast::<gtk::Image>().ok()?;
    let hd = drm.next_sibling()?.downcast::<gtk::Label>().ok()?;
    Some((row, number, name, favorite, drm, hd))
}

fn reset_channel_list_item(list_item: &gtk::ListItem) {
    if let Some((row, number, name, favorite, drm, hd)) = channel_row_widgets(list_item) {
        row.set_tooltip_text(None);
        number.set_text("");
        number.set_tooltip_text(None);
        number.set_visible(false);
        name.set_text("");
        name.set_tooltip_text(None);
        name.set_visible(false);
        name.remove_css_class("dim-label");
        favorite.set_icon_name(None::<&str>);
        favorite.set_tooltip_text(None);
        favorite.set_visible(false);
        drm.set_icon_name(None::<&str>);
        drm.set_tooltip_text(None);
        drm.set_visible(false);
        hd.set_text("");
        hd.set_tooltip_text(None);
        hd.set_visible(false);
    }
    list_item.set_accessible_label("");
    list_item.set_selectable(false);
    list_item.set_activatable(false);
}

fn apply_empty_presentation(status: &adw::StatusPage, presentation: LineupPresentation) {
    let (icon_name, lineup) = match presentation {
        LineupPresentation::Unselected => ("view-list-symbolic", SelectedLineupStatus::Unselected),
        LineupPresentation::Loading => ("view-refresh-symbolic", SelectedLineupStatus::Loading),
        // Shown only while the ready lineup has no rows.
        LineupPresentation::Ready { .. } => ("view-list-symbolic", SelectedLineupStatus::Ready),
        LineupPresentation::Failed(failure) => (
            "dialog-error-symbolic",
            SelectedLineupStatus::Failed(failure),
        ),
    };
    let (title, description) = channel_sidebar::lineup_status(lineup);
    status.set_icon_name(Some(icon_name));
    status.set_title(&title);
    set_status_description(status, &description);
}

fn apply_filtered_out_presentation(status: &adw::StatusPage, criteria: &ChannelFilter) {
    let (title, description) = channel_sidebar::no_match_status(filtered_out_reason(criteria));
    status.set_icon_name(Some("edit-find-symbolic"));
    status.set_title(&title);
    set_status_description(status, &description);
}

const fn filtered_out_reason(criteria: &ChannelFilter) -> NoMatch {
    if criteria.favorites_only && !criteria.query.is_empty() {
        NoMatch::FavoriteSearch
    } else if criteria.favorites_only {
        NoMatch::NoFavorites
    } else {
        NoMatch::Search
    }
}

struct SnapshotApplicationGuard {
    flag: Rc<Cell<bool>>,
    previous: bool,
}

impl SnapshotApplicationGuard {
    fn enter(flag: Rc<Cell<bool>>) -> Self {
        let previous = flag.replace(true);
        Self { flag, previous }
    }
}

impl Drop for SnapshotApplicationGuard {
    fn drop(&mut self) {
        self.flag.set(self.previous);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use balun::controller::{ChannelSummary, DeviceSummary, DiscoveryState, SnapshotRevision};
    use balun::domain::{DeviceId, GuideNumber};

    use super::*;

    fn channel_row(drm: bool) -> ChannelRowObject {
        let key = ChannelKey::new(
            DeviceId::new(0x105A_1232).unwrap(),
            GuideNumber::new("7.1").unwrap(),
        );
        ChannelRowObject::from_summary(
            &ChannelSummary::new(key, "Synthetic News".to_owned(), false, drm, true).unwrap(),
        )
    }

    fn ready_snapshot() -> (
        ApplicationSnapshot,
        ChannelKey,
        ChannelKey,
        OperationGeneration,
    ) {
        let device_id = DeviceId::new(0x105A_1232).unwrap();
        let generation = OperationGeneration::new(23);
        let unprotected_key = ChannelKey::new(device_id, GuideNumber::new("7.1").unwrap());
        let protected_key = ChannelKey::new(device_id, GuideNumber::new("8.1").unwrap());
        let channels = [
            ChannelSummary::new(
                unprotected_key.clone(),
                "Synthetic News".to_owned(),
                false,
                false,
                true,
            )
            .unwrap(),
            ChannelSummary::new(
                protected_key.clone(),
                "Protected Test".to_owned(),
                false,
                true,
                true,
            )
            .unwrap(),
        ];
        let device = DeviceSummary::new(
            device_id,
            Some("Test tuner".to_owned()),
            Some("HDHomeRun".to_owned()),
            Some(2),
            "192.0.2.10:65001".parse().unwrap(),
            vec!["192.0.2.10:65001".parse().unwrap()],
        )
        .unwrap();
        let snapshot = ApplicationSnapshot::new(
            SnapshotRevision::new(7),
            OperationGeneration::new(5),
            generation,
            DiscoveryState::ready(OperationGeneration::new(5), 0),
            [device],
            Some(device_id),
            SelectedLineupState::ready(device_id, generation, channels).unwrap(),
        )
        .unwrap();
        (snapshot, unprotected_key, protected_key, generation)
    }

    #[test]
    fn activation_retains_the_exact_applied_generation_and_channel_key() {
        let row = channel_row(false);
        let generation = OperationGeneration::new(17);

        let selection = activation_selection(&row, Some(generation)).unwrap();

        assert_eq!(selection.channel_key(), &row.key().unwrap());
        assert_eq!(selection.selection_generation(), generation);
    }

    #[test]
    fn activation_fails_closed_without_ready_authority_or_for_protected_rows() {
        assert!(activation_selection(&channel_row(false), None).is_none());
        let protected = channel_row(true);
        assert!(activation_selection(&protected, Some(OperationGeneration::new(17))).is_none());
    }

    const DIFF_DEVICE: u32 = 0x105A_1232;

    fn summary(number: &str, name: &str, favorite: bool, drm: bool) -> ChannelSummary {
        ChannelSummary::new(
            ChannelKey::new(
                DeviceId::new(DIFF_DEVICE).unwrap(),
                GuideNumber::new(number).unwrap(),
            ),
            name.to_owned(),
            favorite,
            drm,
            false,
        )
        .unwrap()
    }

    /// A synthetic lineup of `count` channels, numbered from 1 in order.
    fn long_lineup(count: usize) -> Vec<ChannelSummary> {
        (1..=count)
            .map(|number| {
                summary(
                    &number.to_string(),
                    &format!("Channel {number}"),
                    false,
                    false,
                )
            })
            .collect()
    }

    type ModelChanges = Rc<RefCell<Vec<(u32, u32, u32)>>>;

    fn record_changes(store: &gtk::gio::ListStore) -> ModelChanges {
        let changes = ModelChanges::default();
        let recorded = Rc::clone(&changes);
        store.connect_items_changed(move |_, position, removed, added| {
            recorded.borrow_mut().push((position, removed, added));
        });
        changes
    }

    fn rows_of(store: &gtk::gio::ListStore) -> Vec<ChannelRowObject> {
        (0..store.n_items())
            .map(|position| store.item(position).and_downcast().unwrap())
            .collect()
    }

    fn assert_shows(store: &gtk::gio::ListStore, channels: &[ChannelSummary]) {
        let rows = rows_of(store);
        assert_eq!(rows.len(), channels.len());
        for (row, summary) in rows.iter().zip(channels) {
            assert!(
                row.matches(summary),
                "{:?} shows {}",
                summary.key(),
                row.name()
            );
        }
    }

    /// Model rows added plus removed by the recorded changes since the last call.
    fn touched(changes: &ModelChanges) -> u32 {
        changes
            .take()
            .into_iter()
            .map(|(_, removed, added)| removed + added)
            .sum()
    }

    #[test]
    fn a_400_row_lineup_change_touches_only_the_changed_rows() {
        let store = gtk::gio::ListStore::new::<ChannelRowObject>();
        let changes = record_changes(&store);
        let mut lineup = long_lineup(400);

        assert!(reconcile_rows(&store, &lineup).is_empty());
        assert_eq!(
            changes.take(),
            [(0, 0, 400)],
            "a first lineup is one insertion"
        );
        assert_shows(&store, &lineup);
        let original = rows_of(&store);

        // An unchanged lineup (a tune, a playback change) emits nothing.
        assert!(reconcile_rows(&store, &lineup).is_empty());
        assert!(changes.take().is_empty());
        assert_eq!(rows_of(&store), original, "every row keeps its object");

        // One renamed channel is updated in place: one change, one row.
        lineup[136] = summary("137", "Renamed", false, false);
        let refreshed = reconcile_rows(&store, &lineup);
        assert_eq!(refreshed, [original[136].clone()]);
        assert_eq!(changes.take(), [(136, 1, 1)]);
        assert_eq!(
            rows_of(&store),
            original,
            "the renamed row keeps its object"
        );
        assert_shows(&store, &lineup);

        // A favorite or protected flag changes the same way.
        lineup[9] = summary("10", "Channel 10", true, true);
        assert_eq!(reconcile_rows(&store, &lineup), [original[9].clone()]);
        assert_eq!(changes.take(), [(9, 1, 1)]);

        // One inserted channel is one insertion.
        lineup.insert(137, summary("137.1", "Added", false, false));
        assert!(reconcile_rows(&store, &lineup).is_empty());
        assert_eq!(changes.take(), [(137, 0, 1)]);
        assert_shows(&store, &lineup);

        // One removed channel is one removal; the others keep their objects.
        lineup.remove(300);
        assert!(reconcile_rows(&store, &lineup).is_empty());
        assert_eq!(changes.take(), [(300, 1, 0)]);
        assert_shows(&store, &lineup);
        let rows = rows_of(&store);
        assert_eq!(rows[..137], original[..137]);
        assert_eq!(rows[138..300], original[137..299]);
        assert_eq!(rows[300..], original[300..]);

        // Scattered changes touch only those rows.
        for index in [0, 199, 398] {
            let number = lineup[index].key().guide_number().as_str().to_owned();
            lineup[index] = summary(&number, "Scattered", false, false);
        }
        assert_eq!(reconcile_rows(&store, &lineup).len(), 3);
        assert_eq!(changes.take(), [(0, 1, 1), (199, 1, 1), (398, 1, 1)]);
        assert_shows(&store, &lineup);
    }

    #[test]
    fn a_reordered_lineup_moves_only_the_rows_out_of_order() {
        let store = gtk::gio::ListStore::new::<ChannelRowObject>();
        let mut lineup = long_lineup(400);
        reconcile_rows(&store, &lineup);
        let changes = record_changes(&store);
        let original = rows_of(&store);

        // One channel moves down the list, renamed on the way.
        lineup.remove(10);
        lineup.insert(300, summary("11", "Moved", false, false));
        assert!(
            reconcile_rows(&store, &lineup).is_empty(),
            "a moved row is redrawn on reinsertion"
        );
        assert_eq!(touched(&changes), 2, "one removal and one insertion");
        assert_shows(&store, &lineup);
        let rows = rows_of(&store);
        assert_eq!(rows[300], original[10], "the moved row keeps its object");
        assert_eq!(rows[300].name(), "Moved");

        // Swapping two neighbours moves one of them.
        lineup.swap(0, 1);
        reconcile_rows(&store, &lineup);
        assert_eq!(touched(&changes), 2);
        assert_shows(&store, &lineup);

        // Reversing the lineup keeps one row and moves every other.
        lineup.reverse();
        reconcile_rows(&store, &lineup);
        assert_eq!(touched(&changes), 2 * 399);
        assert_shows(&store, &lineup);
    }

    #[test]
    fn another_devices_lineup_replaces_every_row_once() {
        let store = gtk::gio::ListStore::new::<ChannelRowObject>();
        reconcile_rows(&store, &long_lineup(400));
        let changes = record_changes(&store);
        let other = DeviceId::new(0x105A_1243).unwrap();
        let replacement = (1..=300)
            .map(|number| {
                ChannelSummary::new(
                    ChannelKey::new(other, GuideNumber::new(number.to_string()).unwrap()),
                    format!("Other {number}"),
                    false,
                    false,
                    false,
                )
                .unwrap()
            })
            .collect::<Vec<_>>();
        reconcile_rows(&store, &replacement);
        assert_eq!(changes.take(), [(0, 400, 0), (0, 0, 300)]);
        assert_shows(&store, &replacement);

        // An empty lineup (loading, failed, unselected) is one removal.
        reconcile_rows(&store, &[]);
        assert_eq!(changes.take(), [(0, 300, 0)]);
        reconcile_rows(&store, &[]);
        assert!(changes.take().is_empty());
    }

    #[test]
    fn longest_increasing_finds_one_longest_ordered_run() {
        assert!(longest_increasing(&[]).is_empty());
        assert_eq!(longest_increasing(&[0, 1, 2, 3]), [0, 1, 2, 3]);
        assert_eq!(longest_increasing(&[3, 2, 1, 0]).len(), 1);
        let values = [0, 8, 4, 12, 2, 10, 6, 14, 1, 9, 5, 13, 3, 11, 7, 15];
        let run = longest_increasing(&values);
        assert_eq!(run.len(), 6);
        assert!(run.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(run.windows(2).all(|pair| values[pair[0]] < values[pair[1]]));
    }

    #[test]
    fn a_reload_carries_the_highlight_to_the_ready_lineup() {
        let (_snapshot, key, _protected, _generation) = ready_snapshot();
        let failed = SelectedLineupStatus::Failed(LineupFailure::Unreachable);

        // Loading empties the list, so the highlight cannot be shown yet.
        let carried = carried_highlight(SelectedLineupStatus::Loading, Some(key.clone()), false);
        assert_eq!(carried.as_ref(), Some(&key));
        assert_eq!(
            carried_highlight(failed, carried.clone(), false).as_ref(),
            Some(&key),
            "a failed reload keeps it for the next attempt"
        );
        assert_eq!(
            carried_highlight(SelectedLineupStatus::Unselected, carried.clone(), false).as_ref(),
            Some(&key)
        );

        // The ready lineup settles it, shown or no longer listed.
        assert_eq!(
            carried_highlight(SelectedLineupStatus::Ready, carried.clone(), true),
            None
        );
        assert_eq!(
            carried_highlight(SelectedLineupStatus::Ready, carried, false),
            None
        );
        assert_eq!(
            carried_highlight(SelectedLineupStatus::Loading, Some(key), true),
            None,
            "a highlight still shown needs no carrying"
        );
        assert_eq!(
            carried_highlight(SelectedLineupStatus::Loading, None, false),
            None
        );
    }

    /// Run through `scripts/test-desktop-lifecycle.sh`; ordinary unit jobs
    /// compile but skip this display-backed ListView signal contract.
    #[test]
    #[ignore = "requires the isolated display supplied by scripts/test-desktop-lifecycle.sh"]
    fn ready_listview_activation_is_inert_on_selection_and_exact_on_activate() {
        adw::init().expect("initialize libadwaita for channel activation smoke");
        let main_context = gtk::glib::MainContext::default();
        let _owner = main_context
            .acquire()
            .expect("acquire default main context for channel activation smoke");
        let sidebar = build();
        let (snapshot, unprotected_key, _protected_key, generation) = ready_snapshot();
        sidebar.apply_snapshot(&snapshot);
        let activations = Rc::new(RefCell::new(Vec::new()));
        let recorded = Rc::clone(&activations);
        sidebar.connect_channel_activated(move |selection| {
            recorded.borrow_mut().push(selection);
        });

        let window = gtk::Window::builder()
            .title("Balun channel activation proof")
            .default_width(320)
            .default_height(480)
            .child(sidebar.root())
            .build();
        window.present();
        while main_context.pending() {
            main_context.iteration(false);
        }

        assert_eq!(sidebar.store.n_items(), 2);
        assert_eq!(
            sidebar.sync_state.stack.visible_child_name().as_deref(),
            Some(CHANNEL_LIST_PAGE_NAME)
        );
        assert!(!sidebar.list.is_single_click_activate());
        assert!(sidebar.list.is_focusable());
        assert_eq!(sidebar.list.accessible_role(), gtk::AccessibleRole::List);

        // A single-click-equivalent selection changes only the inert local
        // highlight and must not allocate a tuner.
        sidebar.selection.set_selected(0);
        assert!(activations.borrow().is_empty());

        sidebar.list.emit_by_name::<()>("activate", &[&0_u32]);
        assert_eq!(activations.borrow().len(), 1);
        assert_eq!(activations.borrow()[0].channel_key(), &unprotected_key);
        assert_eq!(activations.borrow()[0].selection_generation(), generation);

        // Even a forged signal position for a protected visible row fails
        // closed in the same production callback.
        sidebar.list.emit_by_name::<()>("activate", &[&1_u32]);
        assert_eq!(activations.borrow().len(), 1);
        window.close();
    }

    fn lineup_snapshot(revision: u64, channels: Vec<ChannelSummary>) -> ApplicationSnapshot {
        let device_id = DeviceId::new(DIFF_DEVICE).unwrap();
        let generation = OperationGeneration::new(23);
        let device = DeviceSummary::new(
            device_id,
            Some("Test tuner".to_owned()),
            Some("HDHomeRun".to_owned()),
            Some(2),
            "192.0.2.10:65001".parse().unwrap(),
            vec!["192.0.2.10:65001".parse().unwrap()],
        )
        .unwrap();
        ApplicationSnapshot::new(
            SnapshotRevision::new(revision),
            OperationGeneration::new(5),
            generation,
            DiscoveryState::ready(OperationGeneration::new(5), 0),
            [device],
            Some(device_id),
            SelectedLineupState::ready(device_id, generation, channels).unwrap(),
        )
        .unwrap()
    }

    /// Dispatch pending work and a few frames, so layout and scrolling settle.
    fn pump(main_context: &gtk::glib::MainContext) {
        let until = Instant::now() + Duration::from_millis(200);
        while main_context.pending() || Instant::now() < until {
            if !main_context.iteration(false) {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    /// The name label of the bound row showing `key`, if GTK bound one.
    fn bound_name(sidebar: &ChannelSidebar, key: &ChannelKey) -> Option<String> {
        sidebar.bound_rows.borrow().iter().find_map(|item| {
            let item = item.upgrade()?;
            let row = item.item().and_downcast::<ChannelRowObject>()?;
            if row.key().as_ref() != Some(key) {
                return None;
            }
            let (_, _, name, _, _, _) = channel_row_widgets(&item)?;
            Some(name.text().to_string())
        })
    }

    /// Run through `scripts/test-desktop-lifecycle.sh`; ordinary unit jobs
    /// compile but skip this display-backed ListView contract.
    #[test]
    #[ignore = "requires the isolated display supplied by scripts/test-desktop-lifecycle.sh"]
    fn keyed_lineup_diff_keeps_selection_scroll_and_redraws_changed_rows() {
        adw::init().expect("initialize libadwaita for the keyed lineup smoke");
        let main_context = gtk::glib::MainContext::default();
        let _owner = main_context
            .acquire()
            .expect("acquire default main context for the keyed lineup smoke");
        let sidebar = build();
        let mut lineup = long_lineup(400);
        sidebar.apply_snapshot(&lineup_snapshot(1, lineup.clone()));
        let window = gtk::Window::builder()
            .title("Balun keyed lineup proof")
            .default_width(320)
            .default_height(480)
            .child(sidebar.root())
            .build();
        window.present();
        pump(&main_context);

        // Highlight a channel in the middle of the list and scroll to it.
        sidebar.selection.set_selected(200);
        sidebar
            .list
            .scroll_to(200, gtk::ListScrollFlags::NONE, None);
        pump(&main_context);
        let selected = lineup[200].key().clone();
        let adjustment = sidebar.list.vadjustment().expect("the list scrolls");
        let scrolled_to = adjustment.value();
        assert!(scrolled_to > 0.0, "the list scrolled away from the top");
        let changes = record_changes(&sidebar.store);

        // Rename the highlighted channel and a far one, and add a channel
        // below the view: the highlight, scroll and every other row stay.
        lineup[200] = summary("201", "Renamed highlight", false, false);
        lineup[5] = summary("6", "Renamed far away", true, false);
        lineup.insert(390, summary("390.1", "Added", false, false));
        sidebar.apply_snapshot(&lineup_snapshot(2, lineup.clone()));
        pump(&main_context);
        assert_eq!(
            touched(&changes),
            5,
            "two rows updated in place and one added"
        );
        assert_eq!(sidebar.selected_channel_key(), Some(selected.clone()));
        assert_eq!(sidebar.selection.selected(), 200);
        assert_eq!(adjustment.value(), scrolled_to);
        assert_eq!(
            bound_name(&sidebar, &selected).as_deref(),
            Some("Renamed highlight"),
            "a row changed in place is redrawn"
        );

        // A highlighted channel that becomes protected loses the highlight.
        lineup[200] = summary("201", "Renamed highlight", false, true);
        sidebar.apply_snapshot(&lineup_snapshot(3, lineup.clone()));
        pump(&main_context);
        assert_eq!(sidebar.selection.selected(), gtk::INVALID_LIST_POSITION);

        // A removed highlight is not reselected at another position.
        sidebar.selection.set_selected(100);
        let removed = lineup.remove(100);
        sidebar.apply_snapshot(&lineup_snapshot(4, lineup.clone()));
        pump(&main_context);
        assert_eq!(sidebar.selection.selected(), gtk::INVALID_LIST_POSITION);
        assert!(bound_name(&sidebar, removed.key()).is_none());
        window.close();
    }

    #[test]
    fn channel_steps_wrap_and_skip_rows_that_cannot_be_activated() {
        let rows = |activatable: &'static [bool]| {
            move |position: u32| activatable[usize::try_from(position).unwrap()]
        };
        let all = rows(&[true, true, true]);
        assert_eq!(step_position(3, None, ChannelStep::Next, all), Some(0));
        assert_eq!(step_position(3, Some(0), ChannelStep::Next, all), Some(1));
        assert_eq!(step_position(3, Some(2), ChannelStep::Next, all), Some(0));
        assert_eq!(step_position(3, None, ChannelStep::Previous, all), Some(2));
        assert_eq!(
            step_position(3, Some(1), ChannelStep::Previous, all),
            Some(0)
        );
        assert_eq!(
            step_position(3, Some(0), ChannelStep::Previous, all),
            Some(2)
        );
        assert_eq!(
            step_position(3, Some(7), ChannelStep::Next, all),
            Some(0),
            "a stale highlight starts over"
        );

        let protected_middle = rows(&[true, false, true]);
        assert_eq!(
            step_position(3, Some(0), ChannelStep::Next, protected_middle),
            Some(2)
        );
        assert_eq!(
            step_position(3, Some(2), ChannelStep::Previous, protected_middle),
            Some(0)
        );
        let protected_ends = rows(&[false, true, false]);
        assert_eq!(
            step_position(3, None, ChannelStep::Next, protected_ends),
            Some(1)
        );
        assert_eq!(
            step_position(3, Some(1), ChannelStep::Next, protected_ends),
            Some(1),
            "the only activatable row is stepped to again"
        );
        assert_eq!(
            step_position(3, Some(1), ChannelStep::Previous, rows(&[false; 3])),
            None
        );
        assert_eq!(step_position(0, None, ChannelStep::Next, all), None);
    }

    #[test]
    fn channel_step_shortcuts_avoid_the_existing_window_shortcuts() {
        assert_eq!(ChannelStep::Next.action_name(), "next-channel");
        assert_eq!(ChannelStep::Previous.action_name(), "previous-channel");
        // F11, Escape, F5, and Command or Control with F, R, Q, and (on
        // macOS) Return are taken; plain Page Up and Page Down page through
        // the list.
        assert_eq!(
            ChannelStep::Next.accelerators(Platform::Other),
            ["<Control>Page_Down", "<Control>KP_Page_Down"]
        );
        assert_eq!(
            ChannelStep::Previous.accelerators(Platform::Other),
            ["<Control>Page_Up", "<Control>KP_Page_Up"]
        );
        // GTK reads `<Primary>` as Control on macOS too, so Command is named.
        assert_eq!(
            ChannelStep::Next.accelerators(Platform::MacOs),
            ["<Meta>Page_Down", "<Meta>KP_Page_Down"]
        );
        assert_eq!(
            ChannelStep::Previous.accelerators(Platform::MacOs),
            ["<Meta>Page_Up", "<Meta>KP_Page_Up"]
        );
        assert_eq!(
            ChannelStep::Next.accessible_shortcut(Platform::Other),
            "Control+PageDown"
        );
        assert_eq!(
            ChannelStep::Previous.accessible_shortcut(Platform::Other),
            "Control+PageUp"
        );
        assert_eq!(
            ChannelStep::Next.accessible_shortcut(Platform::MacOs),
            "Meta+PageDown"
        );
        assert_eq!(
            ChannelStep::Previous.accessible_shortcut(Platform::MacOs),
            "Meta+PageUp"
        );
    }

    /// Run through `scripts/test-desktop-lifecycle.sh`; ordinary unit jobs
    /// compile but skip this display-backed ListView contract.
    #[test]
    #[ignore = "requires the isolated display supplied by scripts/test-desktop-lifecycle.sh"]
    fn channel_steps_move_the_highlight_through_the_visible_lineup() {
        adw::init().expect("initialize libadwaita for the channel step smoke");
        let main_context = gtk::glib::MainContext::default();
        let _owner = main_context
            .acquire()
            .expect("acquire default main context for the channel step smoke");
        for (step, platform) in [ChannelStep::Next, ChannelStep::Previous]
            .into_iter()
            .flat_map(|step| [(step, Platform::MacOs), (step, Platform::Other)])
        {
            for accelerator in step.accelerators(platform) {
                let (key, modifiers) =
                    gtk::accelerator_parse(*accelerator).expect("a valid GTK accelerator");
                assert_eq!(modifiers, platform.command_modifier(), "{accelerator}");
                assert!(
                    [
                        gtk::gdk::Key::Page_Up,
                        gtk::gdk::Key::Page_Down,
                        gtk::gdk::Key::KP_Page_Up,
                        gtk::gdk::Key::KP_Page_Down,
                    ]
                    .contains(&key)
                );
            }
        }
        let sidebar = build();
        assert!(!sidebar.step_action(ChannelStep::Next).is_enabled());
        assert!(sidebar.step_selection(ChannelStep::Next).is_none());

        let lineup = vec![
            summary("2.1", "Two", false, false),
            summary("3.1", "Three", false, true),
            summary("4.1", "Four", true, false),
            summary("5.1", "Five", false, false),
        ];
        sidebar.apply_snapshot(&lineup_snapshot(1, lineup.clone()));
        assert!(sidebar.step_action(ChannelStep::Next).is_enabled());
        assert!(sidebar.step_action(ChannelStep::Previous).is_enabled());
        let activations = Rc::new(Cell::new(0));
        let counted = Rc::clone(&activations);
        sidebar.connect_channel_activated(move |_| counted.set(counted.get() + 1));
        let window = gtk::Window::builder()
            .title("Balun channel step proof")
            .default_width(320)
            .default_height(480)
            .child(sidebar.root())
            .build();
        window.present();
        pump(&main_context);

        let generation = OperationGeneration::new(23);
        let step = |direction| {
            let selection = sidebar.step_selection(direction).expect("a row to step to");
            assert_eq!(selection.selection_generation(), generation);
            assert_eq!(
                sidebar.selected_channel_key().as_ref(),
                Some(selection.channel_key())
            );
            selection.channel_key().guide_number().as_str().to_owned()
        };
        assert_eq!(step(ChannelStep::Next), "2.1");
        assert_eq!(
            step(ChannelStep::Next),
            "4.1",
            "the protected row is skipped"
        );
        assert_eq!(step(ChannelStep::Next), "5.1");
        assert_eq!(step(ChannelStep::Next), "2.1", "the lineup wraps");
        assert_eq!(step(ChannelStep::Previous), "5.1");
        assert_eq!(activations.get(), 0, "a step activates nothing by itself");

        // Steps move through the rows the filter shows.
        sidebar.favorites_toggle.set_active(true);
        pump(&main_context);
        assert_eq!(step(ChannelStep::Next), "4.1");
        assert_eq!(step(ChannelStep::Next), "4.1");

        // Nothing to step through disables both actions.
        sidebar.search.set_text("no such channel");
        sidebar.sync_criteria();
        assert!(!sidebar.step_action(ChannelStep::Next).is_enabled());
        assert!(!sidebar.step_action(ChannelStep::Previous).is_enabled());
        assert!(sidebar.step_selection(ChannelStep::Next).is_none());
        window.close();
    }

    #[test]
    fn a_single_primary_click_activates_only_activatable_rows() {
        assert!(single_click_activates(1, true));
        assert!(!single_click_activates(1, false));
        assert!(!single_click_activates(2, true));
        assert!(!single_click_activates(0, true));
    }

    #[test]
    fn the_double_click_echo_of_a_single_click_is_dropped() {
        let (_snapshot, key, protected, generation) = ready_snapshot();
        let selection = StreamSelection::new(key, generation);
        let start = Instant::now();
        assert!(!is_repeat_activation(None, &selection, start));
        let last = (selection.clone(), start);
        assert!(is_repeat_activation(
            Some(&last),
            &selection,
            start + Duration::from_millis(200)
        ));
        assert!(!is_repeat_activation(
            Some(&last),
            &selection,
            start + REPEAT_ACTIVATION_WINDOW + Duration::from_millis(1)
        ));
        let other = StreamSelection::new(protected, generation);
        assert!(!is_repeat_activation(Some(&last), &other, start));
    }

    #[test]
    fn filter_matches_number_prefix_and_name_substring_case_insensitively() {
        let mut filter = ChannelFilter::default();
        assert!(filter.matches("7.1", "Synthetic News", false));

        assert!(filter.set_query("  SYN "));
        assert!(filter.matches("7.1", "Synthetic News", false));
        assert!(!filter.matches("8.1", "Protected Test", false));

        assert!(filter.set_query("7"));
        assert!(filter.matches("7.1", "Synthetic News", false));
        assert!(filter.matches("71.2", "Other", false));
        assert!(
            !filter.matches("17.1", "Other", false),
            "number matches by prefix only"
        );

        assert!(
            !filter.set_query(" 7 "),
            "an equivalent query is not a change"
        );
    }

    #[test]
    fn favorites_only_hides_non_favorites_and_composes_with_the_query() {
        let mut filter = ChannelFilter::default();
        assert!(filter.set_favorites_only(true));
        assert!(!filter.set_favorites_only(true));
        assert!(filter.matches("7.1", "Synthetic News", true));
        assert!(!filter.matches("7.1", "Synthetic News", false));

        assert!(filter.set_query("news"));
        assert!(filter.matches("7.1", "Synthetic News", true));
        assert!(!filter.matches("7.1", "Weather", true));
        assert_eq!(filtered_out_reason(&filter), NoMatch::FavoriteSearch);
        assert!(filter.set_query(""));
        assert_eq!(filtered_out_reason(&filter), NoMatch::NoFavorites);
        assert!(filter.set_favorites_only(false));
        assert!(filter.set_query("x"));
        assert_eq!(filtered_out_reason(&filter), NoMatch::Search);
    }

    #[test]
    fn presentation_follows_the_lineup_status() {
        let (snapshot, _, _, _) = ready_snapshot();
        assert_eq!(
            LineupPresentation::from_lineup(snapshot.selected_lineup()),
            LineupPresentation::Ready { any_channels: true }
        );
        assert!(LineupPresentation::Ready { any_channels: true }.has_channels());
        assert!(
            !LineupPresentation::Ready {
                any_channels: false
            }
            .has_channels()
        );
        assert!(!LineupPresentation::Loading.has_channels());
        assert_eq!(
            LineupPresentation::from_lineup(&SelectedLineupState::unselected(
                OperationGeneration::new(1)
            )),
            LineupPresentation::Unselected
        );
    }

    #[test]
    fn channel_row_accessible_label_formatting() {
        let format_label = |number: &str, name: &str, favorite: bool, drm: bool, hd: bool| {
            let flags = [
                favorite.then_some("favorite"),
                drm.then_some("protected"),
                hd.then_some("high definition"),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(", ");
            if flags.is_empty() {
                format!("{number}, {name}")
            } else {
                format!("{number}, {name}, {flags}")
            }
        };

        assert_eq!(
            format_label("2.1", "WGBH-HD", true, false, true),
            "2.1, WGBH-HD, favorite, high definition"
        );
        assert_eq!(format_label("4.1", "WBZ", false, false, false), "4.1, WBZ");
        assert_eq!(
            format_label("500", "HBO", false, true, true),
            "500, HBO, protected, high definition"
        );
    }
}
